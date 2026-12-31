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
}

#[derive(Clone)]
pub struct InstrumentAudioWorker {
    inner: Arc<(Mutex<PendingInstrumentOps>, Condvar)>,
}

impl InstrumentAudioWorker {
    pub fn with_adapter<F>(adapter: Arc<dyn InstrumentAudio>, on_state: F) -> Self
    where
        F: Fn(InstrumentAudioState) + Send + 'static,
    {
        let inner = Arc::new((
            Mutex::new(PendingInstrumentOps {
                refresh: false,
                set_volume: None,
                set_mute: None,
                known_id: None,
            }),
            Condvar::new(),
        ));
        let worker_inner = inner.clone();
        thread::spawn(move || {
            let (lock, cvar) = &*worker_inner;
            loop {
                let (mut refresh, set_vol, set_mute, mut known_id) = {
                    let mut p = lock.lock().unwrap();
                    while !p.refresh && p.set_volume.is_none() && p.set_mute.is_none() {
                        p = cvar.wait(p).unwrap();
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
                            lock.lock().unwrap().known_id = Some(id);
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
                    lock.lock().unwrap().known_id = next_id;
                    on_state(st);
                }
            }
        });
        Self { inner }
    }

    pub fn request_refresh(&self) {
        let (lock, cvar) = &*self.inner;
        lock.lock().unwrap().refresh = true;
        cvar.notify_one();
    }

    pub fn request_set_volume(&self, pct: f64) {
        let (lock, cvar) = &*self.inner;
        lock.lock().unwrap().set_volume = Some(clamp_instrument_pct(pct));
        cvar.notify_one();
    }

    pub fn request_set_mute(&self, muted: bool) {
        let (lock, cvar) = &*self.inner;
        lock.lock().unwrap().set_mute = Some(muted);
        cvar.notify_one();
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

#[cfg(windows)]
pub fn forward_bias_output_change(_sink: &str) -> bool {
    false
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
mod tests {
    use super::*;
    use crate::audio_io::{BiasPortStatus, FakeAudioIo};

    const MIC1: &str = "alsa_input.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Mic1__source:capture_MONO";
    const MIC2: &str = "alsa_input.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Mic2__source:capture_MONO";
    const SPK_FL: &str =
        "alsa_output.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Line__sink:playback_FL";
    const SPK_FR: &str =
        "alsa_output.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Line__sink:playback_FR";
    const SPK_SINK: &str =
        "alsa_output.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Line__sink";
    const HDMI_FL: &str = "alsa_output.pci-0000_06_00.1.hdmi-stereo:playback_FL";
    const HDMI_FR: &str = "alsa_output.pci-0000_06_00.1.hdmi-stereo:playback_FR";
    const HDMI_SINK: &str = "alsa_output.pci-0000_06_00.1.hdmi-stereo";
    const RECALL_FL: &str = "maple_cap_12345_1:input_FL";
    const RECALL_FR: &str = "maple_cap_12345_1:input_FR";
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
            HDMI_FL.to_string(),
            HDMI_FR.to_string(),
            RECALL_FL.to_string(),
            RECALL_FR.to_string(),
        ]);
        fake
    }

    fn focusrite_links() -> HashSet<(String, String)> {
        [
            (MIC1.to_string(), BIAS_IN.to_string()),
            (BIAS_OUT1.to_string(), SPK_FL.to_string()),
            (BIAS_OUT2.to_string(), SPK_FR.to_string()),
        ]
        .into_iter()
        .collect()
    }

    #[test]
    fn parses_sinks_json_filters_unavailable_and_sorts_focusrite_first() {
        let sample = r#"[
          {
            "index": 10,
            "name": "alsa_output.pci-0000_06_00.1.hdmi-stereo",
            "description": "GA102 High Definition Audio Controller Digital Stereo (HDMI) [AW3423DWF]",
            "ports": [{"name": "hdmi-output-0", "availability": "available"}]
          },
          {
            "index": 11,
            "name": "alsa_output.unplugged",
            "description": "Unplugged Headphones",
            "ports": [{"name": "analog-output-headphones", "availability": "not available"}]
          },
          {
            "index": 12,
            "name": "alsa_output.pci-0000_08_00.4.iec958-stereo",
            "description": "Starship/Matisse HD Audio Controller Digital Stereo (IEC958)",
            "ports": [{"name": "iec958-stereo-output", "availability": "availability unknown"}]
          },
          {
            "index": 13,
            "name": "alsa_output.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Line__sink",
            "description": "Scarlett 2i2 3rd Gen Headphones / Line 1-2",
            "ports": [{"name": "[Out] Line", "availability": "availability unknown"}]
          }
        ]"#;

        let sinks = parse_pactl_sinks_json(sample, HDMI_SINK);
        assert_eq!(sinks.len(), 3);
        assert!(sinks[0].is_focusrite);
        assert_eq!(short_sink_label(&sinks[0]), "Focusrite Scarlett");
        assert!(sinks[1].is_default);
        assert_eq!(short_sink_label(&sinks[1]), "HDMI (AW3423DWF)");
        assert_eq!(short_sink_label(&sinks[2]), "Digital (IEC958)");
    }

    #[test]
    fn inspect_ignores_recall_capture_taps_and_heals_missing_playback() {
        let out_ports = [MIC1, BIAS_OUT1, BIAS_OUT2];
        let in_ports = [BIAS_IN, SPK_FL, SPK_FR, RECALL_FL, RECALL_FR];
        let recall_only: HashSet<_> = [
            (MIC1.to_string(), BIAS_IN.to_string()),
            (BIAS_OUT1.to_string(), RECALL_FL.to_string()),
            (BIAS_OUT2.to_string(), RECALL_FR.to_string()),
        ]
        .into_iter()
        .collect();

        let status = inspect_bias_route(&out_ports, &in_ports, &recall_only);
        assert!(status.bias_running);
        assert!(status.input_linked);
        assert!(!status.output_linked);
        assert_eq!(status.output_sink, None);
        assert!(!status.routed_to_focusrite);
        assert!(!bias_links_present(&recall_only));

        let missing = plan_missing_bias_links(&out_ports, &in_ports, &recall_only, "");
        assert_eq!(
            missing,
            vec![
                (BIAS_OUT1.to_string(), SPK_FL.to_string()),
                (BIAS_OUT2.to_string(), SPK_FR.to_string()),
            ]
        );
    }

    #[test]
    fn switch_output_replaces_playback_only_and_preserves_recall_taps() {
        let out_ports = [MIC1, BIAS_OUT1, BIAS_OUT2];
        let in_ports = [
            BIAS_IN, SPK_FL, SPK_FR, HDMI_FL, HDMI_FR, RECALL_FL, RECALL_FR,
        ];
        let initial: HashSet<_> = [
            (MIC1.to_string(), BIAS_IN.to_string()),
            (BIAS_OUT1.to_string(), HDMI_FL.to_string()),
            (BIAS_OUT2.to_string(), HDMI_FR.to_string()),
            (BIAS_OUT1.to_string(), RECALL_FL.to_string()),
            (BIAS_OUT2.to_string(), RECALL_FR.to_string()),
        ]
        .into_iter()
        .collect();

        let plan =
            plan_switch_bias_output(&out_ports, &in_ports, &initial, "", Some(HDMI_SINK), "")
                .unwrap();
        assert_eq!(plan.resolved_output_sink.as_deref(), Some(SPK_SINK));
        assert_eq!(
            plan.disconnect,
            vec![
                (BIAS_OUT1.to_string(), HDMI_FL.to_string()),
                (BIAS_OUT2.to_string(), HDMI_FR.to_string()),
            ]
        );
        assert_eq!(
            plan.connect,
            vec![
                (BIAS_OUT1.to_string(), SPK_FL.to_string()),
                (BIAS_OUT2.to_string(), SPK_FR.to_string()),
            ]
        );
    }

    #[test]
    fn heals_missing_links_after_two_consecutive_misses() {
        let fake = fake_with_default_ports();
        let mut healer = BiasRouteHealer::new();

        // First miss: debounced, no links connected yet.
        assert!(
            healer
                .poll_once(&fake, "", "", Some(HDMI_SINK))
                .connected
                .is_empty()
        );
        assert!(fake.links().is_empty());

        // Second consecutive miss: reconnects Scarlett -> BIAS and BIAS -> Scarlett.
        let outcome = healer.poll_once(&fake, "", "", Some(HDMI_SINK));
        assert_eq!(outcome.connected.len(), 3);
        assert!(!outcome.should_unmute_bias);
        assert_eq!(fake.links(), focusrite_links());
    }

    #[test]
    fn post_reamp_transition_heals_immediately_and_requests_unmute() {
        let fake = fake_with_default_ports();
        fake.set_output_ports(vec![
            MIC1.to_string(),
            BIAS_OUT1.to_string(),
            BIAS_OUT2.to_string(),
            "reamp_play_99:output_MONO".to_string(),
        ]);
        let mut healer = BiasRouteHealer::new();

        let during = healer.poll_once(&fake, "", "", Some(HDMI_SINK));
        assert!(during.status.reamp_active);
        assert!(during.connected.is_empty());
        assert!(fake.links().is_empty());

        // Reamp ends: ports vanish and links are still absent -> immediate heal + unmute flag.
        fake.set_output_ports(vec![
            MIC1.to_string(),
            BIAS_OUT1.to_string(),
            BIAS_OUT2.to_string(),
        ]);
        let after = healer.poll_once(&fake, "", "", Some(HDMI_SINK));
        assert!(!after.status.reamp_active);
        assert_eq!(after.connected.len(), 3);
        assert!(after.should_unmute_bias);
        assert!(after.status.routed_to_focusrite);
        assert_eq!(fake.links(), focusrite_links());
    }

    #[test]
    fn focusrite_hotplug_auto_switches_only_when_preferred_sink_is_auto() {
        let fake = FakeAudioIo::new(BiasPortStatus::Unavailable);
        fake.set_output_ports(vec![
            MIC1.to_string(),
            BIAS_OUT1.to_string(),
            BIAS_OUT2.to_string(),
        ]);
        fake.set_input_ports(vec![
            BIAS_IN.to_string(),
            HDMI_FL.to_string(),
            HDMI_FR.to_string(),
        ]);
        fake.set_links(
            [
                (MIC1.to_string(), BIAS_IN.to_string()),
                (BIAS_OUT1.to_string(), HDMI_FL.to_string()),
                (BIAS_OUT2.to_string(), HDMI_FR.to_string()),
                (BIAS_OUT1.to_string(), RECALL_FL.to_string()),
            ]
            .into_iter()
            .collect(),
        );
        let mut healer = BiasRouteHealer::new();
        let initial = healer.poll_once(&fake, "", "", Some(HDMI_SINK));
        assert!(!initial.status.focusrite_available);

        // Plug Focusrite in while preferred_sink is "" (Auto) -> switches to Focusrite & keeps Recall tap.
        fake.set_input_ports(vec![
            BIAS_IN.to_string(),
            SPK_FL.to_string(),
            SPK_FR.to_string(),
            HDMI_FL.to_string(),
            HDMI_FR.to_string(),
        ]);
        let hot = healer.poll_once(&fake, "", "", Some(HDMI_SINK));
        assert!(hot.status.routed_to_focusrite);
        assert!(
            fake.links()
                .contains(&(BIAS_OUT1.to_string(), RECALL_FL.to_string()))
        );
        assert!(
            fake.links()
                .contains(&(BIAS_OUT1.to_string(), SPK_FL.to_string()))
        );
        assert!(
            !fake
                .links()
                .contains(&(BIAS_OUT1.to_string(), HDMI_FL.to_string()))
        );

        // Explicit non-Focusrite preference is respected on hotplug.
        let fake2 = FakeAudioIo::new(BiasPortStatus::Unavailable);
        fake2.set_output_ports(vec![
            MIC1.to_string(),
            BIAS_OUT1.to_string(),
            BIAS_OUT2.to_string(),
        ]);
        fake2.set_input_ports(vec![
            BIAS_IN.to_string(),
            HDMI_FL.to_string(),
            HDMI_FR.to_string(),
        ]);
        fake2.set_links(
            [
                (MIC1.to_string(), BIAS_IN.to_string()),
                (BIAS_OUT1.to_string(), HDMI_FL.to_string()),
                (BIAS_OUT2.to_string(), HDMI_FR.to_string()),
            ]
            .into_iter()
            .collect(),
        );
        let mut healer2 = BiasRouteHealer::new();
        let _ = healer2.poll_once(&fake2, "", HDMI_SINK, Some(HDMI_SINK));
        fake2.set_input_ports(vec![
            BIAS_IN.to_string(),
            SPK_FL.to_string(),
            SPK_FR.to_string(),
            HDMI_FL.to_string(),
            HDMI_FR.to_string(),
        ]);
        let stayed = healer2.poll_once(&fake2, "", HDMI_SINK, Some(HDMI_SINK));
        assert!(!stayed.status.routed_to_focusrite);
        assert_eq!(stayed.status.output_sink.as_deref(), Some(HDMI_SINK));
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

        assert!(healer.poll_once(&fake, "", "", None).connected.is_empty());
        assert!(healer.poll_once(&fake, "", "", None).connected.is_empty());
        assert!(fake.links().is_empty());
    }

    #[test]
    fn bias_not_running_leaves_graph_untouched() {
        let fake = FakeAudioIo::new(BiasPortStatus::Unavailable);
        fake.set_output_ports(vec![MIC1.to_string(), MIC2.to_string()]);
        fake.set_input_ports(vec![SPK_FL.to_string(), SPK_FR.to_string()]);
        let mut healer = BiasRouteHealer::new();

        assert!(healer.poll_once(&fake, "", "", None).connected.is_empty());
        assert!(healer.poll_once(&fake, "", "", None).connected.is_empty());
        assert!(fake.links().is_empty());
    }

    #[test]
    fn bias_route_worker_reports_unsupported_switch_when_link_routing_disabled() {
        struct NonGraphFake {
            inner: FakeAudioIo,
        }

        impl PipeWireGraph for NonGraphFake {
            fn supports_link_routing(&self) -> bool {
                false
            }

            fn list_output_ports(&self) -> Result<Vec<String>, String> {
                Err("unsupported".to_string())
            }

            fn list_input_ports(&self) -> Result<Vec<String>, String> {
                Err("unsupported".to_string())
            }

            fn list_links(&self) -> Result<HashSet<(String, String)>, String> {
                Err("unsupported".to_string())
            }

            fn connect_link(&self, _src: &str, _dst: &str) -> Result<(), String> {
                Err("unsupported".to_string())
            }

            fn disconnect_link(&self, _src: &str, _dst: &str) -> Result<(), String> {
                Err("unsupported".to_string())
            }
        }

        impl AudioSinkControl for NonGraphFake {
            fn list_sinks(&self) -> Result<Vec<AudioSinkInfo>, String> {
                self.inner.list_sinks()
            }

            fn query_default_sink(&self) -> Option<String> {
                self.inner.query_default_sink()
            }

            fn set_default_sink(&self, sink_name: &str) -> Result<(), String> {
                self.inner.set_default_sink(sink_name)
            }
        }

        impl InstrumentAudio for NonGraphFake {
            fn query_bias_audio(&self) -> InstrumentAudioState {
                self.inner.query_bias_audio()
            }

            fn set_stream_volume(&self, id: u32, pct: f64) -> Result<(), String> {
                self.inner.set_stream_volume(id, pct)
            }

            fn set_stream_mute(&self, id: u32, muted: bool) -> Result<(), String> {
                self.inner.set_stream_mute(id, muted)
            }

            fn is_bias_process_running(&self) -> bool {
                self.inner.is_bias_process_running()
            }
        }

        let fake = FakeAudioIo::new(BiasPortStatus::Unavailable);
        fake.set_bias_process_running(Some(true));
        fake.set_sinks(vec![AudioSinkInfo {
            index: 1,
            name: "Focusrite Scarlett 2i2 USB".to_string(),
            description: "Focusrite Scarlett 2i2 USB".to_string(),
            is_focusrite: true,
            is_default: true,
        }]);
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = BiasRouteWorker::with_adapter(
            Arc::new(NonGraphFake { inner: fake }),
            Arc::new(Mutex::new(String::new())),
            move |snap| {
                let _ = tx.send(snap);
            },
        );

        worker.request_switch_output("Speakers".to_string(), true, true);
        let snap = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(snap.status.bias_running);
        assert!(snap.status.focusrite_available);
        assert!(snap.status.routed_to_focusrite);
        assert!(
            snap.last_error
                .as_deref()
                .is_some_and(|e| e.contains("Windows Sound settings"))
        );
    }

    #[test]
    fn healer_reports_focusrite_hotplug_even_when_bias_not_running() {
        let graph = FakeAudioIo::new(BiasPortStatus::Unavailable);
        let mut healer = BiasRouteHealer::new();

        // First poll: no Focusrite, no BIAS FX 2.
        let o1 = healer.poll_once(&graph, "", "", None);
        assert!(!o1.focusrite_hotplugged);

        // Plug Focusrite in while BIAS FX 2 is stopped.
        graph.set_input_ports(vec![SPK_FL.to_string(), SPK_FR.to_string()]);
        let o2 = healer.poll_once(&graph, "", "", None);
        assert!(!o2.status.bias_running);
        assert!(o2.status.focusrite_available);
        assert!(o2.focusrite_hotplugged);

        // Subsequent poll stays false (edge-triggered).
        let o3 = healer.poll_once(&graph, "", "", None);
        assert!(!o3.focusrite_hotplugged);
    }

    struct GatedInstrumentAudio {
        inner: FakeAudioIo,
        gate_next_query: AtomicBool,
        entered_tx: std::sync::mpsc::Sender<()>,
        release_rx: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl InstrumentAudio for GatedInstrumentAudio {
        fn query_bias_audio(&self) -> InstrumentAudioState {
            if self.gate_next_query.swap(false, Ordering::AcqRel) {
                let _ = self.entered_tx.send(());
                let _ = self.release_rx.lock().unwrap().recv();
            }
            self.inner.query_bias_audio()
        }

        fn set_stream_volume(&self, id: u32, pct: f64) -> Result<(), String> {
            self.inner.set_stream_volume(id, pct)
        }

        fn set_stream_mute(&self, id: u32, muted: bool) -> Result<(), String> {
            self.inner.set_stream_mute(id, muted)
        }
    }

    fn wait_until(mut cond: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if cond() {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for condition");
    }

    #[test]
    fn worker_discovers_stream_id_and_applies_mute_and_volume() {
        let fake = FakeAudioIo::ready_bias();
        fake.set_bias_audio_state(InstrumentAudioState::Available {
            id: 77,
            volume: crate::audio_io::InstrumentVolume {
                percent: 100.0,
                muted: false,
            },
        });
        let worker = InstrumentAudioWorker::with_adapter(Arc::new(fake.clone()), |_| {});

        worker.request_set_mute(true);
        worker.request_set_volume(120.0);

        wait_until(|| {
            fake.mute_calls() == vec![(77, true)] && fake.volume_calls() == vec![(77, 120.0)]
        });
        assert_eq!(fake.query_bias_audio_calls(), 1);
    }

    #[test]
    fn worker_coalesces_rapid_volume_and_mute_requests_to_latest_value() {
        let fake = FakeAudioIo::ready_bias();
        fake.set_bias_audio_state(InstrumentAudioState::Available {
            id: 42,
            volume: crate::audio_io::InstrumentVolume {
                percent: 80.0,
                muted: false,
            },
        });
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let gated = Arc::new(GatedInstrumentAudio {
            inner: fake.clone(),
            gate_next_query: AtomicBool::new(true),
            entered_tx,
            release_rx: Mutex::new(release_rx),
        });
        let (state_tx, state_rx) = std::sync::mpsc::channel();
        let worker = InstrumentAudioWorker::with_adapter(gated, move |st| {
            let _ = state_tx.send(st);
        });

        // Hold worker inside an initial refresh so subsequent requests coalesce in PendingInstrumentOps.
        worker.request_refresh();
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker entered gated refresh");

        worker.request_set_volume(25.0);
        worker.request_set_volume(60.0);
        worker.request_set_volume(175.0); // clamped to MAX_INSTRUMENT_PCT (150.0)
        worker.request_set_mute(true);
        worker.request_set_mute(false);

        release_tx.send(()).unwrap();
        let _ = state_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("initial refresh state");

        wait_until(|| fake.volume_calls().len() == 1 && fake.mute_calls().len() == 1);
        assert_eq!(fake.volume_calls(), vec![(42, 150.0)]);
        assert_eq!(fake.mute_calls(), vec![(42, false)]);
    }

    #[test]
    fn worker_refreshes_on_error_and_retries_against_new_stream_id() {
        let fake = FakeAudioIo::ready_bias();
        fake.set_bias_audio_state(InstrumentAudioState::Available {
            id: 10,
            volume: crate::audio_io::InstrumentVolume {
                percent: 90.0,
                muted: false,
            },
        });
        let (state_tx, state_rx) = std::sync::mpsc::channel();
        let worker = InstrumentAudioWorker::with_adapter(Arc::new(fake.clone()), move |st| {
            let _ = state_tx.send(st);
        });

        worker.request_refresh();
        assert_eq!(
            state_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            InstrumentAudioState::Available {
                id: 10,
                volume: crate::audio_io::InstrumentVolume {
                    percent: 90.0,
                    muted: false
                }
            }
        );

        // Simulate BIAS FX 2 restarting with stream id 99 while worker still caches 10.
        fake.set_bias_audio_state(InstrumentAudioState::Available {
            id: 99,
            volume: crate::audio_io::InstrumentVolume {
                percent: 100.0,
                muted: false,
            },
        });
        fake.fail_next_set_volume("stream 10 stale");
        worker.request_set_volume(75.0);

        assert_eq!(
            state_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            InstrumentAudioState::Available {
                id: 99,
                volume: crate::audio_io::InstrumentVolume {
                    percent: 100.0,
                    muted: false
                }
            }
        );

        // Next volume change uses refreshed id 99 and succeeds.
        worker.request_set_volume(75.0);
        wait_until(|| fake.volume_calls() == vec![(10, 75.0), (99, 75.0)]);
    }

    #[test]
    fn worker_reports_unavailable_when_bias_missing_on_mute() {
        let fake = FakeAudioIo::new(BiasPortStatus::Unavailable);
        let (state_tx, state_rx) = std::sync::mpsc::channel();
        let worker = InstrumentAudioWorker::with_adapter(Arc::new(fake.clone()), move |st| {
            let _ = state_tx.send(st);
        });

        worker.request_set_mute(true);
        assert_eq!(
            state_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            InstrumentAudioState::Unavailable
        );
        assert!(fake.mute_calls().is_empty());
    }
}
