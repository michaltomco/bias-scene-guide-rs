//! Unified shell handle pairing immutable [`UiShell`] (outside `RefCell`) and
//! mutable GLib/GIO [`UiRuntime`] (outside `RefCell<App>`).
//!
//! Zero circular ownership: neither `UiShell` nor `UiRuntime` holds an
//! `Rc<RefCell<App>>`.

use super::{
    Button, CssProvider, DrawingArea, Entry, Label, MainThreadDrain, Overlay, OverlayId, Scale,
    ScrolledWindow, ShellViews, SizeGroup, SourceId, TabCanvas, Window, click_audio, glib, kit,
    looper, practice_rec, recording,
};
use crate::retune::InstrumentTab;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Immutable header handles needed by UI modules without borrowing `App`.
pub(super) struct HeaderShellRefs {
    pub(super) card_overlay: Overlay,
    pub(super) player_overlay: Overlay,
    pub(super) player_card: gtk4::Box,
    pub(super) sheet_host: kit::SheetHost,
    pub(super) top_dock: gtk4::Box,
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
    pub(super) presets_box: gtk4::Box,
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
    pub(super) tab_ctrl_sep: gtk4::Separator,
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
    pub(super) canvas: TabCanvas,
    pub(super) scroll: ScrolledWindow,
    pub(super) drawer: gtk4::Box,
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
    pub(super) parts_menu: gtk4::Box,
    pub(super) parts_scroll: ScrolledWindow,
    pub(super) part_toggle_btn: Button,
    pub(super) settings_btn: Button,
    pub(super) settings_icon: kit::IconView,
    pub(super) settings_box: gtk4::Box,
}

pub(super) struct EditShellRefs {
    pub(super) drawer: gtk4::Box,
    pub(super) scroll: ScrolledWindow,
    pub(super) set_bar: gtk4::Box,
    pub(super) reset_btn: Button,
    pub(super) promote_btn: Button,
    pub(super) err_lbl: Label,
    pub(super) rows_box: gtk4::Box,
    pub(super) sgs: (SizeGroup, SizeGroup, SizeGroup),
    pub(super) auto_btn: Button,
    pub(super) auto_icon: kit::IconView,
}

pub(super) struct TunerShellRefs {
    pub(super) btn: Button,
    pub(super) icon: DrawingArea,
    pub(super) drawer: gtk4::Box,
    pub(super) canvas: DrawingArea,
    pub(super) ref_lbl: Label,
    pub(super) preset_btn: Button,
    pub(super) presets_menu: gtk4::Box,
    pub(super) presets_scroll: ScrolledWindow,
    pub(super) presets_tabs: kit::SegmentedGroup<InstrumentTab>,
    pub(super) presets_list: gtk4::Box,
    pub(super) detected_row: gtk4::Box,
    pub(super) detected_lbl: Label,
    pub(super) hdr_actions: gtk4::Box,
    pub(super) preset_name_lbl: Label,
    pub(super) preset_notes_lbl: Label,
    pub(super) apply_detected_btn: Button,
    pub(super) tuning_body: gtk4::Box,
    pub(super) tuning_scroll: ScrolledWindow,
}

pub(super) struct SongsShellRefs {
    pub(super) sheet: kit::SheetFrame,
    pub(super) rows_box: gtk4::Box,
    pub(super) link_box: gtk4::Box,
    pub(super) add_lbl: Label,
    pub(super) add_btn: Button,
    pub(super) add_icon: kit::IconView,
    pub(super) drawer: gtk4::Box,
    pub(super) scroll: ScrolledWindow,
}

/// Mutable widget slots populated during `build_shell` and held on [`UiShell`]
/// completely outside `RefCell<App>`.
#[derive(Default)]
pub(super) struct ShellWidgets {
    pub(super) inst_detect: RefCell<super::instrument_detection::InstrumentDetectionWidgets>,
    pub(super) routines: RefCell<super::routines::RoutinesWidgets>,
    pub(super) licks: RefCell<super::licks::LickWidgets>,
    pub(super) recall: RefCell<super::recall::RecallWidgets>,
    pub(super) repertoire_ui: RefCell<super::RepertoireUiWidgets>,
    pub(super) tab_sourcing_ui: RefCell<super::TabSourcingWidgets>,
    pub(super) stem_dialog: RefCell<Option<super::StemDialogWidgets>>,
    pub(super) scene_btns: RefCell<Vec<(i32, Button, DrawingArea)>>,
    pub(super) editing_loop_entry: RefCell<Option<Entry>>,
}

/// Canonical immutable GTK shell handles built once at startup and shared via
/// `Rc<UiShell>` outside `RefCell<App>`.
pub(super) struct UiShell {
    pub(super) win: Window,
    pub(super) theme_registry: kit::ThemeRegistry,
    pub(super) help_ctrl: kit::HelpController,
    pub(super) css_provider: RefCell<Option<CssProvider>>,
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
    pub(super) playlists_tab: RefCell<super::playlists_tab::PlaylistsTabWidgets>,
    pub(super) widgets: Rc<ShellWidgets>,
}

impl UiShell {
    pub(super) fn from_parts(
        win: Window,
        theme_registry: kit::ThemeRegistry,
        help_ctrl: kit::HelpController,
        css_provider: Option<CssProvider>,
        views: &ShellViews,
        playlists_tab: super::playlists_tab::PlaylistsTabWidgets,
        widgets: Rc<ShellWidgets>,
    ) -> Self {
        Self {
            win,
            theme_registry,
            help_ctrl,
            css_provider: RefCell::new(css_provider),
            header: HeaderShellRefs {
                card_overlay: views.header.card_overlay.clone(),
                player_overlay: views.header.player_overlay.clone(),
                player_card: views.header.player_card.clone(),
                sheet_host: views.header.sheet_host.clone(),
                top_dock: views.header.top_dock.clone(),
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
                tab_ctrl_sep: views.transport.tab_ctrl_sep.clone(),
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
                    presets_box: views.transport.bias.presets_box.clone(),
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
                status_lbl: views.tabs.status_lbl.clone(),
                setup_box: views.tabs.setup_box.clone(),
                loaded_box: views.tabs.loaded_box.clone(),
                file_lbl: views.tabs.file_lbl.clone(),
                delete_btn: views.tabs.delete_btn.clone(),
                parts_section: views.tabs.parts_section.clone(),
                part_lbl: views.tabs.part_lbl.clone(),
                part_tuning_lbl: views.tabs.part_tuning_lbl.clone(),
                offset_entry: views.tabs.offset_entry.clone(),
                parts_list: views.tabs.parts_list.clone(),
                parts_menu: views.tabs.parts_menu.clone(),
                parts_scroll: views.tabs.parts_scroll.clone(),
                part_toggle_btn: views.tabs.part_toggle_btn.clone(),
                settings_btn: views.tabs.settings_btn.clone(),
                settings_icon: views.tabs.settings_icon.clone(),
                settings_box: views.tabs.settings_box.clone(),
            },
            recording: views.recording.clone(),
            recording_compact_applied: Cell::new(views.recording.compact_applied),
            looper: views.drawers.looper.clone(),
            practice: views.drawers.practice.clone(),
            edit: EditShellRefs {
                drawer: views.drawers.edit.drawer.clone(),
                scroll: views.drawers.edit.scroll.clone(),
                set_bar: views.drawers.edit.set_bar.clone(),
                reset_btn: views.drawers.edit.reset_btn.clone(),
                promote_btn: views.drawers.edit.promote_btn.clone(),
                err_lbl: views.drawers.edit.err_lbl.clone(),
                rows_box: views.drawers.edit.rows_box.clone(),
                sgs: views.drawers.edit.sgs.clone(),
                auto_btn: views.drawers.edit.auto_btn.clone(),
                auto_icon: views.drawers.edit.auto_icon.clone(),
            },
            tuner: TunerShellRefs {
                btn: views.drawers.tuner.btn.clone(),
                icon: views.drawers.tuner.icon.clone(),
                drawer: views.drawers.tuner.drawer.clone(),
                canvas: views.drawers.tuner.canvas.clone(),
                ref_lbl: views.drawers.tuner.ref_lbl.clone(),
                preset_btn: views.drawers.tuner.preset_btn.clone(),
                presets_menu: views.drawers.tuner.presets_menu.clone(),
                presets_scroll: views.drawers.tuner.presets_scroll.clone(),
                presets_tabs: views.drawers.tuner.presets_tabs.clone(),
                presets_list: views.drawers.tuner.presets_list.clone(),
                detected_row: views.drawers.tuner.detected_row.clone(),
                detected_lbl: views.drawers.tuner.detected_lbl.clone(),
                hdr_actions: views.drawers.tuner.hdr_actions.clone(),
                preset_name_lbl: views.drawers.tuner.preset_name_lbl.clone(),
                preset_notes_lbl: views.drawers.tuner.preset_notes_lbl.clone(),
                apply_detected_btn: views.drawers.tuner.apply_detected_btn.clone(),
                tuning_body: views.drawers.tuner.tuning_body.clone(),
                tuning_scroll: views.drawers.tuner.tuning_scroll.clone(),
            },
            songs: SongsShellRefs {
                sheet: views.drawers.songs.sheet.clone(),
                rows_box: views.drawers.songs.rows_box.clone(),
                link_box: views.drawers.songs.link_box.clone(),
                add_lbl: views.drawers.songs.add_lbl.clone(),
                add_btn: views.drawers.songs.add_btn.clone(),
                add_icon: views.drawers.songs.add_icon.clone(),
                drawer: views.drawers.songs.drawer.clone(),
                scroll: views.drawers.songs.scroll.clone(),
            },
            playlists_tab: RefCell::new(playlists_tab),
            widgets,
        }
    }

    pub(super) fn kit_ctx(&self) -> kit::UiKitContext {
        let ctx = kit::UiKitContext::new(self.theme_registry.clone());
        ctx.set_help_hook(self.help_ctrl.as_hook());
        ctx
    }
}

/// Canonical mutable GLib/GIO runtime handles kept completely outside `RefCell<App>`.
pub(super) struct UiRuntime {
    pub(super) main_loop: glib::MainLoop,
    pub(super) channel_drains: Vec<MainThreadDrain>,
    pub(super) nudge_timer: Option<SourceId>,
    pub(super) width_save_timer: Option<SourceId>,
    #[cfg(not(windows))]
    pub(super) omarchy_monitor: Option<gtk4::gio::FileMonitor>,
    #[cfg(not(windows))]
    pub(super) omarchy_debounce: Option<SourceId>,
    pub(super) dropdown_hover_timers: [Option<SourceId>; OverlayId::COUNT],
    pub(super) count_in_timer: Option<SourceId>,
    pub(super) playback: super::PlaybackQueue,
    pub(super) tick_id: Option<SourceId>,
    pub(super) recall_toast_timer: Option<SourceId>,
    /// Shared widget slots initialized before `build_shell` finishes and moved onto `UiShell`.
    pub(super) widgets: Rc<ShellWidgets>,
    /// Temporary `UiKitContext` available during `build_shell` before `UiShell` is installed.
    pub(super) init_ctx: Option<kit::UiKitContext>,
}

impl UiRuntime {
    pub(super) fn new(main_loop: glib::MainLoop) -> Self {
        Self {
            main_loop,
            channel_drains: Vec::new(),
            nudge_timer: None,
            width_save_timer: None,
            #[cfg(not(windows))]
            omarchy_monitor: None,
            #[cfg(not(windows))]
            omarchy_debounce: None,
            dropdown_hover_timers: std::array::from_fn(|_| None),
            count_in_timer: None,
            playback: super::PlaybackQueue::default(),
            tick_id: None,
            recall_toast_timer: None,
            widgets: Rc::new(ShellWidgets::default()),
            init_ctx: None,
        }
    }
}

thread_local! {
    static CURRENT_UI_SHELL: RefCell<Option<Rc<UiShell>>> = const { RefCell::new(None) };
    static CURRENT_UI_RUNTIME: RefCell<Option<Rc<RefCell<UiRuntime>>>> = const { RefCell::new(None) };
}

pub(super) fn install_ui_shell(shell: Rc<UiShell>) {
    CURRENT_UI_SHELL.with(|cell| {
        *cell.borrow_mut() = Some(shell);
    });
}

pub(super) fn try_ui_shell() -> Option<Rc<UiShell>> {
    CURRENT_UI_SHELL.with(|cell| cell.borrow().clone())
}

pub(super) fn with_ui_shell<R>(f: impl FnOnce(&UiShell) -> R) -> Option<R> {
    let shell = try_ui_shell()?;
    Some(f(&shell))
}

pub(super) fn set_compact_mode(is_compact: bool) {
    if let Some(shell) = try_ui_shell() {
        shell.header.compact_mode.set(is_compact);
    }
}

pub(super) fn ui_widgets() -> Option<Rc<ShellWidgets>> {
    try_ui_shell()
        .map(|s| s.widgets.clone())
        .or_else(|| try_ui_runtime().map(|r| r.borrow().widgets.clone()))
}

pub(super) fn install_ui_runtime(runtime: Rc<RefCell<UiRuntime>>) {
    CURRENT_UI_RUNTIME.with(|cell| {
        *cell.borrow_mut() = Some(runtime);
    });
}

pub(super) fn try_ui_runtime() -> Option<Rc<RefCell<UiRuntime>>> {
    CURRENT_UI_RUNTIME.with(|cell| cell.borrow().clone())
}

// GTK tests share a thread, even after an assertion unwinds.
#[cfg(test)]
pub(super) struct TestUiReset;

#[cfg(test)]
impl Drop for TestUiReset {
    fn drop(&mut self) {
        if let Some(runtime) = CURRENT_UI_RUNTIME.take() {
            let mut runtime = runtime.borrow_mut();
            // An old transport tick would flush the next test's queue against its own App.
            for timer in [runtime.tick_id.take(), runtime.count_in_timer.take()]
                .into_iter()
                .flatten()
            {
                timer.remove();
            }
        }
        CURRENT_UI_SHELL.take();
    }
}
