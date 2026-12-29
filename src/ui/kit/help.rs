use super::HelpSpec;
use super::classes::{UiClass, UiState, add_class, set_state};
use crate::prefs::HoverHelpDelay;
use crate::toolbar_dropdowns::{DropdownAlign, compute_floating_dropdown_pos};
use gtk4::gdk::{Key, ModifierType};
use gtk4::glib::{self, SourceId};
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, EventControllerKey, EventControllerMotion, EventControllerScroll,
    EventControllerScrollFlags, GestureClick, Label, Orientation, Overlay, PropagationPhase,
    Widget,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

const HELP_CARD_WIDTH: i32 = 240;

type HelpModeCallback = Rc<dyn Fn(bool)>;

/// Unified delayed-help and `F1` / `Ctrl+?` Help Mode controller.
///
/// - Normal play: bottom Info Strip is hidden; steady dwell (`5000 ms` / `2000 ms` / `Off`)
///   reveals a reusable non-targeting (`can_target(false)`) `HelpCard` clamped via
///   [`compute_floating_dropdown_pos`]. Cancelled on exit, click, scroll, keypress, or
///   Tier 1 hover-popover open (`cancel_pending`).
/// - Help Mode (`F1` / `Ctrl+?`): sets `help_mode_active = true` (pausing Tier 1 hover-open),
///   shows the dismissible `Help · Esc` header pill and the `26px` bottom Info Strip updating
///   at `0 ms` on hover (zero floating Help Card). Clicking a control executes it and exits
///   Help Mode; `Esc` / `F1` exits without triggering.
#[allow(dead_code)] // Consumed by Phase 2 shell migration.
#[derive(Clone)]
pub struct HelpController {
    delay_ms: Rc<Cell<u32>>,
    help_mode_active: Rc<Cell<bool>>,
    pending_timer: Rc<RefCell<Option<SourceId>>>,
    overlay: Rc<RefCell<Option<Overlay>>>,
    card: GtkBox,
    card_title: Label,
    card_keycap: Label,
    card_body: Label,
    pub info_strip: GtkBox,
    strip_title: Label,
    strip_keycap: Label,
    strip_body: Label,
    pub help_pill: Button,
    on_mode_change: Rc<RefCell<Option<HelpModeCallback>>>,
}

#[allow(dead_code)]
impl HelpController {
    pub fn new(initial_delay: HoverHelpDelay) -> Self {
        let card = GtkBox::new(Orientation::Vertical, 3);
        add_class(&card, UiClass::HelpCard);
        card.set_can_target(false);
        card.set_focusable(false);
        card.set_halign(Align::Start);
        card.set_valign(Align::Start);
        card.set_size_request(HELP_CARD_WIDTH, -1);
        card.set_visible(false);

        let card_top = GtkBox::new(Orientation::Horizontal, 6);
        let card_title = Label::new(None);
        card_title.set_xalign(0.0);
        card_title.set_hexpand(true);
        add_class(&card_title, UiClass::TextTitle);
        let card_keycap = Label::new(None);
        add_class(&card_keycap, UiClass::Keycap);
        card_keycap.set_visible(false);
        card_top.append(&card_title);
        card_top.append(&card_keycap);

        let card_body = Label::new(None);
        card_body.set_xalign(0.0);
        card_body.set_wrap(true);
        card_body.set_max_width_chars(34);
        add_class(&card_body, UiClass::TextBody);
        card_body.set_visible(false);

        card.append(&card_top);
        card.append(&card_body);

        let info_strip = GtkBox::new(Orientation::Horizontal, 8);
        add_class(&info_strip, UiClass::InfoStrip);
        info_strip.set_visible(false);

        let strip_title = Label::new(None);
        strip_title.set_xalign(0.0);
        add_class(&strip_title, UiClass::TextBody);
        let strip_keycap = Label::new(None);
        add_class(&strip_keycap, UiClass::Keycap);
        strip_keycap.set_visible(false);
        let strip_body = Label::new(None);
        strip_body.set_xalign(0.0);
        strip_body.set_hexpand(true);
        add_class(&strip_body, UiClass::TextSecondary);
        strip_body.set_visible(false);
        info_strip.append(&strip_title);
        info_strip.append(&strip_keycap);
        info_strip.append(&strip_body);

        let help_pill = Button::new();
        let pill_lbl = Label::new(Some("Help · Esc"));
        help_pill.set_child(Some(&pill_lbl));
        add_class(&help_pill, UiClass::HelpPill);
        help_pill.set_visible(false);

        let ctrl = Self {
            delay_ms: Rc::new(Cell::new(initial_delay.as_ms())),
            help_mode_active: Rc::new(Cell::new(false)),
            pending_timer: Rc::new(RefCell::new(None)),
            overlay: Rc::new(RefCell::new(None)),
            card,
            card_title,
            card_keycap,
            card_body,
            info_strip,
            strip_title,
            strip_keycap,
            strip_body,
            help_pill: help_pill.clone(),
            on_mode_change: Rc::new(RefCell::new(None)),
        };

        let c_pill = ctrl.clone();
        help_pill.connect_clicked(move |_| {
            c_pill.set_help_mode(false);
        });

        ctrl
    }

    pub fn set_on_mode_change(&self, cb: impl Fn(bool) + 'static) {
        *self.on_mode_change.borrow_mut() = Some(Rc::new(cb));
    }

    pub fn set_delay(&self, delay: HoverHelpDelay) {
        self.delay_ms.set(delay.as_ms());
        if delay == HoverHelpDelay::Off {
            self.cancel_pending();
        }
    }

    pub fn delay_ms(&self) -> u32 {
        self.delay_ms.get()
    }

    pub fn is_help_mode(&self) -> bool {
        self.help_mode_active.get()
    }

    /// Toggles Help Mode on/off and updates pill + bottom Info Strip visibility.
    pub fn set_help_mode(&self, active: bool) {
        if self.help_mode_active.replace(active) == active {
            return;
        }
        self.cancel_pending();
        self.help_pill.set_visible(active);
        self.info_strip.set_visible(active);
        set_state(&self.info_strip, UiState::HelpMode, active);
        if active {
            self.strip_title.set_text("Help Mode");
            self.strip_keycap.set_visible(false);
            self.strip_body
                .set_text("Hover any control to inspect · Click to run · Esc to exit");
            self.strip_body.set_visible(true);
        }
        if let Some(cb) = self.on_mode_change.borrow().clone() {
            cb(active);
        }
    }

    pub fn toggle_help_mode(&self) {
        self.set_help_mode(!self.is_help_mode());
    }

    /// Cancels any pending passive dwell timer and hides the floating Help Card.
    pub fn cancel_pending(&self) {
        if let Some(id) = self.pending_timer.borrow_mut().take() {
            id.remove();
        }
        self.card.set_visible(false);
    }

    /// Mounts the reusable non-targeting `HelpCard` onto the window overlay and wires
    /// global `F1` / `Ctrl+?` / `Esc` key handling.
    pub fn attach_window(&self, win_overlay: &Overlay, root_widget: &impl IsA<Widget>) {
        if self.card.parent().is_none() {
            win_overlay.add_overlay(&self.card);
        }
        *self.overlay.borrow_mut() = Some(win_overlay.clone());

        let key = EventControllerKey::new();
        key.set_propagation_phase(PropagationPhase::Capture);
        let c_key = self.clone();
        key.connect_key_pressed(move |_, keyval, _, state| {
            let is_ctrl_question = state.contains(ModifierType::CONTROL_MASK)
                && matches!(keyval, Key::question | Key::slash);
            if keyval == Key::F1 || is_ctrl_question {
                c_key.toggle_help_mode();
                return glib::Propagation::Stop;
            }
            if keyval == Key::Escape && c_key.is_help_mode() {
                c_key.set_help_mode(false);
                return glib::Propagation::Stop;
            }
            c_key.cancel_pending();
            glib::Propagation::Proceed
        });
        root_widget.add_controller(key);
    }

    fn show_strip(&self, spec: HelpSpec) {
        self.strip_title.set_text(spec.title);
        if let Some(sc) = spec.shortcut {
            self.strip_keycap.set_text(sc);
            self.strip_keycap.set_visible(true);
        } else {
            self.strip_keycap.set_visible(false);
        }
        if let Some(body) = spec.body {
            self.strip_body.set_text(body);
            self.strip_body.set_visible(true);
        } else {
            self.strip_body.set_visible(false);
        }
        self.info_strip.set_visible(true);
    }

    fn show_card_for(&self, widget: &Widget, spec: HelpSpec) {
        let Some(overlay) = self.overlay.borrow().clone() else {
            return;
        };
        let ow = overlay.width();
        let oh = overlay.height();
        if ow <= 0 || oh <= 0 {
            return;
        }
        let Some(bounds) = widget.compute_bounds(&overlay) else {
            return;
        };
        let ax = bounds.x() as f64;
        let ay = bounds.y() as f64;
        let aw = bounds.width() as f64;
        let ah = bounds.height() as f64;
        let align = if ax + HELP_CARD_WIDTH as f64 > ow as f64 {
            DropdownAlign::End
        } else {
            DropdownAlign::Start
        };
        let pos = compute_floating_dropdown_pos(
            ax,
            ay,
            aw,
            ah,
            HELP_CARD_WIDTH,
            ow,
            oh,
            0,
            40,
            200,
            align,
        );
        self.card.set_halign(match align {
            DropdownAlign::Start => Align::Start,
            DropdownAlign::End => Align::End,
        });
        self.card.set_margin_start(pos.margin_start);
        self.card.set_margin_end(pos.margin_end);
        self.card.set_margin_top(pos.margin_top);
        self.card_title.set_text(spec.title);
        if let Some(sc) = spec.shortcut {
            self.card_keycap.set_text(sc);
            self.card_keycap.set_visible(true);
        } else {
            self.card_keycap.set_visible(false);
        }
        if let Some(body) = spec.body {
            self.card_body.set_text(body);
            self.card_body.set_visible(true);
        } else {
            self.card_body.set_visible(false);
        }
        self.card.set_visible(true);
    }

    /// Registers a widget with [`HelpSpec`] (accessibility label + motion/click/scroll hooks;
    /// zero native `GtkTooltip`).
    pub fn register(&self, widget: &Widget, spec: HelpSpec) {
        widget.update_property(&[gtk4::accessible::Property::Label(spec.title)]);

        let motion = EventControllerMotion::new();
        let c_enter = self.clone();
        let w_enter = widget.clone();
        motion.connect_enter(move |_, _, _| {
            if c_enter.is_help_mode() {
                c_enter.show_strip(spec);
                return;
            }
            c_enter.cancel_pending();
            let ms = c_enter.delay_ms.get();
            if ms == 0 {
                return;
            }
            let c_t = c_enter.clone();
            let w_t = w_enter.clone();
            let id = glib::timeout_add_local_once(Duration::from_millis(ms as u64), move || {
                c_t.pending_timer.borrow_mut().take();
                if !c_t.is_help_mode() {
                    c_t.show_card_for(&w_t, spec);
                }
            });
            *c_enter.pending_timer.borrow_mut() = Some(id);
        });
        let c_leave = self.clone();
        motion.connect_leave(move |_| {
            c_leave.cancel_pending();
        });
        widget.add_controller(motion);

        let click = GestureClick::new();
        click.set_propagation_phase(PropagationPhase::Capture);
        let c_click = self.clone();
        click.connect_pressed(move |_, _, _, _| {
            c_click.cancel_pending();
        });
        let c_rel = self.clone();
        click.connect_released(move |_, _, _, _| {
            if c_rel.is_help_mode() {
                c_rel.set_help_mode(false);
            }
        });
        widget.add_controller(click);

        let scroll = EventControllerScroll::new(EventControllerScrollFlags::BOTH_AXES);
        let c_scroll = self.clone();
        scroll.connect_scroll(move |_, _, _| {
            c_scroll.cancel_pending();
            glib::Propagation::Proceed
        });
        widget.add_controller(scroll);
    }

    /// Returns a registration hook closure suitable for [`crate::ui::kit::UiKitContext::set_help_hook`].
    pub fn as_hook(&self) -> Rc<super::HelpRegisterFn> {
        let ctrl = self.clone();
        Rc::new(move |w, spec| ctrl.register(w, spec))
    }
}
