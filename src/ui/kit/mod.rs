mod buttons;
mod classes;
mod switch;

#[allow(unused_imports)] // Re-exported kit API consumed by Ticket #151 and Phase 2 migrations.
pub use buttons::{
    CONFIRM_REVERT_MS, ConfirmButton, IconButton, PopoverFrame, SegmentedGroup, action_btn,
    confirm_btn, icon_btn, pill_label, popover_frame, section_header, segmented_group, toggle_btn,
};
#[allow(unused_imports)]
pub use classes::{
    ButtonVariant, Tone, UiClass, UiState, add_class, set_class, set_scene_class, set_state,
    set_tone,
};
#[allow(unused_imports)]
pub use switch::{SwitchRow, switch_row};

use crate::icons::{UiIcon, draw_ui_icon};
use crate::theme::ThemePalette;
use gtk4::glib::WeakRef;
use gtk4::prelude::*;
use gtk4::{DrawingArea, Widget};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Musician-facing help specification required on every icon-only button.
#[allow(dead_code)] // Full HelpController lands in Ticket #151.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HelpSpec {
    pub title: &'static str,
    pub shortcut: Option<&'static str>,
    pub body: Option<&'static str>,
}

/// Minimal registration hook so Ticket #151 can plug in `HelpController` without
/// changing `icon_btn` or other builder signatures.
pub type HelpRegisterFn = dyn Fn(&Widget, HelpSpec);

/// Shared context passed to typed UI kit builders.
#[derive(Clone)]
pub struct UiKitContext {
    pub registry: ThemeRegistry,
    help_hook: Rc<RefCell<Option<Rc<HelpRegisterFn>>>>,
}

#[allow(dead_code)] // Consumed by Ticket #151 and Phase 2 migrations.
impl UiKitContext {
    pub fn new(registry: ThemeRegistry) -> Self {
        Self {
            registry,
            help_hook: Rc::new(RefCell::new(None)),
        }
    }

    pub fn set_help_hook(&self, hook: Rc<HelpRegisterFn>) {
        *self.help_hook.borrow_mut() = Some(hook);
    }

    pub(super) fn register_help(&self, widget: &impl IsA<Widget>, spec: HelpSpec) {
        let w = widget.as_ref();
        w.update_property(&[gtk4::accessible::Property::Label(spec.title)]);
        if let Some(hook) = self.help_hook.borrow().clone() {
            hook(w, spec);
        }
    }
}

/// Tracks live theme-reactive Cairo widgets and active [`ThemePalette`].
#[derive(Clone)]
pub struct ThemeRegistry {
    palette: Rc<RefCell<ThemePalette>>,
    icon_views: Rc<RefCell<Vec<WeakRef<DrawingArea>>>>,
}

#[allow(dead_code)] // Consumed by Ticket #151 and Phase 2 migrations.
impl ThemeRegistry {
    pub fn new(initial: ThemePalette) -> Self {
        Self {
            palette: Rc::new(RefCell::new(initial)),
            icon_views: Rc::new(RefCell::new(Vec::new())),
        }
    }

    pub fn palette(&self) -> ThemePalette {
        self.palette.borrow().clone()
    }

    pub fn register_area(&self, area: &DrawingArea) {
        let weak = area.downgrade();
        self.icon_views.borrow_mut().push(weak);
    }

    pub fn set_palette(&self, next: ThemePalette) {
        *self.palette.borrow_mut() = next;
        self.notify_theme_changed();
    }

    pub fn notify_theme_changed(&self) {
        let mut views = self.icon_views.borrow_mut();
        views.retain(|w| {
            if let Some(area) = w.upgrade() {
                area.queue_draw();
                true
            } else {
                false
            }
        });
    }
}

/// Theme-reactive Cairo icon widget backed by a closed [`UiIcon`] value.
#[allow(dead_code)] // Consumed by Ticket #151 and Phase 2 migrations.
#[derive(Clone)]
pub struct IconView {
    pub area: DrawingArea,
    icon: Rc<Cell<UiIcon>>,
    active: Rc<Cell<bool>>,
}

#[allow(dead_code)]
impl IconView {
    pub fn new(icon: UiIcon, size_px: i32, registry: &ThemeRegistry) -> Self {
        let area = DrawingArea::new();
        area.set_content_width(size_px);
        area.set_content_height(size_px);
        area.set_can_target(false);
        let icon_cell = Rc::new(Cell::new(icon));
        let active_cell = Rc::new(Cell::new(false));
        let pal_rc = registry.palette.clone();
        let ic = icon_cell.clone();
        let ac = active_cell.clone();
        area.set_draw_func(move |_da, cr, w, h| {
            let pal = pal_rc.borrow();
            draw_ui_icon(cr, w as f64, h as f64, ic.get(), &pal, ac.get());
        });
        registry.register_area(&area);
        Self {
            area,
            icon: icon_cell,
            active: active_cell,
        }
    }

    pub fn set_icon(&self, icon: UiIcon) {
        if self.icon.get() != icon {
            self.icon.set(icon);
            self.area.queue_draw();
        }
    }

    pub fn set_active(&self, active: bool) {
        if self.active.get() != active {
            self.active.set(active);
            self.area.queue_draw();
        }
    }
}
