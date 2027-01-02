use super::*;

mod controls;
mod session;
mod slots;
mod takes;
mod view;

#[cfg(test)]
pub(super) mod tests;

pub(super) use controls::{
    refresh_rec_btn_app, refresh_rec_controls_app, refresh_rec_layout, refresh_rec_layout_app,
    refresh_rec_tabs, refresh_rec_tabs_borrowed, request_rec_mix_decode, set_rec_status,
    set_rec_status_app, sync_rec_slot_entries, update_rec_meter_app,
};
pub(super) use session::{
    CtlIpcCommand, apply_record_launch_request, handle_rec_event, set_rec_dry_monitor_enabled,
    set_rec_open, start_ctl_ipc_listener,
};
#[cfg(test)]
use slots::group_rec_slots;
pub(super) use slots::{
    apply_rec_slot_window, load_rec_slots_for_song, rebuild_rec_slot_pills, select_rec_slot,
    set_rec_scene_picker_open, ungroup_rec_slot,
};
pub(super) use takes::{ensure_rec_anim, rebuild_rec_takes, toggle_rec_backing, toggle_rec_record};
pub(super) use view::{RecordingView, build_rec_drawer};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RecLayoutMode {
    Wide,
    Compact,
}

pub(super) fn rec_layout_mode(compact: bool) -> RecLayoutMode {
    if compact {
        RecLayoutMode::Compact
    } else {
        RecLayoutMode::Wide
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RecMeterZone {
    Normal,
    Warn,
    Hot,
}

pub(super) fn rec_meter_level(peak_dbfs: f64) -> (f64, RecMeterZone) {
    let frac = ((peak_dbfs + 60.0) / 60.0).clamp(0.0, 1.0);
    let zone = if peak_dbfs >= -1.0 {
        RecMeterZone::Hot
    } else if peak_dbfs >= -9.0 {
        RecMeterZone::Warn
    } else {
        RecMeterZone::Normal
    };
    (frac, zone)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RecScenePickerTarget {
    pub(super) target_loop_idx: usize,
    pub(super) scene: i32,
    pub(super) badge: String,
    pub(super) name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RecScenePickerState {
    pub(super) active_idx: usize,
    pub(super) current_scene: i32,
    pub(super) current_badge: String,
    pub(super) is_grouped: bool,
    pub(super) targets: Vec<RecScenePickerTarget>,
}

pub(super) fn rec_scene_picker_state(
    loops: &[RecordingLoop],
    selected_idx: usize,
) -> Option<RecScenePickerState> {
    let cur = loops.get(selected_idx)?;
    let badges = rec_store::loop_badges(loops);
    let is_grouped = rec_store::loop_is_grouped(loops, selected_idx);
    let mut seen_scenes = std::collections::BTreeSet::new();
    let mut targets = Vec::new();
    for (idx, lp) in loops.iter().enumerate() {
        if idx == selected_idx || lp.target_scene == cur.target_scene {
            continue;
        }
        if seen_scenes.insert(lp.target_scene) {
            targets.push(RecScenePickerTarget {
                target_loop_idx: idx,
                scene: lp.target_scene,
                badge: badges[idx].clone(),
                name: lp.name.clone(),
            });
        }
    }
    Some(RecScenePickerState {
        active_idx: selected_idx,
        current_scene: cur.target_scene,
        current_badge: badges[selected_idx].clone(),
        is_grouped,
        targets,
    })
}

pub(super) fn reparent_to(widget: &impl IsA<Widget>, target: &gtk4::Box) {
    let w = widget.as_ref();
    if let Some(parent) = w.parent()
        && let Some(pbox) = parent.downcast_ref::<gtk4::Box>()
    {
        if pbox == target {
            return;
        }
        pbox.remove(w);
    }
    target.append(w);
}

thread_local! {
    pub(super) static REBUILD_TAKES_ACTIVE: Cell<bool> = const { Cell::new(false) };
    pub(super) static REBUILD_PILLS_ACTIVE: Cell<bool> = const { Cell::new(false) };
    pub(super) static REFRESH_TABS_ACTIVE: Cell<bool> = const { Cell::new(false) };
    pub(super) static SYNC_ENTRIES_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn run_guarded(active: &'static std::thread::LocalKey<Cell<bool>>, f: impl FnOnce()) {
    if active.with(Cell::get) {
        return;
    }
    struct ResetActive(&'static std::thread::LocalKey<Cell<bool>>);
    impl Drop for ResetActive {
        fn drop(&mut self) {
            self.0.with(|a| a.set(false));
        }
    }
    active.with(|a| a.set(true));
    let _reset = ResetActive(active);
    f();
}

pub(super) fn rec_hotkey_to_slot_idx(key: Key, slot_count: usize) -> Option<usize> {
    let cap = slot_count.min(song_catalog::MAX_SCENES as usize) as i32;
    hotkey_to_scene(key, cap).map(|n| (n - 1) as usize)
}

pub(super) fn rec_seed_max_scenes(
    has_active_preset_set: bool,
    preset_uuid: &str,
    active_capacity: i32,
) -> Option<i32> {
    if has_active_preset_set || !preset_uuid.is_empty() {
        Some(active_capacity)
    } else {
        None
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RecPillMeta {
    label: String,
    tooltip: String,
    is_empty: bool,
    is_done: bool,
    group_scene: Option<u8>,
}

pub(super) fn build_rec_pill_meta(
    loops: &[RecordingLoop],
    idx: usize,
    has_any_take: bool,
    has_main: bool,
    badge: &str,
) -> RecPillMeta {
    let lp = &loops[idx];
    let is_grouped = rec_store::loop_is_grouped(loops, idx);
    let label = badge.to_string();
    let mut tooltip = if is_grouped {
        format!(
            "Scene {} ({}, loop {}) — {} ({:.1}s loop · {:.0} BPM)",
            lp.target_scene,
            badge,
            lp.num,
            lp.name,
            lp.riff_duration_s(),
            lp.bpm
        )
    } else {
        format!(
            "Scene {} — {} ({:.1}s loop · {:.0} BPM)",
            lp.target_scene,
            lp.name,
            lp.riff_duration_s(),
            lp.bpm
        )
    };
    if !has_any_take {
        tooltip.push_str(" · Empty (skipped)");
    }
    if is_grouped {
        tooltip.push_str(" · Drag out to ungroup");
    } else {
        tooltip.push_str(" · Drag onto another pill to group");
    }
    let group_scene = if is_grouped {
        Some(lp.target_scene.clamp(1, song_catalog::MAX_SCENES) as u8)
    } else {
        None
    };
    RecPillMeta {
        label,
        tooltip,
        is_empty: !has_any_take,
        is_done: has_main,
        group_scene,
    }
}
