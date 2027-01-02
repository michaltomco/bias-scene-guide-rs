use std::collections::HashSet;
#[cfg(unix)]
use std::io::Write;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

#[cfg(unix)]
use serde_json::json;

#[cfg(unix)]
use crate::audio_io::PipeWireAudioIo;
#[cfg(windows)]
use crate::audio_io::PlatformAudioIo;
#[cfg(test)]
use crate::audio_io::parse_pactl_sinks_json;
use crate::audio_io::{
    AudioSinkControl, InstrumentAudio, PipeWireGraph, is_bias_in, is_bias_out1, is_bias_out2,
    is_reamp_port, resolve_di_input_port,
};
pub use crate::audio_io::{
    AudioSinkInfo, InstrumentAudioState, MAX_INSTRUMENT_PCT, clamp_instrument_pct,
    is_focusrite_name, short_sink_label,
};
#[cfg(unix)]
use crate::util;

const POLL_INTERVAL: Duration = Duration::from_secs(2);
const REQUIRED_CONSECUTIVE_MISSES: u32 = 2;

pub trait BiasRouteBackend: PipeWireGraph + AudioSinkControl + InstrumentAudio {}
impl<T: PipeWireGraph + AudioSinkControl + InstrumentAudio> BiasRouteBackend for T {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BiasRouteStatus {
    pub bias_running: bool,
    pub reamp_active: bool,
    pub input_linked: bool,
    pub input_port: Option<String>,
    pub output_linked: bool,
    pub output_sink: Option<String>,
    pub focusrite_available: bool,
    pub routed_to_focusrite: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteChangePlan {
    pub disconnect: Vec<(String, String)>,
    pub connect: Vec<(String, String)>,
    pub resolved_output_sink: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HealOutcome {
    pub status: BiasRouteStatus,
    pub connected: Vec<(String, String)>,
    pub disconnected: Vec<(String, String)>,
    pub should_unmute_bias: bool,
    pub focusrite_hotplugged: bool,
}

#[derive(Clone, Debug)]
pub struct BiasRouteSnapshot {
    pub status: BiasRouteStatus,
    pub sinks: Vec<AudioSinkInfo>,
    pub last_error: Option<String>,
}

pub fn is_playback_port(port: &str) -> bool {
    port.contains(":playback_")
}

pub fn sink_name_from_port(port: &str) -> &str {
    port.split_once(':').map(|(node, _)| node).unwrap_or(port)
}

fn find_sink_pair<'a>(in_ports: &[&'a str], sink_name: &str) -> Option<(&'a str, &'a str)> {
    let fl_exact = format!("{sink_name}:playback_FL");
    let fr_exact = format!("{sink_name}:playback_FR");
    if let (Some(&fl), Some(&fr)) = (
        in_ports.iter().find(|&&p| p == fl_exact),
        in_ports.iter().find(|&&p| p == fr_exact),
    ) {
        return Some((fl, fr));
    }

    let aux0_exact = format!("{sink_name}:playback_AUX0");
    let aux1_exact = format!("{sink_name}:playback_AUX1");
    if let (Some(&l), Some(&r)) = (
        in_ports.iter().find(|&&p| p == aux0_exact),
        in_ports.iter().find(|&&p| p == aux1_exact),
    ) {
        return Some((l, r));
    }

    None
}

fn find_focusrite_output_ports<'a>(in_ports: &[&'a str]) -> Option<(&'a str, &'a str)> {
    let fl_pref = in_ports
        .iter()
        .copied()
        .find(|p| is_focusrite_name(p) && p.contains("Line__sink:playback_FL"));
    let fr_pref = in_ports
        .iter()
        .copied()
        .find(|p| is_focusrite_name(p) && p.contains("Line__sink:playback_FR"));
    if let (Some(fl), Some(fr)) = (fl_pref, fr_pref) {
        return Some((fl, fr));
    }

    let fl_any = in_ports
        .iter()
        .copied()
        .find(|p| is_focusrite_name(p) && p.ends_with(":playback_FL"));
    let fr_any = in_ports
        .iter()
        .copied()
        .find(|p| is_focusrite_name(p) && p.ends_with(":playback_FR"));
    if let (Some(fl), Some(fr)) = (fl_any, fr_any) {
        return Some((fl, fr));
    }

    None
}

pub fn resolve_output_ports<'a>(
    in_ports: &[&'a str],
    preferred_sink: &str,
    default_sink: Option<&str>,
) -> Option<(&'a str, &'a str)> {
    let pref = preferred_sink.trim();
    if !pref.is_empty()
        && let Some(pair) = find_sink_pair(in_ports, pref)
    {
        return Some(pair);
    }

    if let Some(pair) = find_focusrite_output_ports(in_ports) {
        return Some(pair);
    }

    if let Some(def) = default_sink.map(str::trim).filter(|s| !s.is_empty())
        && let Some(pair) = find_sink_pair(in_ports, def)
    {
        return Some(pair);
    }

    let any_fl = in_ports
        .iter()
        .copied()
        .find(|p| p.ends_with(":playback_FL"));
    if let Some(fl) = any_fl {
        let sink = sink_name_from_port(fl);
        let fr_expected = format!("{sink}:playback_FR");
        if let Some(&fr) = in_ports.iter().find(|&&p| p == fr_expected) {
            return Some((fl, fr));
        }
    }

    None
}

#[cfg(test)]
pub fn bias_links_present(links: &HashSet<(String, String)>) -> bool {
    let has_in = links.iter().any(|(_, dst)| is_bias_in(dst));
    let has_out1 = links
        .iter()
        .any(|(src, dst)| is_bias_out1(src) && is_playback_port(dst));
    let has_out2 = links
        .iter()
        .any(|(src, dst)| is_bias_out2(src) && is_playback_port(dst));
    has_in && has_out1 && has_out2
}

pub fn inspect_bias_route(
    out_ports: &[&str],
    in_ports: &[&str],
    links: &HashSet<(String, String)>,
) -> BiasRouteStatus {
    let reamp_active =
        out_ports.iter().any(|p| is_reamp_port(p)) || in_ports.iter().any(|p| is_reamp_port(p));
    let bias_in = in_ports.iter().copied().find(|p| is_bias_in(p));
    let bias_out1 = out_ports.iter().copied().find(|p| is_bias_out1(p));
    let bias_out2 = out_ports.iter().copied().find(|p| is_bias_out2(p));
    let bias_running = bias_in.is_some() && bias_out1.is_some() && bias_out2.is_some();

    let input_port = bias_in.and_then(|bin| {
        links
            .iter()
            .find(|(_, dst)| dst == bin)
            .map(|(src, _)| src.clone())
    });
    let input_linked = input_port.is_some();

    let out1_dst = bias_out1.and_then(|bo1| {
        links
            .iter()
            .find(|(src, dst)| src == bo1 && is_playback_port(dst))
            .map(|(_, dst)| dst.as_str())
    });
    let out2_dst = bias_out2.and_then(|bo2| {
        links
            .iter()
            .find(|(src, dst)| src == bo2 && is_playback_port(dst))
            .map(|(_, dst)| dst.as_str())
    });
    let output_sink = out1_dst
        .or(out2_dst)
        .map(|dst| sink_name_from_port(dst).to_string());
    let output_linked = out1_dst.is_some() && out2_dst.is_some();

    let focusrite_available = find_focusrite_output_ports(in_ports).is_some();
    let routed_to_focusrite =
        input_linked && output_linked && output_sink.as_deref().is_some_and(is_focusrite_name);

    BiasRouteStatus {
        bias_running,
        reamp_active,
        input_linked,
        input_port,
        output_linked,
        output_sink,
        focusrite_available,
        routed_to_focusrite,
    }
}

#[cfg(test)]
pub fn plan_missing_bias_links(
    out_ports: &[&str],
    in_ports: &[&str],
    links: &HashSet<(String, String)>,
    override_di_port: &str,
) -> Vec<(String, String)> {
    plan_missing_bias_links_for_sink(out_ports, in_ports, links, override_di_port, "", None)
}

pub fn plan_missing_bias_links_for_sink(
    out_ports: &[&str],
    in_ports: &[&str],
    links: &HashSet<(String, String)>,
    override_di_port: &str,
    preferred_sink: &str,
    default_sink: Option<&str>,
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

    let out1_linked = links
        .iter()
        .any(|(src, dst)| src == bias_out1 && is_playback_port(dst));
    let out2_linked = links
        .iter()
        .any(|(src, dst)| src == bias_out2 && is_playback_port(dst));
    if (!out1_linked || !out2_linked)
        && let Some((target_fl, target_fr)) =
            resolve_output_ports(in_ports, preferred_sink, default_sink)
    {
        if !out1_linked {
            plan.push((bias_out1.to_string(), target_fl.to_string()));
        }
        if !out2_linked {
            plan.push((bias_out2.to_string(), target_fr.to_string()));
        }
    }

    plan
}

pub fn plan_switch_bias_output(
    out_ports: &[&str],
    in_ports: &[&str],
    links: &HashSet<(String, String)>,
    target_sink: &str,
    default_sink: Option<&str>,
    override_di_port: &str,
) -> Result<RouteChangePlan, String> {
    if out_ports.iter().any(|p| is_reamp_port(p)) || in_ports.iter().any(|p| is_reamp_port(p)) {
        return Err("Offline re-amp in progress".to_string());
    }

    let Some(&bias_in) = in_ports.iter().find(|&&p| is_bias_in(p)) else {
        return Err("BIAS FX 2 is not running".to_string());
    };
    let Some(&bias_out1) = out_ports.iter().find(|&&p| is_bias_out1(p)) else {
        return Err("BIAS FX 2 is not running".to_string());
    };
    let Some(&bias_out2) = out_ports.iter().find(|&&p| is_bias_out2(p)) else {
        return Err("BIAS FX 2 is not running".to_string());
    };

    let Some((target_fl, target_fr)) = resolve_output_ports(in_ports, target_sink, default_sink)
    else {
        return Err("Target output sink ports not found".to_string());
    };

    let mut disconnect: Vec<(String, String)> = links
        .iter()
        .filter(|(src, dst)| {
            is_playback_port(dst)
                && ((src == bias_out1 && dst != target_fl)
                    || (src == bias_out2 && dst != target_fr))
        })
        .cloned()
        .collect();
    disconnect.sort();

    let mut connect = Vec::new();
    if !links
        .iter()
        .any(|(src, dst)| src == bias_out1 && dst == target_fl)
    {
        connect.push((bias_out1.to_string(), target_fl.to_string()));
    }
    if !links
        .iter()
        .any(|(src, dst)| src == bias_out2 && dst == target_fr)
    {
        connect.push((bias_out2.to_string(), target_fr.to_string()));
    }
    if !links.iter().any(|(_, dst)| dst == bias_in)
        && let Ok(di_in) = resolve_di_input_port(out_ports, override_di_port)
    {
        connect.push((di_in, bias_in.to_string()));
    }

    Ok(RouteChangePlan {
        disconnect,
        connect,
        resolved_output_sink: Some(sink_name_from_port(target_fl).to_string()),
    })
}

fn unmute_bias_stream(inst: &dyn InstrumentAudio) {
    if let InstrumentAudioState::Available { id, volume } = inst.query_bias_audio()
        && volume.muted
        && let Err(e) = inst.set_stream_mute(id, false)
    {
        eprintln!("[bias-audio] failed to unmute BIAS FX 2 stream: {e}");
    }
}

fn non_graph_bias_status(
    backend: &dyn BiasRouteBackend,
    sinks: &[AudioSinkInfo],
) -> BiasRouteStatus {
    BiasRouteStatus {
        bias_running: backend.is_bias_process_running(),
        focusrite_available: sinks.iter().any(|s| s.is_focusrite),
        routed_to_focusrite: sinks.iter().any(|s| s.is_focusrite && s.is_default),
        ..BiasRouteStatus::default()
    }
}

pub fn query_bias_route_status(graph: &dyn PipeWireGraph) -> Result<BiasRouteStatus, String> {
    let links = graph.list_links()?;
    let out_ports = graph.list_output_ports()?;
    let in_ports = graph.list_input_ports()?;
    let out_refs: Vec<&str> = out_ports.iter().map(String::as_str).collect();
    let in_refs: Vec<&str> = in_ports.iter().map(String::as_str).collect();
    Ok(inspect_bias_route(&out_refs, &in_refs, &links))
}

pub fn apply_bias_output_route(
    backend: &dyn BiasRouteBackend,
    target_sink: &str,
    default_sink: Option<&str>,
    override_di_port: &str,
    set_as_default: bool,
    unmute_bias: bool,
) -> Result<BiasRouteStatus, String> {
    let links = backend.list_links()?;
    let out_ports = backend.list_output_ports()?;
    let in_ports = backend.list_input_ports()?;
    let plan = {
        let out_refs: Vec<&str> = out_ports.iter().map(String::as_str).collect();
        let in_refs: Vec<&str> = in_ports.iter().map(String::as_str).collect();
        plan_switch_bias_output(
            &out_refs,
            &in_refs,
            &links,
            target_sink,
            default_sink,
            override_di_port,
        )?
    };

    for (src, dst) in &plan.disconnect {
        if let Err(e) = backend.disconnect_link(src, dst) {
            eprintln!("[bias-audio] failed to disconnect {src} -> {dst}: {e}");
        }
    }
    for (src, dst) in &plan.connect {
        backend.connect_link(src, dst)?;
    }

    if set_as_default
        && let Some(ref sink) = plan.resolved_output_sink
        && let Err(e) = backend.set_default_sink(sink)
    {
        eprintln!("[bias-audio] failed to set default sink {sink}: {e}");
    }
    if unmute_bias {
        unmute_bias_stream(backend);
    }

    query_bias_route_status(backend)
}

#[derive(Default)]
pub struct BiasRouteHealer {
    initialized: bool,
    consecutive_missing: u32,
    was_reamp_active: bool,
    was_focusrite_available: bool,
}

impl BiasRouteHealer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn poll_once(
        &mut self,
        graph: &dyn PipeWireGraph,
        override_di_port: &str,
        preferred_sink: &str,
        default_sink: Option<&str>,
    ) -> HealOutcome {
        let links = match graph.list_links() {
            Ok(l) => l,
            Err(e) => {
                eprintln!("[bias-audio] failed to list PipeWire links: {e}");
                return HealOutcome::default();
            }
        };
        let out_ports = match graph.list_output_ports() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("[bias-audio] failed to list output ports: {e}");
                return HealOutcome::default();
            }
        };
        let in_ports = match graph.list_input_ports() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("[bias-audio] failed to list input ports: {e}");
                return HealOutcome::default();
            }
        };

        let out_refs: Vec<&str> = out_ports.iter().map(String::as_str).collect();
        let in_refs: Vec<&str> = in_ports.iter().map(String::as_str).collect();
        let mut status = inspect_bias_route(&out_refs, &in_refs, &links);

        let reamp_finished = self.was_reamp_active && !status.reamp_active;
        let focusrite_hotplugged =
            self.initialized && !self.was_focusrite_available && status.focusrite_available;
        self.initialized = true;
        self.was_reamp_active = status.reamp_active;
        self.was_focusrite_available = status.focusrite_available;

        if status.reamp_active || !status.bias_running {
            self.consecutive_missing = 0;
            return HealOutcome {
                status,
                focusrite_hotplugged,
                ..HealOutcome::default()
            };
        }

        let auto_focusrite = preferred_sink.trim().is_empty();
        if focusrite_hotplugged && auto_focusrite && !status.routed_to_focusrite {
            match plan_switch_bias_output(
                &out_refs,
                &in_refs,
                &links,
                "",
                default_sink,
                override_di_port,
            ) {
                Ok(plan) => {
                    let mut disconnected = Vec::new();
                    let mut connected = Vec::new();
                    for (src, dst) in plan.disconnect {
                        match graph.disconnect_link(&src, &dst) {
                            Ok(()) => {
                                eprintln!(
                                    "[bias-audio] disconnected playback link: {src} -> {dst}"
                                );
                                disconnected.push((src, dst));
                            }
                            Err(e) => {
                                eprintln!("[bias-audio] failed to disconnect {src} -> {dst}: {e}")
                            }
                        }
                    }
                    for (src, dst) in plan.connect {
                        match graph.connect_link(&src, &dst) {
                            Ok(()) => {
                                eprintln!("[bias-audio] connected Focusrite link: {src} -> {dst}");
                                connected.push((src, dst));
                            }
                            Err(e) => {
                                eprintln!("[bias-audio] failed to connect {src} -> {dst}: {e}")
                            }
                        }
                    }
                    self.consecutive_missing = 0;
                    if let Ok(updated) = query_bias_route_status(graph) {
                        status = updated;
                    }
                    return HealOutcome {
                        status,
                        connected,
                        disconnected,
                        should_unmute_bias: reamp_finished,
                        focusrite_hotplugged,
                    };
                }
                Err(e) => {
                    eprintln!("[bias-audio] failed to plan Focusrite hotplug switch: {e}");
                }
            }
        }

        let missing = plan_missing_bias_links_for_sink(
            &out_refs,
            &in_refs,
            &links,
            override_di_port,
            preferred_sink,
            default_sink,
        );

        if missing.is_empty() {
            self.consecutive_missing = 0;
            return HealOutcome {
                status,
                should_unmute_bias: reamp_finished,
                focusrite_hotplugged,
                ..HealOutcome::default()
            };
        }

        if !reamp_finished {
            self.consecutive_missing = self.consecutive_missing.saturating_add(1);
            if self.consecutive_missing < REQUIRED_CONSECUTIVE_MISSES {
                return HealOutcome {
                    status,
                    focusrite_hotplugged,
                    ..HealOutcome::default()
                };
            }
        }

        let mut connected = Vec::new();
        for (src, dst) in missing {
            match graph.connect_link(&src, &dst) {
                Ok(()) => {
                    eprintln!("[bias-audio] restored PipeWire link: {src} -> {dst}");
                    connected.push((src, dst));
                }
                Err(e) => {
                    eprintln!("[bias-audio] failed to restore PipeWire link: {src} -> {dst}: {e}");
                }
            }
        }
        self.consecutive_missing = 0;
        if let Ok(updated) = query_bias_route_status(graph) {
            status = updated;
        }
        HealOutcome {
            status,
            connected,
            disconnected: Vec::new(),
            should_unmute_bias: reamp_finished,
            focusrite_hotplugged,
        }
    }
}

pub fn start_bias_audio_route_watcher_with_adapter(
    backend: Arc<dyn BiasRouteBackend>,
    override_di_port: Arc<Mutex<String>>,
    preferred_output_sink: Arc<Mutex<String>>,
    suppress_unmute: Arc<AtomicBool>,
    on_status: impl Fn(BiasRouteStatus) + Send + 'static,
    on_focusrite_hotplug: impl Fn() + Send + 'static,
) {
    thread::spawn(move || {
        let mut healer = BiasRouteHealer::new();
        let mut last_status: Option<BiasRouteStatus> = None;
        let mut last_focusrite_avail: Option<bool> = None;
        loop {
            let (status, hotplugged) = if backend.supports_link_routing() {
                let ov = override_di_port
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                let pref_sink = preferred_output_sink
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                let def_sink = backend.query_default_sink();
                let outcome =
                    healer.poll_once(backend.as_ref(), &ov, &pref_sink, def_sink.as_deref());
                if outcome.should_unmute_bias && !suppress_unmute.load(Ordering::Acquire) {
                    unmute_bias_stream(backend.as_ref());
                }
                (outcome.status, outcome.focusrite_hotplugged)
            } else {
                let sinks = backend.list_sinks().unwrap_or_default();
                let st = non_graph_bias_status(backend.as_ref(), &sinks);
                let hp = last_focusrite_avail == Some(false) && st.focusrite_available;
                last_focusrite_avail = Some(st.focusrite_available);
                (st, hp)
            };
            if hotplugged {
                on_focusrite_hotplug();
            }
            if last_status.as_ref() != Some(&status) {
                last_status = Some(status.clone());
                on_status(status);
            }
            thread::sleep(POLL_INTERVAL);
        }
    });
}

enum RouteWorkerOp {
    Refresh,
    Switch {
        target_sink: String,
        set_as_default: bool,
        unmute: bool,
    },
    RestoreFocusrite,
}

#[derive(Clone)]
pub struct BiasRouteWorker {
    inner: Arc<(Mutex<Vec<RouteWorkerOp>>, Condvar)>,
}

impl BiasRouteWorker {
    pub fn with_adapter<F>(
        backend: Arc<dyn BiasRouteBackend>,
        override_di_port: Arc<Mutex<String>>,
        on_snapshot: F,
    ) -> Self
    where
        F: Fn(BiasRouteSnapshot) + Send + 'static,
    {
        let inner = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
        let worker_inner = inner.clone();
        thread::spawn(move || {
            let (lock, cvar) = &*worker_inner;
            loop {
                let ops = {
                    let mut queue = lock.lock().unwrap();
                    while queue.is_empty() {
                        queue = cvar.wait(queue).unwrap();
                    }
                    std::mem::take(&mut *queue)
                };

                let mut last_error: Option<String> = None;
                let mut status_override: Option<BiasRouteStatus> = None;

                if backend.supports_link_routing() {
                    let ov = override_di_port
                        .lock()
                        .map(|g| g.clone())
                        .unwrap_or_default();
                    let default_sink = backend.query_default_sink();

                    for op in ops {
                        match op {
                            RouteWorkerOp::Refresh => {}
                            RouteWorkerOp::Switch {
                                target_sink,
                                set_as_default,
                                unmute,
                            } => {
                                match apply_bias_output_route(
                                    backend.as_ref(),
                                    &target_sink,
                                    default_sink.as_deref(),
                                    &ov,
                                    set_as_default,
                                    unmute,
                                ) {
                                    Ok(st) => {
                                        status_override = Some(st);
                                        last_error = None;
                                    }
                                    Err(e) => {
                                        last_error = Some(e);
                                    }
                                }
                            }
                            RouteWorkerOp::RestoreFocusrite => {
                                match apply_bias_output_route(
                                    backend.as_ref(),
                                    "",
                                    default_sink.as_deref(),
                                    &ov,
                                    true,
                                    true,
                                ) {
                                    Ok(st) => {
                                        status_override = Some(st);
                                        last_error = None;
                                    }
                                    Err(e) => {
                                        last_error = Some(e);
                                    }
                                }
                            }
                        }
                    }

                    let status = status_override
                        .or_else(|| query_bias_route_status(backend.as_ref()).ok())
                        .unwrap_or_default();
                    let sinks = backend.list_sinks().unwrap_or_else(|e| {
                        eprintln!("[bias-audio] failed to list sinks: {e}");
                        Vec::new()
                    });
                    on_snapshot(BiasRouteSnapshot {
                        status,
                        sinks,
                        last_error,
                    });
                } else {
                    for op in ops {
                        if let RouteWorkerOp::Switch { .. } = op {
                            last_error = Some(
                                "Switch audio output devices in Windows Sound settings or BIAS FX 2 Audio Settings."
                                    .to_string(),
                            );
                        }
                    }
                    let sinks = backend.list_sinks().unwrap_or_default();
                    let status = non_graph_bias_status(backend.as_ref(), &sinks);
                    on_snapshot(BiasRouteSnapshot {
                        status,
                        sinks,
                        last_error,
                    });
                }
            }
        });
        Self { inner }
    }

    pub fn request_refresh(&self) {
        let (lock, cvar) = &*self.inner;
        let mut queue = lock.lock().unwrap();
        if !queue.iter().any(|op| matches!(op, RouteWorkerOp::Refresh)) {
            queue.push(RouteWorkerOp::Refresh);
        }
        cvar.notify_one();
    }

    pub fn request_switch_output(&self, target_sink: String, set_as_default: bool, unmute: bool) {
        let (lock, cvar) = &*self.inner;
        lock.lock().unwrap().push(RouteWorkerOp::Switch {
            target_sink,
            set_as_default,
            unmute,
        });
        cvar.notify_one();
    }

    pub fn request_restore_focusrite(&self) {
        let (lock, cvar) = &*self.inner;
        lock.lock().unwrap().push(RouteWorkerOp::RestoreFocusrite);
        cvar.notify_one();
    }
}

struct PendingInstrumentOps {
    refresh: bool,
    set_volume: Option<f64>,
    set_mute: Option<bool>,
    known_id: Option<u32>,
    shutdown: bool,
}

struct InstrumentAudioWorkerInner {
    state: Mutex<PendingInstrumentOps>,
    cvar: Condvar,
    join: Mutex<Option<thread::JoinHandle<()>>>,
}

impl Drop for InstrumentAudioWorkerInner {
    fn drop(&mut self) {
        self.state.lock().unwrap().shutdown = true;
        self.cvar.notify_all();
        if let Some(jh) = self.join.lock().unwrap().take() {
            let _ = jh.join();
        }
    }
}

#[derive(Clone)]
pub struct InstrumentAudioWorker {
    inner: Arc<InstrumentAudioWorkerInner>,
}

impl InstrumentAudioWorker {
    pub fn with_adapter<F>(adapter: Arc<dyn InstrumentAudio>, on_state: F) -> Self
    where
        F: Fn(InstrumentAudioState) + Send + 'static,
    {
        let inner = Arc::new(InstrumentAudioWorkerInner {
            state: Mutex::new(PendingInstrumentOps {
                refresh: false,
                set_volume: None,
                set_mute: None,
                known_id: None,
                shutdown: false,
            }),
            cvar: Condvar::new(),
            join: Mutex::new(None),
        });
        let worker_inner = inner.clone();
        let handle = thread::spawn(move || {
            loop {
                let (mut refresh, set_vol, set_mute, mut known_id) = {
                    let mut p = worker_inner.state.lock().unwrap();
                    while !p.shutdown
                        && !p.refresh
                        && p.set_volume.is_none()
                        && p.set_mute.is_none()
                    {
                        p = worker_inner.cvar.wait(p).unwrap();
                    }
                    if p.shutdown {
                        break;
                    }
                    let taken = (
                        p.refresh,
                        p.set_volume.take(),
                        p.set_mute.take(),
                        p.known_id,
                    );
                    p.refresh = false;
                    taken
                };

                if set_vol.is_some() || set_mute.is_some() {
                    if known_id.is_none() {
                        if let InstrumentAudioState::Available { id, .. } =
                            adapter.query_bias_audio()
                        {
                            known_id = Some(id);
                            worker_inner.state.lock().unwrap().known_id = Some(id);
                        } else {
                            refresh = true;
                        }
                    }
                    if let Some(id) = known_id {
                        if let Some(muted) = set_mute
                            && adapter.set_stream_mute(id, muted).is_err()
                        {
                            refresh = true;
                        }
                        if let Some(pct) = set_vol
                            && adapter.set_stream_volume(id, pct).is_err()
                        {
                            refresh = true;
                        }
                    }
                }

                if refresh {
                    let st = adapter.query_bias_audio();
                    let next_id = match st {
                        InstrumentAudioState::Available { id, .. } => Some(id),
                        InstrumentAudioState::Unavailable => None,
                    };
                    worker_inner.state.lock().unwrap().known_id = next_id;
                    on_state(st);
                }
            }
        });
        *inner.join.lock().unwrap() = Some(handle);
        Self { inner }
    }

    pub fn request_refresh(&self) {
        self.inner.state.lock().unwrap().refresh = true;
        self.inner.cvar.notify_one();
    }

    pub fn request_set_volume(&self, pct: f64) {
        self.inner.state.lock().unwrap().set_volume = Some(clamp_instrument_pct(pct));
        self.inner.cvar.notify_one();
    }

    pub fn request_set_mute(&self, muted: bool) {
        self.inner.state.lock().unwrap().set_mute = Some(muted);
        self.inner.cvar.notify_one();
    }
}

/// Unified route + instrument-audio snapshot emitted by [`BiasAudioCoordinator`].
#[derive(Clone, Debug)]
pub struct BiasAudioSnapshot {
    pub route: BiasRouteSnapshot,
    pub instrument: InstrumentAudioState,
}

#[derive(Default)]
struct CoordinatorQueue {
    ops: Vec<RouteWorkerOp>,
    shutdown: bool,
}

struct BiasAudioCoordinatorInner {
    queue: Mutex<CoordinatorQueue>,
    cvar: Condvar,
    join: Mutex<Option<thread::JoinHandle<()>>>,
}

impl Drop for BiasAudioCoordinatorInner {
    fn drop(&mut self) {
        self.queue.lock().unwrap().shutdown = true;
        self.cvar.notify_all();
        if let Some(jh) = self.join.lock().unwrap().take() {
            let _ = jh.join();
        }
    }
}

/// Single shutdown-clean coordinator combining periodic `BiasRouteHealer`
/// watching, on-demand route switching / Focusrite restore, and paired
/// `InstrumentAudioState` refreshes on one worker thread.
#[derive(Clone)]
pub struct BiasAudioCoordinator {
    inner: Arc<BiasAudioCoordinatorInner>,
}

impl BiasAudioCoordinator {
    pub fn with_adapter<F, H>(
        backend: Arc<dyn BiasRouteBackend>,
        override_di_port: Arc<Mutex<String>>,
        preferred_output_sink: Arc<Mutex<String>>,
        suppress_unmute: Arc<AtomicBool>,
        on_snapshot: F,
        on_focusrite_hotplug: H,
    ) -> Self
    where
        F: Fn(BiasAudioSnapshot) + Send + 'static,
        H: Fn() + Send + 'static,
    {
        let inner = Arc::new(BiasAudioCoordinatorInner {
            queue: Mutex::new(CoordinatorQueue::default()),
            cvar: Condvar::new(),
            join: Mutex::new(None),
        });
        let worker_inner = inner.clone();
        let handle = thread::spawn(move || {
            let mut healer = BiasRouteHealer::new();
            let mut last_status: Option<BiasRouteStatus> = None;
            let mut last_focusrite_avail: Option<bool> = None;
            loop {
                let (ops, timed_out, shutdown) = {
                    let guard = worker_inner.queue.lock().unwrap();
                    let (mut q, timed_out) = if guard.ops.is_empty() && !guard.shutdown {
                        let (g, wait_res) = worker_inner
                            .cvar
                            .wait_timeout(guard, POLL_INTERVAL)
                            .unwrap();
                        (g, wait_res.timed_out())
                    } else {
                        (guard, false)
                    };
                    if q.shutdown {
                        (Vec::new(), false, true)
                    } else {
                        let ops = std::mem::take(&mut q.ops);
                        (ops, timed_out, false)
                    }
                };
                if shutdown {
                    break;
                }

                let mut last_error: Option<String> = None;
                let mut status_override: Option<BiasRouteStatus> = None;
                let mut emit_snapshot = !ops.is_empty();

                if backend.supports_link_routing() {
                    let ov = override_di_port
                        .lock()
                        .map(|g| g.clone())
                        .unwrap_or_default();
                    let pref_sink = preferred_output_sink
                        .lock()
                        .map(|g| g.clone())
                        .unwrap_or_default();
                    let default_sink = backend.query_default_sink();

                    for op in ops {
                        match op {
                            RouteWorkerOp::Refresh => {}
                            RouteWorkerOp::Switch {
                                target_sink,
                                set_as_default,
                                unmute,
                            } => match apply_bias_output_route(
                                backend.as_ref(),
                                &target_sink,
                                default_sink.as_deref(),
                                &ov,
                                set_as_default,
                                unmute,
                            ) {
                                Ok(st) => {
                                    status_override = Some(st);
                                    last_error = None;
                                }
                                Err(e) => {
                                    last_error = Some(e);
                                }
                            },
                            RouteWorkerOp::RestoreFocusrite => match apply_bias_output_route(
                                backend.as_ref(),
                                "",
                                default_sink.as_deref(),
                                &ov,
                                true,
                                true,
                            ) {
                                Ok(st) => {
                                    status_override = Some(st);
                                    last_error = None;
                                }
                                Err(e) => {
                                    last_error = Some(e);
                                }
                            },
                        }
                    }

                    if timed_out && status_override.is_none() {
                        let outcome = healer.poll_once(
                            backend.as_ref(),
                            &ov,
                            &pref_sink,
                            default_sink.as_deref(),
                        );
                        if outcome.should_unmute_bias && !suppress_unmute.load(Ordering::Acquire) {
                            unmute_bias_stream(backend.as_ref());
                        }
                        if outcome.focusrite_hotplugged {
                            on_focusrite_hotplug();
                        }
                        if last_status.as_ref() != Some(&outcome.status) {
                            last_status = Some(outcome.status.clone());
                            status_override = Some(outcome.status);
                            emit_snapshot = true;
                        }
                    }

                    if emit_snapshot {
                        let status = status_override
                            .or_else(|| query_bias_route_status(backend.as_ref()).ok())
                            .unwrap_or_default();
                        last_status = Some(status.clone());
                        let sinks = backend.list_sinks().unwrap_or_else(|e| {
                            eprintln!("[bias-audio] failed to list sinks: {e}");
                            Vec::new()
                        });
                        let instrument = backend.query_bias_audio();
                        on_snapshot(BiasAudioSnapshot {
                            route: BiasRouteSnapshot {
                                status,
                                sinks,
                                last_error,
                            },
                            instrument,
                        });
                    }
                } else {
                    for op in ops {
                        if let RouteWorkerOp::Switch { .. } = op {
                            last_error = Some(
                                "Switch audio output devices in Windows Sound settings or BIAS FX 2 Audio Settings."
                                    .to_string(),
                            );
                        }
                    }
                    let sinks = backend.list_sinks().unwrap_or_default();
                    let status = non_graph_bias_status(backend.as_ref(), &sinks);
                    let hp = last_focusrite_avail == Some(false) && status.focusrite_available;
                    last_focusrite_avail = Some(status.focusrite_available);
                    if hp {
                        on_focusrite_hotplug();
                    }
                    if emit_snapshot || last_status.as_ref() != Some(&status) {
                        last_status = Some(status.clone());
                        let instrument = backend.query_bias_audio();
                        on_snapshot(BiasAudioSnapshot {
                            route: BiasRouteSnapshot {
                                status,
                                sinks,
                                last_error,
                            },
                            instrument,
                        });
                    }
                }
            }
        });
        *inner.join.lock().unwrap() = Some(handle);
        Self { inner }
    }

    pub fn request_refresh(&self) {
        let mut q = self.inner.queue.lock().unwrap();
        if !q.ops.iter().any(|op| matches!(op, RouteWorkerOp::Refresh)) {
            q.ops.push(RouteWorkerOp::Refresh);
        }
        self.inner.cvar.notify_one();
    }

    pub fn request_switch_output(&self, target_sink: String, set_as_default: bool, unmute: bool) {
        let mut q = self.inner.queue.lock().unwrap();
        q.ops.push(RouteWorkerOp::Switch {
            target_sink,
            set_as_default,
            unmute,
        });
        self.inner.cvar.notify_one();
    }

    pub fn request_restore_focusrite(&self) {
        let mut q = self.inner.queue.lock().unwrap();
        q.ops.push(RouteWorkerOp::RestoreFocusrite);
        self.inner.cvar.notify_one();
    }
}

/// Visual tone for BIAS FX 2 route status derived in `maple-core`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BiasRouteTone {
    Neutral,
    Ok,
    Warn,
}

/// Derived presentation state for the BIAS FX 2 toolbar alert, route status
/// label, and one-click fix action button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BiasAudioDisplay {
    pub alert: bool,
    pub status_text: String,
    pub status_tone: BiasRouteTone,
    pub show_fix_btn: bool,
    pub fix_label: &'static str,
}

pub fn derive_bias_audio_display(
    bias_running: bool,
    route_status: &BiasRouteStatus,
    inst_available: bool,
    inst_vol_muted: bool,
    tuner_muted_bias: bool,
    sinks: &[AudioSinkInfo],
) -> BiasAudioDisplay {
    let alert = if !bias_running || route_status.reamp_active {
        false
    } else if inst_available && inst_vol_muted && !tuner_muted_bias {
        true
    } else {
        route_status.bias_running && (!route_status.input_linked || !route_status.output_linked)
    };

    let (status_text, status_tone) = if route_status.reamp_active {
        ("Re-amping…".to_string(), BiasRouteTone::Warn)
    } else if !route_status.bias_running {
        ("Offline".to_string(), BiasRouteTone::Neutral)
    } else if inst_available && inst_vol_muted {
        ("Muted".to_string(), BiasRouteTone::Warn)
    } else if !route_status.input_linked || !route_status.output_linked {
        ("Not routed".to_string(), BiasRouteTone::Warn)
    } else if let Some(ref sink) = route_status.output_sink {
        let lbl = sinks
            .iter()
            .find(|s| s.name == *sink)
            .map(short_sink_label)
            .unwrap_or_else(|| sink.clone());
        let tone = if is_focusrite_name(sink) {
            BiasRouteTone::Ok
        } else {
            BiasRouteTone::Neutral
        };
        (lbl, tone)
    } else {
        ("Not routed".to_string(), BiasRouteTone::Warn)
    };

    let muted = inst_available && inst_vol_muted;
    let needs_route = route_status.bias_running
        && !route_status.reamp_active
        && (!route_status.input_linked
            || !route_status.output_linked
            || (route_status.focusrite_available && !route_status.routed_to_focusrite));
    let show_fix_btn = !route_status.reamp_active && (muted || needs_route);
    let fix_label = if muted && route_status.routed_to_focusrite {
        "Unmute BIAS FX 2"
    } else if muted {
        "Unmute & Play Focusrite"
    } else {
        "Route to Focusrite"
    };

    BiasAudioDisplay {
        alert,
        status_text,
        status_tone,
        show_fix_btn,
        fix_label,
    }
}

#[cfg(unix)]
pub fn forward_bias_output_change(sink: &str) -> bool {
    let sock_path = util::ctl_sock_path();
    let Ok(mut stream) = UnixStream::connect(&sock_path) else {
        return false;
    };
    let payload = json!({
        "cmd": "bias_output",
        "sink": sink,
    });
    let line = format!("{payload}\n");
    stream.write_all(line.as_bytes()).is_ok()
}

#[cfg(unix)]
fn format_sink_display(name: &str, sinks: &[AudioSinkInfo]) -> String {
    if let Some(s) = sinks.iter().find(|s| s.name == name) {
        short_sink_label(s)
    } else {
        name.to_string()
    }
}

#[cfg(unix)]
fn print_audio_usage() {
    println!("Usage: maple audio <subcommand>");
    println!("  status                  Show BIAS FX 2 PipeWire routing, mute, and output sinks");
    println!("  focusrite [--bias-only] [--quiet]");
    println!("                          Restore Focusrite Scarlett input/output and unmute BIAS");
    println!("  restore [--bias-only] [--quiet]");
    println!("                          Alias for 'focusrite'");
    println!("  list                    List available PipeWire output sinks");
    println!("  switch <query> [--bias-only]");
    println!("                          Switch BIAS output (and default sink) by name/label");
    println!("  unmute                  Unmute the BIAS FX 2 PipeWire stream");
}

#[cfg(unix)]
pub fn cmd_audio(args: &[String]) -> i32 {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let rest = if args.is_empty() { &[] } else { &args[1..] };
    let bias_only = rest.iter().any(|a| a == "--bias-only");
    let quiet = rest.iter().any(|a| a == "--quiet");
    let graph = PipeWireAudioIo;

    match sub {
        "help" | "-h" | "--help" => {
            print_audio_usage();
            0
        }
        "status" => {
            let status = match query_bias_route_status(&graph) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let sinks = graph.list_sinks().unwrap_or_default();
            let default_sink = graph.query_default_sink();
            let inst = graph.query_bias_audio();

            println!(
                "BIAS FX 2: {}",
                if status.reamp_active {
                    "running (offline re-amp active)"
                } else if status.bias_running {
                    "running"
                } else {
                    "stopped"
                }
            );
            println!(
                "Input:     {}",
                status.input_port.as_deref().unwrap_or("not linked")
            );
            let out_label = status
                .output_sink
                .as_deref()
                .map(|s| {
                    let lbl = format_sink_display(s, &sinks);
                    if is_focusrite_name(s) {
                        format!("{lbl} [plug & play]")
                    } else {
                        lbl
                    }
                })
                .unwrap_or_else(|| "not linked".to_string());
            println!("Output:    {out_label}");
            match inst {
                InstrumentAudioState::Available { volume, .. } => {
                    println!(
                        "Stream:    {}%{}",
                        volume.percent.round() as i32,
                        if volume.muted { " [MUTED]" } else { "" }
                    );
                }
                InstrumentAudioState::Unavailable => {
                    println!("Stream:    unavailable");
                }
            }
            println!(
                "Default:   {}",
                default_sink
                    .as_deref()
                    .map(|s| format_sink_display(s, &sinks))
                    .unwrap_or_else(|| "unknown".to_string())
            );
            println!(
                "Focusrite: {}",
                if status.focusrite_available {
                    "connected"
                } else {
                    "not found"
                }
            );
            0
        }
        "list" => {
            let sinks = match graph.list_sinks() {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let current_out = query_bias_route_status(&graph)
                .ok()
                .and_then(|s| s.output_sink);
            for s in &sinks {
                let marker = if current_out.as_deref() == Some(s.name.as_str()) {
                    "*"
                } else {
                    " "
                };
                let def = if s.is_default { " [default]" } else { "" };
                println!("{marker} {:22} ({}){def}", short_sink_label(s), s.name);
            }
            0
        }
        "unmute" => match graph.query_bias_audio() {
            InstrumentAudioState::Available { id, volume } => {
                if volume.muted {
                    if let Err(e) = graph.set_stream_mute(id, false) {
                        eprintln!("error: failed to unmute BIAS FX 2: {e}");
                        return 1;
                    }
                    if !quiet {
                        println!("Unmuted BIAS FX 2 ({}%)", volume.percent.round() as i32);
                    }
                } else if !quiet {
                    println!(
                        "BIAS FX 2 already unmuted ({}%)",
                        volume.percent.round() as i32
                    );
                }
                0
            }
            InstrumentAudioState::Unavailable => {
                eprintln!("error: BIAS FX 2 stream not found");
                1
            }
        },
        "focusrite" | "restore" => {
            let sinks = graph.list_sinks().unwrap_or_default();
            let focusrite_sink = sinks
                .iter()
                .find(|s| s.is_focusrite)
                .map(|s| s.name.clone());
            let prefs = crate::prefs::load_prefs(&util::state_file_path());
            let default_sink = graph.query_default_sink();
            let status = match query_bias_route_status(&graph) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            if !status.bias_running {
                if !bias_only && let Some(ref fsink) = focusrite_sink {
                    let _ = graph.set_default_sink(fsink);
                }
                let _ = forward_bias_output_change("");
                if !quiet {
                    if focusrite_sink.is_some() {
                        println!("Focusrite set as default output (BIAS FX 2 is not running yet).");
                    } else {
                        println!("Focusrite Scarlett not detected.");
                    }
                }
                return 0;
            }
            match apply_bias_output_route(
                &graph,
                "",
                default_sink.as_deref(),
                &prefs.rec_input_port,
                !bias_only,
                true,
            ) {
                Ok(updated) => {
                    let _ = forward_bias_output_change("");
                    if !quiet {
                        let out_lbl = updated
                            .output_sink
                            .as_deref()
                            .map(|s| format_sink_display(s, &sinks))
                            .unwrap_or_else(|| "none".to_string());
                        println!("BIAS FX 2 routed to {out_lbl} (unmuted).");
                    }
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        "switch" => {
            let query = rest
                .iter()
                .filter(|a| !a.starts_with("--"))
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
            if query.trim().is_empty() {
                eprintln!("error: usage: maple audio switch <sink-query> [--bias-only]");
                return 2;
            }
            let sinks = match graph.list_sinks() {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let q = query.trim().to_ascii_lowercase();
            let Some(matched) = sinks.iter().find(|s| {
                short_sink_label(s).to_ascii_lowercase().contains(&q)
                    || s.name.to_ascii_lowercase().contains(&q)
                    || s.description.to_ascii_lowercase().contains(&q)
            }) else {
                eprintln!("error: no available audio sink matches '{query}'");
                return 1;
            };
            let prefs = crate::prefs::load_prefs(&util::state_file_path());
            let default_sink = graph.query_default_sink();
            let target_pref = if matched.is_focusrite {
                ""
            } else {
                matched.name.as_str()
            };
            match apply_bias_output_route(
                &graph,
                &matched.name,
                default_sink.as_deref(),
                &prefs.rec_input_port,
                !bias_only,
                true,
            ) {
                Ok(_) => {
                    let _ = forward_bias_output_change(target_pref);
                    if !quiet {
                        println!(
                            "BIAS FX 2 routed to {} (unmuted).",
                            short_sink_label(matched)
                        );
                    }
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        other => {
            eprintln!("error: unknown audio subcommand '{other}'");
            print_audio_usage();
            2
        }
    }
}

#[cfg(windows)]
pub fn cmd_audio(_args: &[String]) -> i32 {
    let audio = PlatformAudioIo::new();
    let running = audio.is_bias_process_running();
    let inst = audio.query_bias_audio();
    let sinks = audio.list_sinks().unwrap_or_default();
    println!("BIAS FX 2: {}", if running { "running" } else { "stopped" });
    match inst {
        InstrumentAudioState::Available { volume, .. } => {
            println!(
                "WASAPI:    available ({:.0}%{})",
                volume.percent,
                if volume.muted { " muted" } else { "" }
            );
        }
        InstrumentAudioState::Unavailable => {
            println!("WASAPI:    unavailable (ASIO mode or stopped)");
        }
    }
    println!("Outputs:");
    for s in sinks {
        let star = if s.is_default { "*" } else { " " };
        println!("  {star} {}", s.name);
    }
    0
}

#[cfg(test)]
#[path = "bias_audio_tests.rs"]
mod tests;
