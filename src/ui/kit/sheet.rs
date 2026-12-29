use super::buttons::icon_btn;
use super::classes::{ButtonVariant, UiClass, add_class};
use super::{HelpSpec, UiKitContext};
use crate::icons::UiIcon;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, GestureClick, Label, Orientation, Overlay, PolicyType,
    ScrolledWindow, Stack, Widget,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Minimum horizontal margin on each side of a mounted sheet inside the overlay (`12 px` each = `24 px` total).
pub const SHEET_EDGE_MARGIN_X: i32 = 24;
/// Minimum bottom clearance below a mounted sheet (`16 px`).
pub const SHEET_BOTTOM_PAD: i32 = 16;

/// Computes clamped sheet width and scrollable body max height so sheets never clip at `520×420`.
pub fn compute_sheet_bounds(
    overlay_w: i32,
    overlay_h: i32,
    target_w: i32,
    top_offset: i32,
) -> (i32, i32) {
    let max_w = (overlay_w - SHEET_EDGE_MARGIN_X).max(1);
    let clamped_w = target_w.max(1).min(max_w);
    let max_content_h = (overlay_h - top_offset.max(0) - SHEET_BOTTOM_PAD).max(1);
    (clamped_w, max_content_h)
}

#[derive(Clone)]
struct PushedView {
    name: String,
    widget: Widget,
    back_label: String,
}

/// Unified Tier 2 sheet container with Header (title + action slot + Close),
/// scrollable Body with inline push-view navigation, and Footer.
#[allow(dead_code)] // Consumed by Phase 2/3 Tier 2 sheet migrations.
#[derive(Clone)]
pub struct SheetFrame {
    pub root: GtkBox,
    pub header: GtkBox,
    pub title_label: Label,
    pub action_slot: GtkBox,
    pub close_btn: Button,
    pub push_header: GtkBox,
    back_btn: Button,
    back_label: Label,
    pub scroll: ScrolledWindow,
    stack: Stack,
    root_body: Widget,
    pub footer: GtkBox,
    nav_stack: Rc<RefCell<Vec<PushedView>>>,
    next_id: Rc<Cell<u32>>,
}

#[allow(dead_code)]
impl SheetFrame {
    pub fn new(title: &str, body: &impl IsA<Widget>, ctx: &UiKitContext) -> Self {
        let root = GtkBox::new(Orientation::Vertical, 0);
        add_class(&root, UiClass::SheetFrame);

        let header = GtkBox::new(Orientation::Horizontal, 8);
        add_class(&header, UiClass::SheetHeader);
        let title_label = Label::new(Some(title));
        title_label.set_xalign(0.0);
        title_label.set_hexpand(true);
        add_class(&title_label, UiClass::TextTitle);

        let action_slot = GtkBox::new(Orientation::Horizontal, 4);
        action_slot.set_valign(Align::Center);

        let close_ib = icon_btn(
            UiIcon::Close,
            ButtonVariant::FlatIcon,
            HelpSpec {
                title: "Close",
                shortcut: Some("Esc"),
                body: None,
            },
            ctx,
        );
        let close_btn = close_ib.button;

        header.append(&title_label);
        header.append(&action_slot);
        header.append(&close_btn);

        let push_header = GtkBox::new(Orientation::Horizontal, 6);
        add_class(&push_header, UiClass::PushHeader);
        push_header.set_visible(false);
        let back_ib = icon_btn(
            UiIcon::Back,
            ButtonVariant::FlatIcon,
            HelpSpec {
                title: "Back",
                shortcut: None,
                body: None,
            },
            ctx,
        );
        let back_btn = back_ib.button;
        let back_label = Label::new(None);
        back_label.set_xalign(0.0);
        back_label.set_hexpand(true);
        add_class(&back_label, UiClass::TextBody);
        push_header.append(&back_btn);
        push_header.append(&back_label);

        let stack = Stack::new();
        stack.set_hhomogeneous(false);
        stack.set_vhomogeneous(false);
        let root_body = body.as_ref().clone();
        stack.add_named(&root_body, Some("root"));
        stack.set_visible_child_name("root");

        let scroll = ScrolledWindow::new();
        scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
        scroll.set_propagate_natural_height(true);
        scroll.set_hexpand(true);
        add_class(&scroll, UiClass::SheetBody);
        scroll.set_child(Some(&stack));

        let footer = GtkBox::new(Orientation::Horizontal, 8);
        add_class(&footer, UiClass::SheetFooter);
        footer.set_visible(false);

        root.append(&header);
        root.append(&push_header);
        root.append(&scroll);
        root.append(&footer);

        let frame = Self {
            root,
            header,
            title_label,
            action_slot,
            close_btn,
            push_header,
            back_btn: back_btn.clone(),
            back_label,
            scroll,
            stack,
            root_body,
            footer,
            nav_stack: Rc::new(RefCell::new(Vec::new())),
            next_id: Rc::new(Cell::new(1)),
        };

        let f_back = frame.clone();
        back_btn.connect_clicked(move |_| {
            f_back.pop_view();
        });

        frame
    }

    /// Updates the sheet header title.
    pub fn set_title(&self, title: &str) {
        self.title_label.set_text(title);
    }

    /// Shows or hides the footer bar.
    pub fn set_footer_visible(&self, visible: bool) {
        self.footer.set_visible(visible);
    }

    /// Clamps the scrollable body's maximum height.
    pub fn set_max_content_height(&self, max_h: i32) {
        self.scroll.set_max_content_height(max_h.max(1));
    }

    /// Connects a callback to the header Close button.
    pub fn set_close_handler(&self, cb: impl Fn() + 'static) {
        self.close_btn.connect_clicked(move |_| cb());
    }

    /// Pushes an inline sub-view onto the sheet stack and reveals the Back header.
    pub fn push_view(&self, back_label: &str, content: &impl IsA<Widget>) {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        let name = format!("view-{id}");
        let widget = content.as_ref().clone();
        self.stack.add_named(&widget, Some(&name));
        self.stack.set_visible_child_name(&name);
        self.nav_stack.borrow_mut().push(PushedView {
            name,
            widget,
            back_label: back_label.to_string(),
        });
        self.header.set_visible(false);
        self.back_label.set_text(back_label);
        self.push_header.set_visible(true);
    }

    /// Pops the top inline sub-view. Returns `true` if a sub-view was popped.
    pub fn pop_view(&self) -> bool {
        let Some(popped) = self.nav_stack.borrow_mut().pop() else {
            return false;
        };
        let next = self.nav_stack.borrow().last().cloned();
        match next {
            Some(prev) => {
                self.stack.set_visible_child_name(&prev.name);
                self.back_label.set_text(&prev.back_label);
                self.push_header.set_visible(true);
                self.header.set_visible(false);
            }
            None => {
                self.stack.set_visible_child_name("root");
                self.push_header.set_visible(false);
                self.header.set_visible(true);
            }
        }
        self.stack.remove(&popped.widget);
        true
    }

    /// Current inline navigation depth (`0` = root view).
    pub fn push_depth(&self) -> usize {
        self.nav_stack.borrow().len()
    }
}

type ScrimClickCallback = Rc<dyn Fn()>;

/// Owns the GTK [`Overlay`], single click-to-dismiss `Scrim`, and dynamic width/height clamping
/// for mounted Tier 2 sheets and modals.
#[allow(dead_code)] // Consumed by Phase 2/3 Tier 2 sheet & modal migrations.
#[derive(Clone)]
pub struct SheetHost {
    pub overlay: Overlay,
    scrim: GtkBox,
    slot: GtkBox,
    active_target_w: Rc<Cell<i32>>,
    active_top_offset: Rc<Cell<i32>>,
    active_scrim_dismisses: Rc<Cell<bool>>,
    active_scroll: Rc<RefCell<Option<ScrolledWindow>>>,
    on_scrim_click: Rc<RefCell<Option<ScrimClickCallback>>>,
}

#[allow(dead_code)]
impl SheetHost {
    pub fn new(base_child: &impl IsA<Widget>) -> Self {
        let overlay = Overlay::new();
        overlay.set_child(Some(base_child));

        let scrim = GtkBox::new(Orientation::Vertical, 0);
        scrim.set_hexpand(true);
        scrim.set_vexpand(true);
        add_class(&scrim, UiClass::Scrim);
        scrim.set_visible(false);

        let slot = GtkBox::new(Orientation::Vertical, 0);
        slot.set_halign(Align::Center);
        slot.set_valign(Align::Start);
        slot.set_visible(false);

        overlay.add_overlay(&scrim);
        overlay.add_overlay(&slot);

        let active_target_w = Rc::new(Cell::new(0));
        let active_top_offset = Rc::new(Cell::new(40));
        let active_scrim_dismisses = Rc::new(Cell::new(true));
        let active_scroll: Rc<RefCell<Option<ScrolledWindow>>> = Rc::new(RefCell::new(None));
        let on_scrim_click: Rc<RefCell<Option<ScrimClickCallback>>> = Rc::new(RefCell::new(None));

        let click = GestureClick::new();
        let dismiss_flag = active_scrim_dismisses.clone();
        let cb_slot = on_scrim_click.clone();
        let scrim_ref = scrim.clone();
        let slot_ref = slot.clone();
        let scroll_ref = active_scroll.clone();
        click.connect_released(move |g, _, _, _| {
            g.set_state(gtk4::EventSequenceState::Claimed);
            if !dismiss_flag.get() {
                return;
            }
            if let Some(cb) = cb_slot.borrow().clone() {
                cb();
            } else {
                scrim_ref.set_visible(false);
                slot_ref.set_visible(false);
                *scroll_ref.borrow_mut() = None;
            }
        });
        scrim.add_controller(click);

        Self {
            overlay,
            scrim,
            slot,
            active_target_w,
            active_top_offset,
            active_scrim_dismisses,
            active_scroll,
            on_scrim_click,
        }
    }

    pub fn set_on_scrim_click(&self, cb: impl Fn() + 'static) {
        *self.on_scrim_click.borrow_mut() = Some(Rc::new(cb));
    }

    pub fn is_visible(&self) -> bool {
        self.slot.is_visible()
    }

    /// Mounts a [`SheetFrame`] with scrim visibility and dynamic bounds clamping.
    pub fn present_sheet(
        &self,
        frame: &SheetFrame,
        target_w: i32,
        top_offset: i32,
        scrim_dismisses: bool,
    ) {
        *self.active_scroll.borrow_mut() = Some(frame.scroll.clone());
        self.present_widget(&frame.root, target_w, top_offset, true, scrim_dismisses);
    }

    /// Mounts any overlay widget (sheet or modal) inside the host slot.
    pub fn present_widget(
        &self,
        widget: &impl IsA<Widget>,
        target_w: i32,
        top_offset: i32,
        scrim_visible: bool,
        scrim_dismisses: bool,
    ) {
        while let Some(child) = self.slot.first_child() {
            self.slot.remove(&child);
        }
        self.active_target_w.set(target_w);
        self.active_top_offset.set(top_offset.max(0));
        self.active_scrim_dismisses.set(scrim_dismisses);
        self.slot.set_margin_top(top_offset.max(0));
        self.slot.append(widget);
        self.scrim.set_visible(scrim_visible);
        self.slot.set_visible(true);
        let ow = self.overlay.width();
        let oh = self.overlay.height();
        if ow > 0 && oh > 0 {
            self.recompute_bounds(ow, oh);
        }
    }

    /// Updates scrim visibility and click-to-dismiss policy for overlays mounted outside `slot`.
    pub fn set_scrim(&self, visible: bool, dismisses: bool) {
        self.active_scrim_dismisses.set(dismisses);
        self.scrim.set_visible(visible);
    }

    /// Hides the active sheet/modal and scrim.
    pub fn dismiss(&self) {
        self.scrim.set_visible(false);
        self.slot.set_visible(false);
        *self.active_scroll.borrow_mut() = None;
        while let Some(child) = self.slot.first_child() {
            self.slot.remove(&child);
        }
    }

    /// Recomputes dynamic width and scrollable body max height on window resize.
    pub fn recompute_bounds(&self, overlay_w: i32, overlay_h: i32) {
        let target_w = self.active_target_w.get();
        if target_w <= 0 || !self.slot.is_visible() {
            return;
        }
        let (clamped_w, max_h) =
            compute_sheet_bounds(overlay_w, overlay_h, target_w, self.active_top_offset.get());
        self.slot.set_size_request(clamped_w, -1);
        if let Some(scroll) = self.active_scroll.borrow().as_ref() {
            scroll.set_max_content_height(max_h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_bounds_clamp_cleanly_at_min_window_size() {
        // Minimum supported window size: 520×420.
        let (w, h) = compute_sheet_bounds(520, 420, 560, 40);
        assert_eq!(w, 520 - 24);
        assert_eq!(h, 420 - 40 - 16);

        // Wide window keeps target width intact.
        let (w_wide, h_wide) = compute_sheet_bounds(1260, 780, 480, 40);
        assert_eq!(w_wide, 480);
        assert_eq!(h_wide, 780 - 40 - 16);

        // Degenerate tiny sizes stay >= 1.
        let (w_tiny, h_tiny) = compute_sheet_bounds(10, 10, 300, 40);
        assert_eq!(w_tiny, 1);
        assert_eq!(h_tiny, 1);
    }
}
