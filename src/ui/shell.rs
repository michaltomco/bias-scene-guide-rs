//! Expand-phase split handle pairing immutable [`UiShell`] (outside `RefCell`),
//! mutable GLib [`UiRuntime`], and headless [`crate::app_state::AppState`].
//!
//! Zero circular ownership: neither `UiShell`, `UiRuntime`, nor `AppState` holds
//! an `Rc<UiApp>`. Unmigrated UI modules continue using `App.shell: Option<ShellViews>`
//! until #252 and #253 migrate them onto `UiApp`.

use super::playback_adapters::MpvPlayerAdapter;
use super::{
    Button, CssProvider, DrawingArea, Entry, Label, Overlay, ScrolledWindow, ShellViews, SizeGroup,
    TabCanvas, WaveformWidget, Window, glib, kit,
};
use crate::app_state::AppState;
use crate::retune::InstrumentTab;
use std::cell::RefCell;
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
