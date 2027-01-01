//! Expand-phase split handle pairing immutable [`UiShell`] (outside `RefCell`),
//! mutable GLib [`UiRuntime`], and headless [`crate::app_state::AppState`].
//!
//! Zero circular ownership: neither `UiShell`, `UiRuntime`, nor `AppState` holds
//! an `Rc<UiApp>`. Unmigrated UI modules continue using `App.shell: Option<ShellViews>`
//! until #252 and #253 migrate them onto `UiApp`.

use super::playback_adapters::MpvPlayerAdapter;
use super::{CssProvider, Window, glib, kit};
use crate::app_state::AppState;
use std::cell::RefCell;
use std::rc::Rc;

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
