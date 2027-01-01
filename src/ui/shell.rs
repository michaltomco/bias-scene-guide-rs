//! Expand-phase split handle pairing immutable [`UiShell`] (outside `RefCell`),
//! mutable GLib [`UiRuntime`], and headless [`crate::app_state::AppState`].
//!
//! Zero circular ownership: neither `UiShell`, `UiRuntime`, nor `AppState` holds
//! an `Rc<UiApp>`. Unmigrated UI modules continue using `App.shell: Option<ShellViews>`
//! until #252 and #253 migrate them onto `UiApp`.

use super::playback_adapters::MpvPlayerAdapter;
use super::{
    Button, CssProvider, DrawingArea, Entry, Label, Overlay, Scale, ScrolledWindow, ShellViews,
    Window, click_audio, glib, kit, looper, practice_rec, recording,
};
use crate::app_state::AppState;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Immutable header handles needed by Batch 1 UI modules without borrowing `App`.
pub(super) struct HeaderShellRefs {
    pub(super) card_overlay: Overlay,
    pub(super) sheet_host: kit::SheetHost,
    pub(super) songs_btn: Button,
    pub(super) app_settings_btn: Button,
    pub(super) app_settings_drawer: gtk4::Box,
    pub(super) overflow: OverflowShellRefs,
    pub(super) compact_mode: Cell<bool>,
}

pub(super) struct OverflowShellRefs {
    pub(super) btn: Button,
    pub(super) icon: kit::IconView,
    pub(super) drawer: gtk4::Box,
    pub(super) stack: gtk4::Stack,
    pub(super) tr_lbl: Label,
    pub(super) met_toggle: (Button, DrawingArea),
    pub(super) met_scale: Scale,
    pub(super) met_pct: Label,
    pub(super) met_sound_btns: Vec<(click_audio::MetronomeSound, Button, DrawingArea)>,
}

pub(super) struct MixShellRefs {
    pub(super) btn: Button,
    pub(super) drawer: gtk4::Box,
}

pub(super) struct SoundShellRefs {
    pub(super) vol_btn: Button,
    pub(super) vol_icon: DrawingArea,
    pub(super) vol_scale: Scale,
    pub(super) vol_box: gtk4::Box,
    pub(super) drawer: gtk4::Box,
    pub(super) play_mute_icon: DrawingArea,
    pub(super) transpose_entry: Entry,
    pub(super) transpose_minus_btn: Button,
    pub(super) transpose_plus_btn: Button,
}

pub(super) struct BiasShellRefs {
    pub(super) btn: Button,
    pub(super) drawer: gtk4::Box,
    pub(super) preset_btn: Button,
    pub(super) presets_menu: gtk4::Box,
    pub(super) presets_scroll: ScrolledWindow,
    pub(super) sink_toggle_btn: Button,
    pub(super) sinks_menu: gtk4::Box,
    pub(super) sinks_scroll: ScrolledWindow,
    pub(super) inst_vol_box: gtk4::Box,
    pub(super) inst_vol_icon: DrawingArea,
    pub(super) inst_vol_scale: Scale,
    pub(super) inst_vol_pct_lbl: Label,
}

pub(super) struct MetroShellRefs {
    pub(super) btn: Button,
    pub(super) icon: DrawingArea,
    pub(super) drawer: gtk4::Box,
    pub(super) vol_row: gtk4::Box,
    pub(super) power_btn: Button,
    pub(super) power_icon: kit::IconView,
    pub(super) mute_icon: DrawingArea,
    pub(super) preset_btns: Vec<(click_audio::MetronomeSound, Button, DrawingArea)>,
    pub(super) offset_entry: Entry,
}

pub(super) struct TransportShellRefs {
    pub(super) timeline: DrawingArea,
    pub(super) count_in_lbl: Label,
    pub(super) edit_btn: Button,
    pub(super) loop_btn: Button,
    pub(super) loop_icon: DrawingArea,
    pub(super) rec_btn: Button,
    pub(super) rec_icon: DrawingArea,
    pub(super) mix: MixShellRefs,
    pub(super) sound: SoundShellRefs,
    pub(super) bias: BiasShellRefs,
    pub(super) metro: MetroShellRefs,
}

pub(super) struct TabsShellRefs {
    pub(super) canvas: crate::tab_view::TabCanvas,
    pub(super) parts_menu: gtk4::Box,
    pub(super) parts_scroll: ScrolledWindow,
    pub(super) part_toggle_btn: Button,
    pub(super) settings_btn: Button,
    pub(super) settings_box: gtk4::Box,
}

pub(super) struct EditShellRefs {
    pub(super) drawer: gtk4::Box,
    pub(super) scroll: ScrolledWindow,
}

pub(super) struct TunerShellRefs {
    pub(super) btn: Button,
    pub(super) drawer: gtk4::Box,
    pub(super) canvas: DrawingArea,
    pub(super) preset_btn: Button,
    pub(super) presets_menu: gtk4::Box,
    pub(super) presets_scroll: ScrolledWindow,
    pub(super) tuning_scroll: ScrolledWindow,
}

pub(super) struct SongsShellRefs {
    pub(super) drawer: gtk4::Box,
}

/// Immutable GTK view handles shared via `Rc<UiShellViews>` outside `RefCell<App>`.
/// Populated once in `build_shell` so Batch 1 modules read widgets with zero `App` borrows.
pub(super) struct UiShellViews {
    pub(super) header: HeaderShellRefs,
    pub(super) transport: TransportShellRefs,
    pub(super) tabs: TabsShellRefs,
    pub(super) recording: recording::RecordingView,
    pub(super) recording_compact_applied: Cell<Option<bool>>,
    pub(super) looper: looper::LooperView,
    pub(super) practice: practice_rec::PracticeRecView,
    pub(super) edit: EditShellRefs,
    pub(super) tuner: TunerShellRefs,
    pub(super) songs: SongsShellRefs,
}

thread_local! {
    static CURRENT_VIEWS: RefCell<Option<Rc<UiShellViews>>> = const { RefCell::new(None) };
}

pub(super) fn register_views(views: &ShellViews) {
    let shared = Rc::new(UiShellViews {
        header: HeaderShellRefs {
            card_overlay: views.header.card_overlay.clone(),
            sheet_host: views.header.sheet_host.clone(),
            songs_btn: views.header.songs_btn.clone(),
            app_settings_btn: views.header.app_settings_btn.clone(),
            app_settings_drawer: views.header.app_settings_drawer.clone(),
            overflow: OverflowShellRefs {
                btn: views.header.overflow.btn.clone(),
                icon: views.header.overflow.icon.clone(),
                drawer: views.header.overflow.drawer.clone(),
                stack: views.header.overflow.stack.clone(),
                tr_lbl: views.header.overflow.tr_lbl.clone(),
                met_toggle: views.header.overflow.met_toggle.clone(),
                met_scale: views.header.overflow.met_scale.clone(),
                met_pct: views.header.overflow.met_pct.clone(),
                met_sound_btns: views.header.overflow.met_sound_btns.clone(),
            },
            compact_mode: Cell::new(views.header.compact_mode),
        },
        transport: TransportShellRefs {
            timeline: views.transport.timeline.clone(),
            count_in_lbl: views.transport.count_in_lbl.clone(),
            edit_btn: views.transport.edit_btn.clone(),
            loop_btn: views.transport.loop_btn.clone(),
            loop_icon: views.transport.loop_icon.clone(),
            rec_btn: views.transport.rec_btn.clone(),
            rec_icon: views.transport.rec_icon.clone(),
            mix: MixShellRefs {
                btn: views.transport.mix.btn.clone(),
                drawer: views.transport.mix.drawer.clone(),
            },
            sound: SoundShellRefs {
                vol_btn: views.transport.sound.vol_btn.clone(),
                vol_icon: views.transport.sound.vol_icon.clone(),
                vol_scale: views.transport.sound.vol_scale.clone(),
                vol_box: views.transport.sound.vol_box.clone(),
                drawer: views.transport.sound.drawer.clone(),
                play_mute_icon: views.transport.sound.play_mute_icon.clone(),
                transpose_entry: views.transport.sound.transpose_entry.clone(),
                transpose_minus_btn: views.transport.sound.transpose_minus_btn.clone(),
                transpose_plus_btn: views.transport.sound.transpose_plus_btn.clone(),
            },
            bias: BiasShellRefs {
                btn: views.transport.bias.btn.clone(),
                drawer: views.transport.bias.drawer.clone(),
                preset_btn: views.transport.bias.preset_btn.clone(),
                presets_menu: views.transport.bias.presets_menu.clone(),
                presets_scroll: views.transport.bias.presets_scroll.clone(),
                sink_toggle_btn: views.transport.bias.sink_toggle_btn.clone(),
                sinks_menu: views.transport.bias.sinks_menu.clone(),
                sinks_scroll: views.transport.bias.sinks_scroll.clone(),
                inst_vol_box: views.transport.bias.inst_vol_box.clone(),
                inst_vol_icon: views.transport.bias.inst_vol_icon.clone(),
                inst_vol_scale: views.transport.bias.inst_vol_scale.clone(),
                inst_vol_pct_lbl: views.transport.bias.inst_vol_pct_lbl.clone(),
            },
            metro: MetroShellRefs {
                btn: views.transport.metro.btn.clone(),
                icon: views.transport.metro.icon.clone(),
                drawer: views.transport.metro.drawer.clone(),
                vol_row: views.transport.metro.vol_row.clone(),
                power_btn: views.transport.metro.power_btn.clone(),
                power_icon: views.transport.metro.power_icon.clone(),
                mute_icon: views.transport.metro.mute_icon.clone(),
                preset_btns: views.transport.metro.preset_btns.clone(),
                offset_entry: views.transport.metro.offset_entry.clone(),
            },
        },
        tabs: TabsShellRefs {
            canvas: views.tabs.canvas.clone(),
            parts_menu: views.tabs.parts_menu.clone(),
            parts_scroll: views.tabs.parts_scroll.clone(),
            part_toggle_btn: views.tabs.part_toggle_btn.clone(),
            settings_btn: views.tabs.settings_btn.clone(),
            settings_box: views.tabs.settings_box.clone(),
        },
        recording: views.recording.clone(),
        recording_compact_applied: Cell::new(views.recording.compact_applied),
        looper: views.drawers.looper.clone(),
        practice: views.drawers.practice.clone(),
        edit: EditShellRefs {
            drawer: views.drawers.edit.drawer.clone(),
            scroll: views.drawers.edit.scroll.clone(),
        },
        tuner: TunerShellRefs {
            btn: views.drawers.tuner.btn.clone(),
            drawer: views.drawers.tuner.drawer.clone(),
            canvas: views.drawers.tuner.canvas.clone(),
            preset_btn: views.drawers.tuner.preset_btn.clone(),
            presets_menu: views.drawers.tuner.presets_menu.clone(),
            presets_scroll: views.drawers.tuner.presets_scroll.clone(),
            tuning_scroll: views.drawers.tuner.tuning_scroll.clone(),
        },
        songs: SongsShellRefs {
            drawer: views.drawers.songs.drawer.clone(),
        },
    });
    CURRENT_VIEWS.with(|slot| {
        *slot.borrow_mut() = Some(shared);
    });
}

pub(super) fn set_compact_mode(is_compact: bool) {
    CURRENT_VIEWS.with(|slot| {
        if let Some(views) = slot.borrow().as_ref() {
            views.header.compact_mode.set(is_compact);
        }
    });
}

pub(super) fn current_views() -> Option<Rc<UiShellViews>> {
    CURRENT_VIEWS.with(|slot| slot.borrow().clone())
}

pub(super) fn with_views<R>(f: impl FnOnce(&UiShellViews) -> R) -> Option<R> {
    let views = current_views()?;
    Some(f(&views))
}

/// Immutable GTK shell handles built once at startup and shared via `Rc<UiShell>`
/// outside any `RefCell`.
#[allow(dead_code)] // Expand-phase seam consumed by #252/#253 migrations.
pub(super) struct UiShell {
    pub(super) win: Window,
    pub(super) theme_registry: kit::ThemeRegistry,
    pub(super) help_ctrl: kit::HelpController,
    pub(super) css_provider: Option<CssProvider>,
}

/// Mutable GLib/GTK runtime state kept outside pure-Rust [`AppState`].
#[allow(dead_code)] // Expand-phase seam consumed by #252/#253 migrations.
pub(super) struct UiRuntime {
    pub(super) main_loop: glib::MainLoop,
    pub(super) capture_mode: bool,
}

/// Lightweight cloneable handle pairing immutable [`UiShell`], mutable [`UiRuntime`],
/// and headless [`AppState`].
#[allow(dead_code)] // Expand-phase seam consumed by #252/#253 migrations.
#[derive(Clone)]
pub(super) struct UiApp {
    pub(super) shell: Rc<UiShell>,
    pub(super) runtime: Rc<RefCell<UiRuntime>>,
    pub(super) state: Rc<RefCell<AppState<MpvPlayerAdapter>>>,
}

#[allow(dead_code)] // Expand-phase seam consumed by #252/#253 migrations.
impl UiApp {
    pub(super) fn new(
        shell: Rc<UiShell>,
        runtime: UiRuntime,
        state: AppState<MpvPlayerAdapter>,
    ) -> Self {
        Self {
            shell,
            runtime: Rc::new(RefCell::new(runtime)),
            state: Rc::new(RefCell::new(state)),
        }
    }
}
