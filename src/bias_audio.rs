use std::collections::HashSet;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const POLL_INTERVAL: Duration = Duration::from_secs(2);
const REQUIRED_CONSECUTIVE_MISSES: u32 = 2;

pub fn parse_pw_links(stdout: &str) -> HashSet<(String, String)> {
    let mut links = HashSet::new();
    let mut cur: Option<&str> = None;

    for line in stdout.lines() {
        if line.is_empty() {
            continue;
        }
        if !line.starts_with(char::is_whitespace) {
            cur = Some(line.trim());
        } else if let Some(port) = cur {
            let trimmed = line.trim();
            if let Some(dst) = trimmed.strip_prefix("|->") {
                let dst = dst.trim();
                if !dst.is_empty() {
                    links.insert((port.to_string(), dst.to_string()));
                }
            } else if let Some(src) = trimmed.strip_prefix("|<-") {
                let src = src.trim();
                if !src.is_empty() {
                    links.insert((src.to_string(), port.to_string()));
                }
            }
        }
    }

    links
}

fn is_bias_in(port: &str) -> bool {
    port.contains("BIAS FX 2") && port.ends_with(":in_1")
}

fn is_bias_out1(port: &str) -> bool {
    port.contains("BIAS FX 2") && port.ends_with(":out_1")
}

fn is_bias_out2(port: &str) -> bool {
    port.contains("BIAS FX 2") && port.ends_with(":out_2")
}

pub fn bias_links_present(links: &HashSet<(String, String)>) -> bool {
    let has_in = links.iter().any(|(_, dst)| is_bias_in(dst));
    let has_out1 = links.iter().any(|(src, _)| is_bias_out1(src));
    let has_out2 = links.iter().any(|(src, _)| is_bias_out2(src));
    has_in && has_out1 && has_out2
}

fn is_reamp_port(port: &str) -> bool {
    port.starts_with("reamp_play_") || port.starts_with("reamp_rec_")
}

fn pick_di_input<'a>(out_ports: &[&'a str], override_di_port: &str) -> Option<&'a str> {
    let ov = override_di_port.trim();
    if !ov.is_empty()
        && let Some(&p) = out_ports.iter().find(|&&p| p == ov)
    {
        return Some(p);
    }
    if let Some(&p) = out_ports
        .iter()
        .find(|&&p| p.contains("Scarlett") && p.contains("Mic1__source:capture_MONO"))
    {
        return Some(p);
    }
    out_ports
        .iter()
        .find(|&&p| p.contains("Scarlett") && p.contains("capture_MONO"))
        .copied()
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
        && let Some(di_in) = pick_di_input(out_ports, override_di_port)
    {
        plan.push((di_in.to_string(), bias_in.to_string()));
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

fn run_pw_link(arg: &str) -> Option<String> {
    let out = Command::new("pw-link").arg(arg).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn start_bias_audio_route_watcher(override_di_port: Arc<Mutex<String>>) {
    thread::spawn(move || {
        let mut consecutive_missing: u32 = 0;

        loop {
            let links_out = run_pw_link("-l");
            let mut plan = Vec::new();

            if let Some(links_text) = links_out {
                let links = parse_pw_links(&links_text);
                if !bias_links_present(&links)
                    && let (Some(outs_text), Some(ins_text)) =
                        (run_pw_link("-o"), run_pw_link("-i"))
                {
                    let out_ports: Vec<&str> = outs_text
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .collect();
                    let in_ports: Vec<&str> = ins_text
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .collect();
                    let ov = override_di_port
                        .lock()
                        .map(|g| g.clone())
                        .unwrap_or_default();
                    plan = plan_missing_bias_links(&out_ports, &in_ports, &links, &ov);
                }
            }

            if plan.is_empty() {
                consecutive_missing = 0;
            } else {
                consecutive_missing = consecutive_missing.saturating_add(1);
                if consecutive_missing >= REQUIRED_CONSECUTIVE_MISSES {
                    for (src, dst) in &plan {
                        match Command::new("pw-link").args([src, dst]).status() {
                            Ok(st) if st.success() => {
                                eprintln!(
                                    "[bias-audio] restored PipeWire link: {} -> {}",
                                    src, dst
                                );
                            }
                            Ok(st) => {
                                eprintln!(
                                    "[bias-audio] failed to restore PipeWire link ({}): {} -> {}",
                                    st, src, dst
                                );
                            }
                            Err(e) => {
                                eprintln!(
                                    "[bias-audio] failed to run pw-link for {} -> {}: {}",
                                    src, dst, e
                                );
                            }
                        }
                    }
                    consecutive_missing = 0;
                }
            }

            thread::sleep(POLL_INTERVAL);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIC1: &str = "alsa_input.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Mic1__source:capture_MONO";
    const MIC2: &str = "alsa_input.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Mic2__source:capture_MONO";
    const SPK_FL: &str =
        "alsa_output.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Line__sink:playback_FL";
    const SPK_FR: &str =
        "alsa_output.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Line__sink:playback_FR";
    const BIAS_IN: &str = "BIAS FX 2_x64:in_1";
    const BIAS_OUT1: &str = "BIAS FX 2_x64:out_1";
    const BIAS_OUT2: &str = "BIAS FX 2_x64:out_2";

    fn default_out_ports() -> Vec<&'static str> {
        vec![MIC2, MIC1, BIAS_OUT1, BIAS_OUT2]
    }

    fn default_in_ports() -> Vec<&'static str> {
        vec![BIAS_IN, SPK_FL, SPK_FR]
    }

    #[test]
    fn test_parse_pw_links_both_directions() {
        let sample = format!(
            "{MIC1}\n  |-> {BIAS_IN}\n{SPK_FL}\n  |<- {BIAS_OUT1}\n  |<- Fretline:output_FL\n"
        );
        let links = parse_pw_links(&sample);
        assert!(links.contains(&(MIC1.to_string(), BIAS_IN.to_string())));
        assert!(links.contains(&(BIAS_OUT1.to_string(), SPK_FL.to_string())));
        assert!(links.contains(&("Fretline:output_FL".to_string(), SPK_FL.to_string())));
        assert_eq!(links.len(), 3);
    }

    #[test]
    fn test_all_links_present_returns_empty_plan() {
        let links: HashSet<_> = [
            (MIC1.to_string(), BIAS_IN.to_string()),
            (BIAS_OUT1.to_string(), SPK_FL.to_string()),
            (BIAS_OUT2.to_string(), SPK_FR.to_string()),
        ]
        .into_iter()
        .collect();
        assert!(bias_links_present(&links));
        let plan = plan_missing_bias_links(&default_out_ports(), &default_in_ports(), &links, "");
        assert!(plan.is_empty());
    }

    #[test]
    fn test_all_unlinked_plans_all_three_scarlett_links() {
        let links = HashSet::new();
        assert!(!bias_links_present(&links));
        let plan = plan_missing_bias_links(&default_out_ports(), &default_in_ports(), &links, "");
        assert_eq!(
            plan,
            vec![
                (MIC1.to_string(), BIAS_IN.to_string()),
                (BIAS_OUT1.to_string(), SPK_FL.to_string()),
                (BIAS_OUT2.to_string(), SPK_FR.to_string()),
            ]
        );
    }

    #[test]
    fn test_override_di_port_honored_and_fallback_when_absent() {
        let custom = "my_custom_di:capture_MONO";
        let mut outs = default_out_ports();
        outs.push(custom);
        let links = HashSet::new();

        let plan_custom = plan_missing_bias_links(&outs, &default_in_ports(), &links, custom);
        assert_eq!(plan_custom[0], (custom.to_string(), BIAS_IN.to_string()));

        let plan_fallback =
            plan_missing_bias_links(&outs, &default_in_ports(), &links, "missing_port:cap");
        assert_eq!(plan_fallback[0], (MIC1.to_string(), BIAS_IN.to_string()));
    }

    #[test]
    fn test_reamp_ports_suppress_healing() {
        let links = HashSet::new();
        let mut outs = default_out_ports();
        outs.push("reamp_play_12345:output_MONO");
        assert!(plan_missing_bias_links(&outs, &default_in_ports(), &links, "").is_empty());

        let mut ins = default_in_ports();
        ins.push("reamp_rec_12345:input_FL");
        assert!(plan_missing_bias_links(&default_out_ports(), &ins, &links, "").is_empty());
    }

    #[test]
    fn test_bias_not_running_returns_empty_plan() {
        let outs = vec![MIC1, MIC2];
        let ins = vec![SPK_FL, SPK_FR];
        let links = HashSet::new();
        assert!(plan_missing_bias_links(&outs, &ins, &links, "").is_empty());
    }

    #[test]
    fn test_partial_link_loss_restores_only_missing_side() {
        let custom_in = "custom_interface:capture_MONO";
        let links: HashSet<_> = [(custom_in.to_string(), BIAS_IN.to_string())]
            .into_iter()
            .collect();
        assert!(!bias_links_present(&links));
        let plan = plan_missing_bias_links(&default_out_ports(), &default_in_ports(), &links, "");
        assert_eq!(
            plan,
            vec![
                (BIAS_OUT1.to_string(), SPK_FL.to_string()),
                (BIAS_OUT2.to_string(), SPK_FR.to_string()),
            ]
        );

        let links_in_missing: HashSet<_> = [
            (BIAS_OUT1.to_string(), SPK_FL.to_string()),
            (BIAS_OUT2.to_string(), SPK_FR.to_string()),
        ]
        .into_iter()
        .collect();
        assert!(!bias_links_present(&links_in_missing));
        let plan_in = plan_missing_bias_links(
            &default_out_ports(),
            &default_in_ports(),
            &links_in_missing,
            "",
        );
        assert_eq!(plan_in, vec![(MIC1.to_string(), BIAS_IN.to_string())]);
    }
}
