use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::audio_io::{
    PipeWireAudioIo, PipeWireGraph, is_bias_in, is_bias_out1, is_bias_out2, is_reamp_port,
    resolve_di_input_port,
};

const POLL_INTERVAL: Duration = Duration::from_secs(2);
const REQUIRED_CONSECUTIVE_MISSES: u32 = 2;

pub fn bias_links_present(links: &HashSet<(String, String)>) -> bool {
    let has_in = links.iter().any(|(_, dst)| is_bias_in(dst));
    let has_out1 = links.iter().any(|(src, _)| is_bias_out1(src));
    let has_out2 = links.iter().any(|(src, _)| is_bias_out2(src));
    has_in && has_out1 && has_out2
}

fn pick_spk_port<'a>(
    in_ports: &[&'a str],
    preferred_suffix: &str,
    fallback_suffix: &str,
) -> Option<&'a str> {
    if let Some(&p) = in_ports
        .iter()
        .find(|&&p| p.contains("Scarlett") && p.contains(preferred_suffix))
    {
        return Some(p);
    }
    in_ports
        .iter()
        .find(|&&p| p.contains("Scarlett") && p.ends_with(fallback_suffix))
        .copied()
}

pub fn plan_missing_bias_links(
    out_ports: &[&str],
    in_ports: &[&str],
    links: &HashSet<(String, String)>,
    override_di_port: &str,
) -> Vec<(String, String)> {
    if out_ports.iter().any(|p| is_reamp_port(p)) || in_ports.iter().any(|p| is_reamp_port(p)) {
        return Vec::new();
    }

    let Some(&bias_in) = in_ports.iter().find(|&&p| is_bias_in(p)) else {
        return Vec::new();
    };
    let Some(&bias_out1) = out_ports.iter().find(|&&p| is_bias_out1(p)) else {
        return Vec::new();
    };
    let Some(&bias_out2) = out_ports.iter().find(|&&p| is_bias_out2(p)) else {
        return Vec::new();
    };

    let mut plan = Vec::new();

    if !links.iter().any(|(_, dst)| dst == bias_in)
        && let Ok(di_in) = resolve_di_input_port(out_ports, override_di_port)
    {
        plan.push((di_in, bias_in.to_string()));
    }
    if !links.iter().any(|(src, _)| src == bias_out1)
        && let Some(spk_fl) = pick_spk_port(in_ports, "Line__sink:playback_FL", ":playback_FL")
    {
        plan.push((bias_out1.to_string(), spk_fl.to_string()));
    }
    if !links.iter().any(|(src, _)| src == bias_out2)
        && let Some(spk_fr) = pick_spk_port(in_ports, "Line__sink:playback_FR", ":playback_FR")
    {
        plan.push((bias_out2.to_string(), spk_fr.to_string()));
    }

    plan
}

#[derive(Default)]
pub struct BiasRouteHealer {
    consecutive_missing: u32,
}

impl BiasRouteHealer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn poll_once(
        &mut self,
        graph: &dyn PipeWireGraph,
        override_di_port: &str,
    ) -> Vec<(String, String)> {
        let mut plan = Vec::new();

        match graph.list_links() {
            Ok(links) => {
                if !bias_links_present(&links) {
                    match (graph.list_output_ports(), graph.list_input_ports()) {
                        (Ok(out_ports), Ok(in_ports)) => {
                            let out_refs: Vec<&str> =
                                out_ports.iter().map(String::as_str).collect();
                            let in_refs: Vec<&str> = in_ports.iter().map(String::as_str).collect();
                            plan = plan_missing_bias_links(
                                &out_refs,
                                &in_refs,
                                &links,
                                override_di_port,
                            );
                        }
                        (Err(e), _) => {
                            eprintln!("[bias-audio] failed to list output ports: {e}");
                        }
                        (_, Err(e)) => {
                            eprintln!("[bias-audio] failed to list input ports: {e}");
                        }
                    }
                }
            }
            Err(e) => {
                eprintln!("[bias-audio] failed to list PipeWire links: {e}");
            }
        }

        if plan.is_empty() {
            self.consecutive_missing = 0;
            return Vec::new();
        }

        self.consecutive_missing = self.consecutive_missing.saturating_add(1);
        if self.consecutive_missing < REQUIRED_CONSECUTIVE_MISSES {
            return Vec::new();
        }

        let mut restored = Vec::new();
        for (src, dst) in plan {
            match graph.connect_link(&src, &dst) {
                Ok(()) => {
                    eprintln!("[bias-audio] restored PipeWire link: {} -> {}", src, dst);
                    restored.push((src, dst));
                }
                Err(e) => {
                    eprintln!(
                        "[bias-audio] failed to restore PipeWire link: {} -> {}: {}",
                        src, dst, e
                    );
                }
            }
        }
        self.consecutive_missing = 0;
        restored
    }
}

pub fn start_bias_audio_route_watcher(override_di_port: Arc<Mutex<String>>) {
    start_bias_audio_route_watcher_with_graph(Arc::new(PipeWireAudioIo), override_di_port);
}

pub fn start_bias_audio_route_watcher_with_graph(
    graph: Arc<dyn PipeWireGraph>,
    override_di_port: Arc<Mutex<String>>,
) {
    thread::spawn(move || {
        let mut healer = BiasRouteHealer::new();
        loop {
            let ov = override_di_port
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            let _ = healer.poll_once(graph.as_ref(), &ov);
            thread::sleep(POLL_INTERVAL);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_io::{BiasPortStatus, FakeAudioIo};

    const MIC1: &str = "alsa_input.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Mic1__source:capture_MONO";
    const MIC2: &str = "alsa_input.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Mic2__source:capture_MONO";
    const SPK_FL: &str =
        "alsa_output.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Line__sink:playback_FL";
    const SPK_FR: &str =
        "alsa_output.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Line__sink:playback_FR";
    const BIAS_IN: &str = "BIAS FX 2_x64:in_1";
    const BIAS_OUT1: &str = "BIAS FX 2_x64:out_1";
    const BIAS_OUT2: &str = "BIAS FX 2_x64:out_2";

    fn fake_with_default_ports() -> FakeAudioIo {
        let fake = FakeAudioIo::new(BiasPortStatus::Unavailable);
        fake.set_output_ports(vec![
            MIC2.to_string(),
            MIC1.to_string(),
            BIAS_OUT1.to_string(),
            BIAS_OUT2.to_string(),
        ]);
        fake.set_input_ports(vec![
            BIAS_IN.to_string(),
            SPK_FL.to_string(),
            SPK_FR.to_string(),
        ]);
        fake
    }

    fn all_links() -> HashSet<(String, String)> {
        [
            (MIC1.to_string(), BIAS_IN.to_string()),
            (BIAS_OUT1.to_string(), SPK_FL.to_string()),
            (BIAS_OUT2.to_string(), SPK_FR.to_string()),
        ]
        .into_iter()
        .collect()
    }

    #[test]
    fn heals_missing_links_after_two_consecutive_misses() {
        let fake = fake_with_default_ports();
        let mut healer = BiasRouteHealer::new();

        // First miss: debounced, no links connected yet.
        assert!(healer.poll_once(&fake, "").is_empty());
        assert!(fake.links().is_empty());

        // Second consecutive miss: reconnects Scarlett -> BIAS and BIAS -> Scarlett.
        let restored = healer.poll_once(&fake, "");
        assert_eq!(restored.len(), 3);
        assert_eq!(fake.links(), all_links());
    }

    #[test]
    fn ignores_single_transient_miss() {
        let fake = fake_with_default_ports();
        let mut healer = BiasRouteHealer::new();

        // Single miss does not reconnect.
        assert!(healer.poll_once(&fake, "").is_empty());
        assert!(fake.links().is_empty());

        // Links reappear on next poll, resetting the miss counter.
        fake.set_links(all_links());
        assert!(healer.poll_once(&fake, "").is_empty());

        // A subsequent single miss is again ignored.
        fake.set_links(HashSet::new());
        assert!(healer.poll_once(&fake, "").is_empty());
        assert!(fake.links().is_empty());
    }

    #[test]
    fn suppresses_healing_while_reamp_port_is_active() {
        let fake = fake_with_default_ports();
        fake.set_output_ports(vec![
            MIC1.to_string(),
            BIAS_OUT1.to_string(),
            BIAS_OUT2.to_string(),
            "reamp_play_12345:output_MONO".to_string(),
        ]);
        let mut healer = BiasRouteHealer::new();

        assert!(healer.poll_once(&fake, "").is_empty());
        assert!(healer.poll_once(&fake, "").is_empty());
        assert!(healer.poll_once(&fake, "").is_empty());
        assert!(fake.links().is_empty());

        let fake_rec = fake_with_default_ports();
        fake_rec.set_input_ports(vec![
            BIAS_IN.to_string(),
            SPK_FL.to_string(),
            SPK_FR.to_string(),
            "reamp_rec_12345:input_FL".to_string(),
        ]);
        let mut healer_rec = BiasRouteHealer::new();

        assert!(healer_rec.poll_once(&fake_rec, "").is_empty());
        assert!(healer_rec.poll_once(&fake_rec, "").is_empty());
        assert!(fake_rec.links().is_empty());
    }

    #[test]
    fn partial_link_loss_restores_only_missing_side() {
        let fake = fake_with_default_ports();
        let initial: HashSet<_> = [
            (BIAS_OUT1.to_string(), SPK_FL.to_string()),
            (BIAS_OUT2.to_string(), SPK_FR.to_string()),
        ]
        .into_iter()
        .collect();
        fake.set_links(initial);
        let mut healer = BiasRouteHealer::new();

        assert!(healer.poll_once(&fake, "").is_empty());
        let restored = healer.poll_once(&fake, "");
        assert_eq!(restored, vec![(MIC1.to_string(), BIAS_IN.to_string())]);
        assert_eq!(fake.links(), all_links());
    }

    #[test]
    fn bias_not_running_leaves_graph_untouched() {
        let fake = FakeAudioIo::new(BiasPortStatus::Unavailable);
        fake.set_output_ports(vec![MIC1.to_string(), MIC2.to_string()]);
        fake.set_input_ports(vec![SPK_FL.to_string(), SPK_FR.to_string()]);
        let mut healer = BiasRouteHealer::new();

        assert!(healer.poll_once(&fake, "").is_empty());
        assert!(healer.poll_once(&fake, "").is_empty());
        assert!(fake.links().is_empty());
    }
}
