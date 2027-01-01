//! Contracted split handle pairing immutable [`UiShell`] (outside `RefCell`),
//! mutable GLib [`UiRuntime`], and headless [`crate::app_state::AppState`].
//!
//! Zero circular ownership: neither `UiShell`, `UiRuntime`, nor `AppState` holds
//! an `Rc<UiApp>`. All shell views live in immutable `Rc<UiShellViews>` outside
//! `RefCell<App>`.

use super::playback_adapters::MpvPlayerAdapter;
use super::{
    Button, CssProvider, DrawingArea, Entry, Label, Overlay, Scale, ScrolledWindow, ShellViews,
    SizeGroup, TabCanvas, WaveformWidget, Window, click_audio, glib, kit, looper, practice_rec,
    recording,
};
use crate::app_state::AppState;
use crate::retune::InstrumentTab;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Lightweight cloneable GTK handle snapshot for Batch 2 modules (#253).
/// Built once from [`ShellViews`] at the end of `build_shell` so Batch 2 reads
/// widgets directly through `&UiShell` without accessing `App.shell`.
#[allow(dead_code)] // Fields consumed incrementally as #253/#254 contract App.shell.
pub(super) struct HeaderHandles {
    pub(super) compact_mode: bool,
    pub(super) sheet_host: kit::SheetHost,
    pub(super) songs_btn: Button,
    pub(super) top_dock: gtk4::Box,
    pub(super) card_overlay: Overlay,
}

#[allow(dead_code)]
pub(super) struct TransportHandles {
    pub(super) tab_ctrl_sep: gtk4::Separator,
    pub(super) edit_btn: Button,
    pub(super) edit_icon: DrawingArea,
    pub(super) mix_btn: Button,
    pub(super) mix_mode_btns: BTreeMap<String, Button>,
    pub(super) bias_presets_box: gtk4::Box,
    pub(super) transpose_entry: Entry,
    pub(super) scene_semaphore_box: gtk4::Box,
    pub(super) rec_btn: Button,
    pub(super) timeline: DrawingArea,
}

#[allow(dead_code)]
pub(super) struct TabsHandles {
    pub(super) settings_box: gtk4::Box,
    pub(super) canvas: TabCanvas,
    pub(super) status_lbl: Label,
    pub(super) setup_box: gtk4::Box,
    pub(super) loaded_box: gtk4::Box,
    pub(super) file_lbl: Label,
    pub(super) delete_btn: Button,
    pub(super) parts_section: gtk4::Box,
    pub(super) part_lbl: Label,
    pub(super) part_tuning_lbl: Label,
    pub(super) offset_entry: Entry,
    pub(super) parts_list: gtk4::Box,
    pub(super) drawer: gtk4::Box,
    pub(super) settings_btn: Button,
    pub(super) settings_icon: kit::IconView,
}

#[allow(dead_code)]
pub(super) struct RecordingHandles {
    pub(super) tab_canvas: TabCanvas,
    pub(super) waveform: WaveformWidget,
}

#[allow(dead_code)]
pub(super) struct EditDrawerHandles {
    pub(super) set_bar: gtk4::Box,
    pub(super) reset_btn: Button,
    pub(super) promote_btn: Button,
    pub(super) err_lbl: Label,
    pub(super) rows_box: gtk4::Box,
    pub(super) sgs: (SizeGroup, SizeGroup, SizeGroup),
    pub(super) auto_btn: Button,
}

#[allow(dead_code)]
pub(super) struct TunerHandles {
    pub(super) canvas: DrawingArea,
    pub(super) ref_lbl: Label,
    pub(super) btn: Button,
    pub(super) icon: DrawingArea,
    pub(super) presets_tabs: kit::SegmentedGroup<InstrumentTab>,
    pub(super) presets_list: gtk4::Box,
    pub(super) detected_row: gtk4::Box,
    pub(super) detected_lbl: Label,
    pub(super) hdr_actions: gtk4::Box,
    pub(super) preset_name_lbl: Label,
    pub(super) preset_notes_lbl: Label,
    pub(super) apply_detected_btn: Button,
    pub(super) tuning_body: gtk4::Box,
}

#[allow(dead_code)]
pub(super) struct PracticeHandles {
    pub(super) rec_btn: Button,
    pub(super) btn: Button,
}

#[allow(dead_code)]
pub(super) struct SongsHandles {
    pub(super) sheet: kit::SheetFrame,
    pub(super) rows_box: gtk4::Box,
    pub(super) link_box: gtk4::Box,
    pub(super) add_lbl: Label,
    pub(super) add_btn: Button,
    pub(super) add_icon: kit::IconView,
    pub(super) drawer: gtk4::Box,
    pub(super) scroll: ScrolledWindow,
}

/// Immutable header handles needed by UI modules without borrowing `App`.
pub(super) struct HeaderShellRefs {
    pub(super) card_overlay: Overlay,
    pub(super) player_overlay: Overlay,
    pub(super) player_card: gtk4::Box,
    pub(super) sheet_host: kit::SheetHost,
    pub(super) songs_btn: Button,
    pub(super) app_settings_btn: Button,
    pub(super) app_settings_icon: DrawingArea,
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
    pub(super) icon: DrawingArea,
    pub(super) drawer: gtk4::Box,
    pub(super) mode_btns: BTreeMap<String, Button>,
    pub(super) mode_icons: BTreeMap<String, DrawingArea>,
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
    pub(super) icon: DrawingArea,
    pub(super) drawer: gtk4::Box,
    pub(super) power_btn: Button,
    pub(super) power_icon: DrawingArea,
    pub(super) win_btn: Button,
    pub(super) win_icon: DrawingArea,
    pub(super) preset_chip: Label,
    pub(super) preset_btn: Button,
    pub(super) presets_menu: gtk4::Box,
    pub(super) presets_scroll: ScrolledWindow,
    pub(super) route_status_lbl: Label,
    pub(super) fix_btn: Button,
    pub(super) sink_toggle_btn: Button,
    pub(super) sink_toggle_lbl: Label,
    pub(super) sinks_menu: gtk4::Box,
    pub(super) sinks_scroll: ScrolledWindow,
    pub(super) sinks_box: gtk4::Box,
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
    pub(super) play_btn: Button,
    pub(super) play_icon: DrawingArea,
    pub(super) timeline: DrawingArea,
    pub(super) tl_hover_lbl: Label,
    pub(super) time_cur: Label,
    pub(super) time_tot: Label,
    pub(super) count_in_lbl: Label,
    pub(super) scene_semaphore_box: gtk4::Box,
    pub(super) edit_btn: Button,
    pub(super) edit_icon: DrawingArea,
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
    pub(super) scroll: ScrolledWindow,
    pub(super) drawer: gtk4::Box,
    pub(super) loaded_box: gtk4::Box,
    pub(super) parts_menu: gtk4::Box,
    pub(super) parts_scroll: ScrolledWindow,
    pub(super) part_toggle_btn: Button,
    pub(super) settings_btn: Button,
    pub(super) settings_box: gtk4::Box,
}

pub(super) struct EditShellRefs {
    pub(super) drawer: gtk4::Box,
    pub(super) scroll: ScrolledWindow,
    pub(super) auto_btn: Button,
    pub(super) auto_icon: kit::IconView,
}

#[allow(dead_code)]
pub(super) struct ShellHandles {
    pub(super) header: HeaderHandles,
    pub(super) transport: TransportHandles,
    pub(super) tabs: TabsHandles,
    pub(super) recording: RecordingHandles,
    pub(super) edit: EditDrawerHandles,
    pub(super) tuner: TunerHandles,
    pub(super) practice: PracticeHandles,
    pub(super) songs: SongsHandles,
}

impl ShellHandles {
    pub(super) fn from_shell_views(v: &ShellViews) -> Self {
        Self {
            header: HeaderHandles {
                compact_mode: v.header.compact_mode,
                sheet_host: v.header.sheet_host.clone(),
                songs_btn: v.header.songs_btn.clone(),
                top_dock: v.header.top_dock.clone(),
                card_overlay: v.header.card_overlay.clone(),
            },
            transport: TransportHandles {
                tab_ctrl_sep: v.transport.tab_ctrl_sep.clone(),
                edit_btn: v.transport.edit_btn.clone(),
                edit_icon: v.transport.edit_icon.clone(),
                mix_btn: v.transport.mix.btn.clone(),
                mix_mode_btns: v.transport.mix.mode_btns.clone(),
                bias_presets_box: v.transport.bias.presets_box.clone(),
                transpose_entry: v.transport.sound.transpose_entry.clone(),
                scene_semaphore_box: v.transport.scene_semaphore_box.clone(),
                rec_btn: v.transport.rec_btn.clone(),
                timeline: v.transport.timeline.clone(),
            },
            tabs: TabsHandles {
                settings_box: v.tabs.settings_box.clone(),
                canvas: v.tabs.canvas.clone(),
                status_lbl: v.tabs.status_lbl.clone(),
                setup_box: v.tabs.setup_box.clone(),
                loaded_box: v.tabs.loaded_box.clone(),
                file_lbl: v.tabs.file_lbl.clone(),
                delete_btn: v.tabs.delete_btn.clone(),
                parts_section: v.tabs.parts_section.clone(),
                part_lbl: v.tabs.part_lbl.clone(),
                part_tuning_lbl: v.tabs.part_tuning_lbl.clone(),
                offset_entry: v.tabs.offset_entry.clone(),
                parts_list: v.tabs.parts_list.clone(),
                drawer: v.tabs.drawer.clone(),
                settings_btn: v.tabs.settings_btn.clone(),
                settings_icon: v.tabs.settings_icon.clone(),
            },
            recording: RecordingHandles {
                tab_canvas: v.recording.tab_canvas.clone(),
                waveform: v.recording.waveform.clone(),
            },
            edit: EditDrawerHandles {
                set_bar: v.drawers.edit.set_bar.clone(),
                reset_btn: v.drawers.edit.reset_btn.clone(),
                promote_btn: v.drawers.edit.promote_btn.clone(),
                err_lbl: v.drawers.edit.err_lbl.clone(),
                rows_box: v.drawers.edit.rows_box.clone(),
                sgs: v.drawers.edit.sgs.clone(),
                auto_btn: v.drawers.edit.auto_btn.clone(),
            },
            tuner: TunerHandles {
                canvas: v.drawers.tuner.canvas.clone(),
                ref_lbl: v.drawers.tuner.ref_lbl.clone(),
                btn: v.drawers.tuner.btn.clone(),
                icon: v.drawers.tuner.icon.clone(),
                presets_tabs: v.drawers.tuner.presets_tabs.clone(),
                presets_list: v.drawers.tuner.presets_list.clone(),
                detected_row: v.drawers.tuner.detected_row.clone(),
                detected_lbl: v.drawers.tuner.detected_lbl.clone(),
                hdr_actions: v.drawers.tuner.hdr_actions.clone(),
                preset_name_lbl: v.drawers.tuner.preset_name_lbl.clone(),
                preset_notes_lbl: v.drawers.tuner.preset_notes_lbl.clone(),
                apply_detected_btn: v.drawers.tuner.apply_detected_btn.clone(),
                tuning_body: v.drawers.tuner.tuning_body.clone(),
            },
            practice: PracticeHandles {
                rec_btn: v.drawers.practice.rec_btn.clone(),
                btn: v.drawers.practice.btn.clone(),
            },
            songs: SongsHandles {
                sheet: v.drawers.songs.sheet.clone(),
                rows_box: v.drawers.songs.rows_box.clone(),
                link_box: v.drawers.songs.link_box.clone(),
                add_lbl: v.drawers.songs.add_lbl.clone(),
                add_btn: v.drawers.songs.add_btn.clone(),
                add_icon: v.drawers.songs.add_icon.clone(),
                drawer: v.drawers.songs.drawer.clone(),
                scroll: v.drawers.songs.scroll.clone(),
            },
        }
    }
}

/// Mutable widget slots populated during `build_shell` and held on [`UiShell`]
/// completely outside `RefCell<App>`.
#[derive(Default)]
pub(super) struct ShellWidgets {
    pub(super) inst_detect: RefCell<super::instrument_detection::InstrumentDetectionWidgets>,
    pub(super) routines: RefCell<super::routines::RoutinesWidgets>,
    pub(super) licks: RefCell<super::licks::LickWidgets>,
    pub(super) recall: RefCell<super::recall::RecallWidgets>,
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
            player_overlay: views.header.player_overlay.clone(),
            player_card: views.header.player_card.clone(),
            sheet_host: views.header.sheet_host.clone(),
            songs_btn: views.header.songs_btn.clone(),
            app_settings_btn: views.header.app_settings_btn.clone(),
            app_settings_icon: views.header.app_settings_icon.clone(),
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
            play_btn: views.transport.play_btn.clone(),
            play_icon: views.transport.play_icon.clone(),
            timeline: views.transport.timeline.clone(),
            tl_hover_lbl: views.transport.tl_hover_lbl.clone(),
            time_cur: views.transport.time_cur.clone(),
            time_tot: views.transport.time_tot.clone(),
            count_in_lbl: views.transport.count_in_lbl.clone(),
            scene_semaphore_box: views.transport.scene_semaphore_box.clone(),
            edit_btn: views.transport.edit_btn.clone(),
            edit_icon: views.transport.edit_icon.clone(),
            loop_btn: views.transport.loop_btn.clone(),
            loop_icon: views.transport.loop_icon.clone(),
            rec_btn: views.transport.rec_btn.clone(),
            rec_icon: views.transport.rec_icon.clone(),
            mix: MixShellRefs {
                btn: views.transport.mix.btn.clone(),
                icon: views.transport.mix.icon.clone(),
                drawer: views.transport.mix.drawer.clone(),
                mode_btns: views.transport.mix.mode_btns.clone(),
                mode_icons: views.transport.mix.mode_icons.clone(),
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
                icon: views.transport.bias.icon.clone(),
                drawer: views.transport.bias.drawer.clone(),
                power_btn: views.transport.bias.power_btn.clone(),
                power_icon: views.transport.bias.power_icon.clone(),
                win_btn: views.transport.bias.win_btn.clone(),
                win_icon: views.transport.bias.win_icon.clone(),
                preset_chip: views.transport.bias.preset_chip.clone(),
                preset_btn: views.transport.bias.preset_btn.clone(),
                presets_menu: views.transport.bias.presets_menu.clone(),
                presets_scroll: views.transport.bias.presets_scroll.clone(),
                route_status_lbl: views.transport.bias.route_status_lbl.clone(),
                fix_btn: views.transport.bias.fix_btn.clone(),
                sink_toggle_btn: views.transport.bias.sink_toggle_btn.clone(),
                sink_toggle_lbl: views.transport.bias.sink_toggle_lbl.clone(),
                sinks_menu: views.transport.bias.sinks_menu.clone(),
                sinks_scroll: views.transport.bias.sinks_scroll.clone(),
                sinks_box: views.transport.bias.sinks_box.clone(),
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
            scroll: views.tabs.scroll.clone(),
            drawer: views.tabs.drawer.clone(),
            loaded_box: views.tabs.loaded_box.clone(),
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
            auto_btn: views.drawers.edit.auto_btn.clone(),
            auto_icon: views.drawers.edit.auto_icon.clone(),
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
    pub(super) views: ShellHandles,
    pub(super) theme_registry: kit::ThemeRegistry,
    pub(super) help_ctrl: kit::HelpController,
    pub(super) css_provider: Option<CssProvider>,
    pub(super) playlists_tab: RefCell<super::playlists_tab::PlaylistsTabWidgets>,
    pub(super) widgets: Rc<ShellWidgets>,
}

thread_local! {
    /// Expand-phase main-thread handle so Batch 2 `fn(a: &App)` entry points called by
    /// unmigrated Batch 1 files can read `&UiShell` without borrowing `App` or adding a
    /// field to `struct App` (which Batch 1's `recording.rs` test constructs literally).
    /// Contracted to direct `&UiShell` / `UiApp` parameters in #254.
    static CURRENT_UI_SHELL: RefCell<Option<Rc<UiShell>>> = const { RefCell::new(None) };
    static CURRENT_SHELL_WIDGETS: RefCell<Option<Rc<ShellWidgets>>> = const { RefCell::new(None) };
}

pub(super) fn begin_shell_widgets() -> Rc<ShellWidgets> {
    let w = Rc::new(ShellWidgets::default());
    CURRENT_SHELL_WIDGETS.with(|cell| {
        *cell.borrow_mut() = Some(w.clone());
    });
    w
}

pub(super) fn ui_widgets() -> Option<Rc<ShellWidgets>> {
    CURRENT_SHELL_WIDGETS.with(|cell| cell.borrow().clone())
}

pub(super) fn install_ui_shell(shell: Rc<UiShell>) {
    CURRENT_SHELL_WIDGETS.with(|cell| {
        *cell.borrow_mut() = Some(shell.widgets.clone());
    });
    CURRENT_UI_SHELL.with(|cell| {
        *cell.borrow_mut() = Some(shell);
    });
}

pub(super) fn try_ui_shell() -> Option<Rc<UiShell>> {
    CURRENT_UI_SHELL.with(|cell| cell.borrow().clone())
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
