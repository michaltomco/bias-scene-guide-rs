use super::classes::{UiClass, UiState, add_class, set_state};
use super::{HelpSpec, UiKitContext};
use gtk4::gdk::Key;
use gtk4::prelude::*;
use gtk4::{
    AccessibleRole, Align, Box as GtkBox, EventControllerKey, GestureClick, Label, Orientation,
    PropagationPhase,
};
use std::cell::Cell;
use std::rc::Rc;

/// Custom Silent Studio Strip boolean toggle switch row (replaces GTK `CheckButton` / `Switch`).
#[allow(dead_code)] // Consumed by Phase 2 migrated settings & drawers.
#[derive(Clone)]
pub struct SwitchRow {
    pub row: GtkBox,
    label: Label,
    track: GtkBox,
    state: Rc<Cell<bool>>,
}

#[allow(dead_code)]
impl SwitchRow {
    pub fn is_active(&self) -> bool {
        self.state.get()
    }

    pub fn set_label(&self, text: &str) {
        self.label.set_text(text);
        self.row
            .update_property(&[gtk4::accessible::Property::Label(text)]);
    }

    pub fn set_active(&self, value: bool) {
        self.state.set(value);
        set_state(&self.track, UiState::Active, value);
        set_state(&self.row, UiState::Active, value);
        self.row
            .update_state(&[gtk4::accessible::State::Checked(if value {
                gtk4::AccessibleTristate::True
            } else {
                gtk4::AccessibleTristate::False
            })]);
    }
}

#[allow(dead_code)]
pub fn switch_row(
    label: &str,
    initial: bool,
    help: Option<HelpSpec>,
    ctx: &UiKitContext,
    on_toggle: impl Fn(bool) + 'static,
) -> SwitchRow {
    let row = GtkBox::new(Orientation::Horizontal, 10);
    row.set_focusable(true);
    row.set_accessible_role(AccessibleRole::Switch);
    row.update_property(&[gtk4::accessible::Property::Label(label)]);
    add_class(&row, UiClass::SwitchRow);

    let text = Label::new(Some(label));
    text.set_hexpand(true);
    text.set_xalign(0.0);
    add_class(&text, UiClass::TextBody);

    let track = GtkBox::new(Orientation::Horizontal, 0);
    track.set_valign(Align::Center);
    track.set_halign(Align::End);
    add_class(&track, UiClass::SwitchTrack);

    let knob = GtkBox::new(Orientation::Horizontal, 0);
    knob.set_valign(Align::Center);
    add_class(&knob, UiClass::SwitchKnob);
    track.append(&knob);

    row.append(&text);
    row.append(&track);

    let state = Rc::new(Cell::new(initial));
    let sr = SwitchRow {
        row: row.clone(),
        label: text,
        track: track.clone(),
        state: state.clone(),
    };
    sr.set_active(initial);

    let cb = Rc::new(on_toggle);
    let do_toggle = {
        let sr = sr.clone();
        let cb = cb.clone();
        move || {
            let next = !sr.is_active();
            sr.set_active(next);
            cb(next);
        }
    };

    let click = GestureClick::new();
    let toggle_click = do_toggle.clone();
    click.connect_released(move |g, _, _, _| {
        g.set_state(gtk4::EventSequenceState::Claimed);
        toggle_click();
    });
    row.add_controller(click);

    let key = EventControllerKey::new();
    key.set_propagation_phase(PropagationPhase::Capture);
    let toggle_key = do_toggle;
    key.connect_key_pressed(move |_, keyval, _, _| match keyval {
        Key::space | Key::Return | Key::KP_Enter => {
            toggle_key();
            gtk4::glib::Propagation::Stop
        }
        _ => gtk4::glib::Propagation::Proceed,
    });
    row.add_controller(key);

    if let Some(spec) = help {
        ctx.register_help(&row, spec);
    }

    sr
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab_view::tests::with_gtk_thread;
    use crate::theme::ThemePalette;
    use crate::ui::kit::ThemeRegistry;

    #[test]
    fn switch_row_set_label_updates_text_and_preserves_state() {
        with_gtk_thread(|| {
            let ctx = UiKitContext::new(ThemeRegistry::new(ThemePalette::dark()));
            let sw = switch_row("Count-In (4)", true, None, &ctx, |_| {});
            sw.set_label("Count-In (2)");
            assert_eq!(sw.label.text().as_str(), "Count-In (2)");
            assert!(sw.is_active());
        });
    }
}
