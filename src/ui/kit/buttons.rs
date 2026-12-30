use super::classes::{ButtonVariant, Tone, UiClass, UiState, add_class, set_state, set_tone};
use super::{HelpSpec, IconView, UiKitContext};
use crate::icons::UiIcon;
use crate::toolbar_dropdowns::DropdownAlign;
use gtk4::glib::{self, SourceId};
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Button, Label, Orientation, ToggleButton};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// Auto-revert window for two-step inline confirmation buttons (`4000 ms`).
pub const CONFIRM_REVERT_MS: u64 = 4000;

/// Icon-only button with a theme-reactive Cairo [`IconView`].
#[allow(dead_code)] // Consumed by Ticket #151 and Phase 2 migrations.
#[derive(Clone)]
pub struct IconButton {
    pub button: Button,
    pub icon: IconView,
}

#[allow(dead_code)]
impl IconButton {
    pub fn set_icon(&self, icon: UiIcon) {
        self.icon.set_icon(icon);
    }

    pub fn set_active(&self, active: bool) {
        self.icon.set_active(active);
        set_state(&self.button, UiState::Active, active);
    }
}

/// Builds an icon-only button requiring a [`HelpSpec`].
#[allow(dead_code)]
pub fn icon_btn(
    icon: UiIcon,
    variant: ButtonVariant,
    help: HelpSpec,
    ctx: &UiKitContext,
) -> IconButton {
    let button = Button::new();
    button.set_can_focus(true);
    button.set_halign(Align::Center);
    button.set_valign(Align::Center);
    add_class(&button, variant.ui_class());
    let is_compact_stepper =
        variant == ButtonVariant::FlatIcon && matches!(icon, UiIcon::Plus | UiIcon::Minus);
    if is_compact_stepper {
        set_state(&button, UiState::Compact, true);
    }
    let size = if variant == ButtonVariant::TransportPlay {
        22
    } else if is_compact_stepper {
        14
    } else {
        18
    };
    let icon_view = IconView::new(icon, size, &ctx.registry);
    if variant == ButtonVariant::Primary {
        icon_view.set_active(true);
    }
    button.set_child(Some(&icon_view.area));
    ctx.register_help(&button, help);
    IconButton {
        button,
        icon: icon_view,
    }
}

fn button_content(
    label: Option<&str>,
    icon: Option<UiIcon>,
    active_icon: bool,
    ctx: &UiKitContext,
) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 6);
    row.set_halign(Align::Center);
    row.set_valign(Align::Center);
    if let Some(ic) = icon {
        let iv = IconView::new(ic, 16, &ctx.registry);
        if active_icon {
            iv.set_active(true);
        }
        row.append(&iv.area);
    }
    if let Some(text) = label {
        let lbl = Label::new(Some(text));
        row.append(&lbl);
    }
    row
}

/// Updates the visible text label of a kit button (handling both direct [`Label`] children
/// and icon-plus-label [`GtkBox`] containers). Returns `true` if a label child was found.
pub fn set_button_label(button: &impl IsA<Button>, text: &str) -> bool {
    let Some(child) = button.child() else {
        return false;
    };
    if let Ok(lbl) = child.clone().downcast::<Label>() {
        lbl.set_text(text);
        return true;
    }
    if let Ok(bx) = child.downcast::<GtkBox>() {
        let mut cur = bx.first_child();
        while let Some(w) = cur {
            if let Ok(lbl) = w.clone().downcast::<Label>() {
                lbl.set_text(text);
                return true;
            }
            cur = w.next_sibling();
        }
    }
    false
}

/// Builds a labeled action button (optionally with a leading [`UiIcon`]).
#[allow(dead_code)]
pub fn action_btn(
    label: &str,
    icon: Option<UiIcon>,
    variant: ButtonVariant,
    help: Option<HelpSpec>,
    ctx: &UiKitContext,
) -> Button {
    let button = Button::new();
    add_class(&button, variant.ui_class());
    let active_icon = variant == ButtonVariant::Primary;
    if let Some(ic) = icon {
        button.set_child(Some(&button_content(
            Some(label),
            Some(ic),
            active_icon,
            ctx,
        )));
    } else {
        let lbl = Label::new(Some(label));
        button.set_child(Some(&lbl));
    }
    if let Some(spec) = help {
        ctx.register_help(&button, spec);
    }
    button
}

/// Builds a toggle button with optional label and/or [`UiIcon`].
#[allow(dead_code)]
pub fn toggle_btn(
    label: Option<&str>,
    icon: Option<UiIcon>,
    variant: ButtonVariant,
    help: Option<HelpSpec>,
    ctx: &UiKitContext,
) -> ToggleButton {
    let button = ToggleButton::new();
    add_class(&button, variant.ui_class());
    let active_icon = variant == ButtonVariant::Primary;
    if let Some(ic) = icon {
        button.set_child(Some(&button_content(label, Some(ic), active_icon, ctx)));
    } else if let Some(text) = label {
        let lbl = Label::new(Some(text));
        button.set_child(Some(&lbl));
    }
    if let Some(spec) = help {
        ctx.register_help(&button, spec);
    }
    button
}

fn reset_confirm_ui(
    button: &Button,
    label: &Label,
    icon: Option<&IconView>,
    confirming: &Cell<bool>,
    idle_label: &str,
) -> bool {
    let was_confirming = confirming.replace(false);
    label.set_text(idle_label);
    if let Some(iv) = icon {
        iv.set_active(false);
    }
    set_state(button, UiState::Confirming, false);
    set_state(button, UiState::Danger, false);
    was_confirming
}

/// Two-step inline confirmation button (`Delete` -> `Confirm?`, auto-reverts after `4000 ms`).
#[allow(dead_code)]
#[derive(Clone)]
pub struct ConfirmButton {
    pub button: Button,
    confirming: Rc<Cell<bool>>,
    timer: Rc<RefCell<Option<SourceId>>>,
    label: Label,
    icon: Option<IconView>,
    idle_label: Rc<str>,
}

#[allow(dead_code)]
impl ConfirmButton {
    pub fn cancel(&self) {
        if let Some(id) = self.timer.borrow_mut().take() {
            id.remove();
        }
        if self.confirming.get() {
            reset_confirm_ui(
                &self.button,
                &self.label,
                self.icon.as_ref(),
                &self.confirming,
                &self.idle_label,
            );
        }
    }
}

#[allow(dead_code)] // Kit API consumed by Phase 3 surface migrations.
pub fn confirm_btn(
    idle_label: &str,
    confirm_label: &str,
    icon: Option<UiIcon>,
    help: Option<HelpSpec>,
    ctx: &UiKitContext,
    on_confirm: impl Fn() + 'static,
) -> ConfirmButton {
    let button = Button::new();
    add_class(&button, UiClass::BtnDanger);
    let label = Label::new(Some(idle_label));
    let row = GtkBox::new(Orientation::Horizontal, 6);
    row.set_halign(Align::Center);
    row.set_valign(Align::Center);
    let icon_view = icon.map(|ic| {
        let iv = IconView::new(ic, 16, &ctx.registry);
        row.append(&iv.area);
        iv
    });
    row.append(&label);
    button.set_child(Some(&row));

    if let Some(spec) = help {
        ctx.register_help(&button, spec);
    }

    let confirming = Rc::new(Cell::new(false));
    let timer: Rc<RefCell<Option<SourceId>>> = Rc::new(RefCell::new(None));
    let idle: Rc<str> = Rc::from(idle_label);
    let confirm: Rc<str> = Rc::from(confirm_label);
    let on_confirm = Rc::new(on_confirm);

    let c_btn = button.clone();
    let c_lbl = label.clone();
    let c_icon = icon_view.clone();
    let c_state = confirming.clone();
    let c_timer = timer.clone();
    let c_idle = idle.clone();
    let c_confirm = confirm.clone();
    let c_cb = on_confirm.clone();

    button.connect_clicked(move |_| {
        if c_state.get() {
            if let Some(id) = c_timer.borrow_mut().take() {
                id.remove();
            }
            reset_confirm_ui(&c_btn, &c_lbl, c_icon.as_ref(), &c_state, &c_idle);
            c_cb();
        } else {
            c_state.set(true);
            c_lbl.set_text(&c_confirm);
            if let Some(ref iv) = c_icon {
                iv.set_active(true);
            }
            set_state(&c_btn, UiState::Confirming, true);
            set_state(&c_btn, UiState::Danger, true);
            let t_btn = c_btn.clone();
            let t_lbl = c_lbl.clone();
            let t_icon = c_icon.clone();
            let t_state = c_state.clone();
            let t_slot = c_timer.clone();
            let t_idle = c_idle.clone();
            let id =
                glib::timeout_add_local_once(Duration::from_millis(CONFIRM_REVERT_MS), move || {
                    t_slot.borrow_mut().take();
                    reset_confirm_ui(&t_btn, &t_lbl, t_icon.as_ref(), &t_state, &t_idle);
                });
            if let Some(prev) = c_timer.borrow_mut().replace(id) {
                prev.remove();
            }
        }
    });

    ConfirmButton {
        button,
        confirming,
        timer,
        label,
        icon: icon_view,
        idle_label: idle,
    }
}

/// Exclusive segmented control group inside a recessed well.
#[allow(dead_code)]
#[derive(Clone)]
pub struct SegmentedGroup<T: Copy + Eq + 'static> {
    pub widget: GtkBox,
    buttons: Rc<Vec<(T, ToggleButton)>>,
    active: Rc<Cell<T>>,
    suppress: Rc<Cell<bool>>,
}

#[allow(dead_code)]
impl<T: Copy + Eq + 'static> SegmentedGroup<T> {
    pub fn set_active(&self, value: T) {
        self.active.set(value);
        self.suppress.set(true);
        for &(item, ref btn) in self.buttons.iter() {
            let on = item == value;
            btn.set_active(on);
            set_state(btn, UiState::Active, on);
        }
        self.suppress.set(false);
    }

    pub fn active(&self) -> T {
        self.active.get()
    }
}

#[allow(dead_code)]
pub fn segmented_group<T: Copy + Eq + 'static>(
    items: &[(T, &str, Option<HelpSpec>)],
    initial: T,
    ctx: &UiKitContext,
    on_change: impl Fn(T) + 'static,
) -> SegmentedGroup<T> {
    let widget = GtkBox::new(Orientation::Horizontal, 2);
    widget.set_halign(Align::Start);
    add_class(&widget, UiClass::SegmentedWell);
    let active = Rc::new(Cell::new(initial));
    let suppress = Rc::new(Cell::new(false));
    let on_change = Rc::new(on_change);
    let mut buttons_vec = Vec::with_capacity(items.len());
    let mut first_btn: Option<ToggleButton> = None;

    for &(val, text, help) in items {
        let btn = toggle_btn(Some(text), None, ButtonVariant::Segmented, help, ctx);
        if let Some(ref group_head) = first_btn {
            btn.set_group(Some(group_head));
        } else {
            first_btn = Some(btn.clone());
        }
        let is_on = val == initial;
        btn.set_active(is_on);
        set_state(&btn, UiState::Active, is_on);
        widget.append(&btn);
        buttons_vec.push((val, btn));
    }

    let buttons = Rc::new(buttons_vec);
    for &(val, ref btn) in buttons.iter() {
        let b_all = buttons.clone();
        let b_active = active.clone();
        let b_sup = suppress.clone();
        let b_cb = on_change.clone();
        btn.connect_toggled(move |t| {
            if b_sup.get() || !t.is_active() {
                return;
            }
            b_active.set(val);
            for &(other_val, ref other_btn) in b_all.iter() {
                set_state(other_btn, UiState::Active, other_val == val);
            }
            b_cb(val);
        });
    }

    SegmentedGroup {
        widget,
        buttons,
        active,
        suppress,
    }
}

/// Compact semantic pill label.
#[allow(dead_code)]
pub fn pill_label(text: &str, tone: Tone, help: Option<HelpSpec>, ctx: &UiKitContext) -> Label {
    let lbl = Label::new(Some(text));
    add_class(&lbl, UiClass::Chip);
    set_tone(&lbl, tone);
    if let Some(spec) = help {
        ctx.register_help(&lbl, spec);
    }
    lbl
}

/// Micro overline section header (`9px` bold monospace).
#[allow(dead_code)]
pub fn section_header(title: &str) -> Label {
    let lbl = Label::new(Some(title));
    lbl.set_xalign(0.0);
    add_class(&lbl, UiClass::TextMicro);
    lbl
}

/// Tier 1 floating popover container enforcing 3-zone proximity layout.
#[allow(dead_code)]
#[derive(Clone)]
pub struct PopoverFrame {
    pub root: GtkBox,
    pub zone_1: GtkBox,
    pub zone_2: GtkBox,
    pub zone_3: GtkBox,
    zone_3_divider: gtk4::Separator,
    pub align: DropdownAlign,
}

#[allow(dead_code)]
impl PopoverFrame {
    /// Reveals zone 3 behind a hairline divider when secondary/destructive actions are present.
    pub fn show_zone_3(&self, visible: bool) {
        self.zone_3_divider.set_visible(visible);
        self.zone_3.set_visible(visible);
    }
}

#[allow(dead_code)]
pub fn popover_frame(align: DropdownAlign, width: i32) -> PopoverFrame {
    let root = GtkBox::new(Orientation::Vertical, 6);
    root.set_size_request(width, -1);
    root.set_halign(match align {
        DropdownAlign::Start => Align::Start,
        DropdownAlign::End => Align::End,
    });
    add_class(&root, UiClass::PopoverFrame);

    let zone_1 = GtkBox::new(Orientation::Vertical, 4);
    add_class(&zone_1, UiClass::PopoverZone);
    let zone_2 = GtkBox::new(Orientation::Vertical, 4);
    add_class(&zone_2, UiClass::PopoverZone);
    let zone_3_divider = gtk4::Separator::new(Orientation::Horizontal);
    add_class(&zone_3_divider, UiClass::Divider);
    zone_3_divider.set_visible(false);
    let zone_3 = GtkBox::new(Orientation::Vertical, 4);
    add_class(&zone_3, UiClass::PopoverZone);
    zone_3.set_visible(false);

    root.append(&zone_1);
    root.append(&zone_2);
    root.append(&zone_3_divider);
    root.append(&zone_3);

    PopoverFrame {
        root,
        zone_1,
        zone_2,
        zone_3,
        zone_3_divider,
        align,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab_view::tests::with_gtk_thread;
    use crate::theme::ThemePalette;
    use crate::ui::kit::ThemeRegistry;

    fn read_btn_label(button: &impl IsA<Button>) -> Option<String> {
        let child = button.child()?;
        if let Ok(lbl) = child.clone().downcast::<Label>() {
            return Some(lbl.text().to_string());
        }
        if let Ok(bx) = child.downcast::<GtkBox>() {
            let mut cur = bx.first_child();
            while let Some(w) = cur {
                if let Ok(lbl) = w.clone().downcast::<Label>() {
                    return Some(lbl.text().to_string());
                }
                cur = w.next_sibling();
            }
        }
        None
    }

    #[test]
    fn set_button_label_updates_plain_and_icon_buttons() {
        with_gtk_thread(|| {
            let ctx = UiKitContext::new(ThemeRegistry::new(ThemePalette::dark()));

            let plain = action_btn("Before", None, ButtonVariant::Action, None, &ctx);
            assert!(set_button_label(&plain, "After"));
            assert_eq!(read_btn_label(&plain).as_deref(), Some("After"));

            let with_icon = action_btn(
                "Old",
                Some(UiIcon::Folder),
                ButtonVariant::Action,
                None,
                &ctx,
            );
            assert!(set_button_label(&with_icon, "New"));
            assert_eq!(read_btn_label(&with_icon).as_deref(), Some("New"));
            let row = with_icon.child().and_downcast::<GtkBox>().unwrap();
            assert!(
                row.first_child()
                    .and_downcast::<gtk4::DrawingArea>()
                    .is_some(),
                "icon child must be preserved"
            );

            let toggle = toggle_btn(
                Some("Before"),
                Some(UiIcon::Loop),
                ButtonVariant::Action,
                None,
                &ctx,
            );
            assert!(set_button_label(&toggle, "After toggle"));
            assert_eq!(read_btn_label(&toggle).as_deref(), Some("After toggle"));

            let icon_only = icon_btn(
                UiIcon::Gear,
                ButtonVariant::FlatIcon,
                HelpSpec {
                    title: "Settings",
                    shortcut: None,
                    body: None,
                },
                &ctx,
            );
            assert!(!set_button_label(&icon_only.button, "Ignored"));
        });
    }

    fn find_btn_label(button: &impl IsA<Button>) -> Option<Label> {
        let child = button.child()?;
        if let Ok(lbl) = child.clone().downcast::<Label>() {
            return Some(lbl);
        }
        if let Ok(bx) = child.downcast::<GtkBox>() {
            let mut cur = bx.first_child();
            while let Some(w) = cur {
                if let Ok(lbl) = w.clone().downcast::<Label>() {
                    return Some(lbl);
                }
                cur = w.next_sibling();
            }
        }
        None
    }

    #[test]
    fn action_btn_labels_do_not_force_text_body_class() {
        with_gtk_thread(|| {
            let ctx = UiKitContext::new(ThemeRegistry::new(ThemePalette::dark()));
            for variant in [
                ButtonVariant::Primary,
                ButtonVariant::Pill,
                ButtonVariant::Ghost,
                ButtonVariant::Danger,
                ButtonVariant::Action,
            ] {
                let plain = action_btn("Label", None, variant, None, &ctx);
                let lbl = find_btn_label(&plain).expect("plain button label");
                assert!(
                    !lbl.has_css_class("text-body"),
                    "{variant:?} plain button label must inherit button CSS color/font"
                );

                let with_icon = action_btn("Label", Some(UiIcon::Plus), variant, None, &ctx);
                let lbl = find_btn_label(&with_icon).expect("icon button label");
                assert!(
                    !lbl.has_css_class("text-body"),
                    "{variant:?} icon button label must inherit button CSS color/font"
                );
            }
        });
    }

    #[test]
    fn icon_btn_marks_primary_icon_active_only() {
        with_gtk_thread(|| {
            let ctx = UiKitContext::new(ThemeRegistry::new(ThemePalette::dark()));
            let help = HelpSpec {
                title: "Action",
                shortcut: None,
                body: None,
            };
            let primary = icon_btn(UiIcon::Plus, ButtonVariant::Primary, help, &ctx);
            assert!(primary.icon.is_active());

            let flat = icon_btn(UiIcon::Plus, ButtonVariant::FlatIcon, help, &ctx);
            assert!(!flat.icon.is_active());
        });
    }

    #[test]
    fn confirm_btn_toggles_icon_active_state() {
        with_gtk_thread(|| {
            let ctx = UiKitContext::new(ThemeRegistry::new(ThemePalette::dark()));
            let cb = confirm_btn("Delete", "Confirm?", Some(UiIcon::Trash), None, &ctx, || {});
            let iv = cb.icon.as_ref().expect("confirm icon");
            assert!(!iv.is_active());

            cb.button.emit_clicked();
            assert!(iv.is_active());

            cb.cancel();
            assert!(!iv.is_active());
        });
    }
}
