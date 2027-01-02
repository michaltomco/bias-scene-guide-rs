mod buttons;
mod classes;
mod help;
mod sheet;
mod switch;

#[allow(unused_imports)] // Re-exported kit API consumed by Ticket #151 and Phase 2 migrations.
pub use buttons::{
    CONFIRM_REVERT_MS, ConfirmButton, IconButton, PopoverFrame, SegmentedGroup, action_btn,
    confirm_btn, icon_btn, pill_label, popover_frame, section_header, segmented_group,
    set_button_label, toggle_btn,
};
#[allow(unused_imports)]
pub use classes::{
    ButtonVariant, Tone, UiClass, UiState, add_class, set_class, set_scene_class, set_state,
    set_tone,
};
#[allow(unused_imports)]
pub use help::HelpController;
#[allow(unused_imports)]
pub use sheet::{
    SHEET_BOTTOM_PAD, SHEET_EDGE_MARGIN_X, SheetFrame, SheetHost, compute_sheet_bounds,
};
#[allow(unused_imports)]
pub use switch::{SwitchRow, switch_row};

use crate::icons::{UiIcon, draw_ui_icon};
use crate::theme::{ThemeColor, ThemePalette};
use gtk4::cairo::{Context as CairoContext, LinearGradient};
use gtk4::glib::WeakRef;
use gtk4::prelude::*;
use gtk4::{DrawingArea, Widget};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Applies a [`ThemeColor`] with opacity to a Cairo context.
pub fn cairo_set_color(cr: &CairoContext, color: ThemeColor, alpha: f64) {
    let (r, g, b, a) = color.rgba(alpha);
    cr.set_source_rgba(r, g, b, a);
}

/// Applies an opaque [`ThemeColor`] to a Cairo context.
#[allow(dead_code)] // Retained for opaque Cairo fills.
pub fn cairo_set_rgb(cr: &CairoContext, color: ThemeColor) {
    let (r, g, b) = color.rgb();
    cr.set_source_rgb(r, g, b);
}

/// Adds a [`ThemeColor`] stop with opacity to a Cairo linear gradient.
#[allow(dead_code)] // Kit Cairo gradient helper retained for upcoming canvas surfaces.
pub fn cairo_color_stop(grad: &LinearGradient, offset: f64, color: ThemeColor, alpha: f64) {
    let (r, g, b, a) = color.rgba(alpha);
    grad.add_color_stop_rgba(offset, r, g, b, a);
}

/// Musician-facing help specification required on every icon-only button.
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
#[derive(Clone)]
pub struct IconView {
    pub area: DrawingArea,
    icon: Rc<Cell<UiIcon>>,
    active: Rc<Cell<bool>>,
}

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

    #[cfg(test)]
    pub(crate) fn is_active(&self) -> bool {
        self.active.get()
    }
}

#[cfg(test)]
mod snapshots {
    use super::*;
    use crate::icons::UiIcon;
    use crate::prefs::HoverHelpDelay;
    use crate::theme::{ThemePalette, load_named_omarchy_theme};
    use crate::ui::css::build_app_css;
    use gtk4::gdk;
    use gtk4::glib;
    use gtk4::graphene;
    use gtk4::gsk;
    use gtk4::{
        Align, Box as GtkBox, CssProvider, Label, Orientation, Snapshot, WidgetPaintable, Window,
    };
    use std::fs;
    use std::path::PathBuf;

    fn snapshots_dir() -> PathBuf {
        let base = std::env::var_os("MAPLE_CAPTURE_OUT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("target")
                    .join("ui-snapshots")
            });
        let dir = base.join("components");
        let _ = fs::create_dir_all(&dir);
        dir
    }

    fn build_showcase(pal: &ThemePalette) -> (Window, GtkBox) {
        let registry = ThemeRegistry::new(pal.clone());
        let help = HelpController::new(HoverHelpDelay::FiveSeconds);
        let ctx = UiKitContext::new(registry);
        ctx.set_help_hook(help.as_hook());

        let win = Window::new();
        win.set_decorated(false);
        win.set_default_size(640, 420);
        add_class(&win, UiClass::Win);

        let root = GtkBox::new(Orientation::Vertical, 10);
        root.set_margin_top(12);
        root.set_margin_bottom(12);
        root.set_margin_start(12);
        root.set_margin_end(12);
        add_class(&root, UiClass::Win);

        let hdr = GtkBox::new(Orientation::Horizontal, 8);
        add_class(&hdr, UiClass::Header);
        let title = Label::new(Some(&format!("Maple Kit — {}", pal.name)));
        title.set_xalign(0.0);
        title.set_hexpand(true);
        add_class(&title, UiClass::HeaderTitle);
        let pill = Label::new(Some("Help · Esc"));
        add_class(&pill, UiClass::HelpPill);
        hdr.append(&title);
        hdr.append(&pill);
        root.append(&hdr);

        let icons_row = GtkBox::new(Orientation::Horizontal, 6);
        add_class(&icons_row, UiClass::Card);
        let play = icon_btn(
            UiIcon::Play { playing: true },
            ButtonVariant::TransportPlay,
            HelpSpec {
                title: "Play / Pause",
                shortcut: Some("Space"),
                body: None,
            },
            &ctx,
        );
        play.set_active(true);
        icons_row.append(&play.button);
        for (ic, label) in [
            (UiIcon::Metronome, "Metronome"),
            (UiIcon::Tuner, "Tuner"),
            (
                UiIcon::PracticeRec {
                    live: true,
                    disabled: false,
                },
                "Practice Rec",
            ),
            (UiIcon::RecSession, "Recording Session"),
            (UiIcon::PracticeHub, "Practice Hub"),
            (UiIcon::Recall, "Recall Buffer"),
            (UiIcon::Loop, "Loop"),
            (UiIcon::Gear, "Settings"),
        ] {
            let ib = icon_btn(
                ic,
                ButtonVariant::FlatIcon,
                HelpSpec {
                    title: label,
                    shortcut: None,
                    body: None,
                },
                &ctx,
            );
            icons_row.append(&ib.button);
        }
        root.append(&icons_row);

        let btn_row = GtkBox::new(Orientation::Horizontal, 6);
        btn_row.append(&action_btn(
            "Action",
            Some(UiIcon::Folder),
            ButtonVariant::Action,
            None,
            &ctx,
        ));
        btn_row.append(&action_btn(
            "Primary",
            None,
            ButtonVariant::Primary,
            None,
            &ctx,
        ));
        btn_row.append(&action_btn("Ghost", None, ButtonVariant::Ghost, None, &ctx));
        let confirm = confirm_btn("Delete", "Confirm?", Some(UiIcon::Trash), None, &ctx, || {});
        btn_row.append(&confirm.button);
        root.append(&btn_row);

        let controls_row = GtkBox::new(Orientation::Horizontal, 12);
        let seg = segmented_group(
            &[(0, "System", None), (1, "Dark", None), (2, "Light", None)],
            1,
            &ctx,
            |_| {},
        );
        controls_row.append(&seg.widget);
        let sw_on = switch_row("Auto-switch", true, None, &ctx, |_| {});
        let sw_off = switch_row("Silent count-in", false, None, &ctx, |_| {});
        controls_row.append(&sw_on.row);
        controls_row.append(&sw_off.row);
        root.append(&controls_row);

        let chips_row = GtkBox::new(Orientation::Horizontal, 6);
        for (txt, tone) in [
            ("Neutral", Tone::Neutral),
            ("Accent", Tone::Accent),
            ("Route OK", Tone::Ok),
            ("Warning", Tone::Warn),
            ("Danger", Tone::Danger),
        ] {
            chips_row.append(&pill_label(txt, tone, None, &ctx));
        }
        for sc in 1..=6u8 {
            let dot = Label::new(Some(&sc.to_string()));
            dot.set_halign(Align::Center);
            dot.set_valign(Align::Center);
            add_class(&dot, UiClass::SceneDot);
            set_scene_class(&dot, Some(sc));
            chips_row.append(&dot);
        }
        root.append(&chips_row);

        let sheet_body = Label::new(Some(
            "Tier 2 SheetFrame body content with push-view navigation.",
        ));
        sheet_body.set_xalign(0.0);
        add_class(&sheet_body, UiClass::TextBody);
        let sheet = SheetFrame::new("Songs", &sheet_body, &ctx);
        sheet.set_footer_visible(true);
        let footer_lbl = Label::new(Some("Footer slot · 12 songs"));
        add_class(&footer_lbl, UiClass::TextMono);
        sheet.footer.append(&footer_lbl);
        root.append(&sheet.root);

        help.set_help_mode(true);
        root.append(&help.info_strip);

        win.set_child(Some(&root));
        (win, root)
    }

    fn render_theme_png(filename: &str, pal: ThemePalette) -> PathBuf {
        let out_path = snapshots_dir().join(filename);
        let out_c = out_path.clone();

        crate::tab_view::tests::with_gtk_thread(move || {
            #[allow(clippy::disallowed_methods)] // Tier 1 snapshot test applies per-theme CSS.
            let css = CssProvider::new();
            #[allow(clippy::disallowed_methods, deprecated)] // Per-theme snapshot CSS.
            css.load_from_data(&build_app_css(&pal));
            if let Some(display) = gdk::Display::default() {
                gtk4::style_context_add_provider_for_display(&display, &css, 810);
            }

            let (win, root) = build_showcase(&pal);
            win.present();
            let main_ctx = glib::MainContext::default();
            for _ in 0..40 {
                main_ctx.iteration(false);
            }

            let paintable = WidgetPaintable::new(Some(&root));
            let w = root.width().max(1);
            let h = root.height().max(1);
            let snapshot = Snapshot::new();
            paintable.snapshot(&snapshot, w as f64, h as f64);
            let node = snapshot.to_node().expect("widget snapshot node");
            let renderer = win
                .renderer()
                .or_else(|| Some(gsk::CairoRenderer::new().upcast::<gsk::Renderer>()))
                .expect("gsk renderer");
            if !renderer.is_realized() {
                let _ = renderer.realize(win.surface().as_ref());
            }
            let rect = graphene::Rect::new(0.0, 0.0, w as f32, h as f32);
            let texture = renderer.render_texture(&node, Some(&rect));
            texture
                .save_to_png(&out_c)
                .expect("save component snapshot PNG");

            win.close();
            if let Some(display) = gdk::Display::default() {
                gtk4::style_context_remove_provider_for_display(&display, &css);
            }
            for _ in 0..10 {
                main_ctx.iteration(false);
            }
        });

        out_path
    }

    #[test]
    #[ignore]
    fn snapshot_kit_controls() {
        let dark = render_theme_png("dark.png", ThemePalette::dark());
        let light = render_theme_png("light.png", ThemePalette::light());
        let tokyo = render_theme_png(
            "tokyo-night.png",
            load_named_omarchy_theme(
                "tokyo-night",
                "mode = \"dark\"\nbackground = \"#1a1b26\"\nforeground = \"#a9b1d6\"\naccent = \"#7aa2f7\"\n",
            ),
        );
        for p in [&dark, &light, &tokyo] {
            assert!(p.is_file(), "missing snapshot PNG: {}", p.display());
            println!("wrote {}", p.display());
        }
    }
}
