use crate::click_audio::MetronomeSound;
use crate::theme::{ThemeColor, ThemePalette};
use gtk4::cairo::{Context, FontSlant, FontWeight, LineCap, LineJoin, Operator};
use std::f64::consts::PI;

pub fn set_color(cr: &Context, color: ThemeColor, alpha: f64) {
    crate::ui::kit::cairo_set_color(cr, color, alpha);
}

#[allow(dead_code)] // Consumed by Phase 2 migrated UI surfaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixIconKind {
    Full,
    Bass,
    Guitar,
    Vocals,
    Drums,
}

impl MixIconKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Bass => "bass",
            Self::Guitar => "guitar",
            Self::Vocals => "vocals",
            Self::Drums => "drums",
        }
    }
}

/// Closed icon inventory for all UI buttons and indicators (`src/ui/kit/`).
#[allow(dead_code)] // Full variant set populated for Phase 2 migrations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiIcon {
    // Static UI chrome
    Close,
    Plus,
    Minus,
    Gear,
    Reset,
    Back,
    ChevronDown,
    ChevronRight,
    Up,
    Down,
    Edit,
    Trash,
    Star {
        filled: bool,
    },
    ExtLink,
    Folder,
    More,
    // Primary dock & navigation
    RecSession,
    PracticeHub,
    Recall,
    // Transport & tools
    SeekBack,
    SeekFwd,
    Prev,
    Next,
    AutoSwitch,
    Loop,
    Tabs,
    Follow,
    Metronome,
    Tuner,
    Transpose,
    Power,
    // Stateful variants
    Play {
        playing: bool,
    },
    Volume {
        vol: u8,
        muted: bool,
    },
    Bias(BiasIconState),
    AudioMix {
        kind: MixIconKind,
        crossed: bool,
        active: bool,
        enabled: bool,
    },
    PracticeRec {
        live: bool,
        disabled: bool,
    },
    Eye {
        visible: bool,
        enabled: bool,
    },
    EditScene {
        scene: Option<u8>,
        pinned: bool,
    },
    MetronomeSound(MetronomeSound),
}

fn draw_practice_rec_icon_themed(
    cr: &Context,
    w: f64,
    h: f64,
    live: bool,
    disabled: bool,
    palette: &ThemePalette,
    active: bool,
) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    let col = if disabled {
        palette.fg_muted
    } else if active || live {
        palette.on_accent
    } else {
        palette.fg_secondary
    };
    let alpha = if disabled { 0.40 } else { 1.0 };
    let radius = if live { 5.2 } else { 4.4 };
    set_color(cr, col, alpha);
    cr.arc(cx, cy, radius, 0.0, 2.0 * PI);
    let _ = cr.fill();
}

fn draw_rec_session_icon_themed(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    set_color(cr, col, 1.0);
    cr.set_line_width(1.5);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    rounded_rect(cr, cx - 6.8, cy - 5.2, 13.6, 10.4, 2.2);
    let _ = cr.stroke();
    let heights = [2.2, 4.4, 6.4, 3.6, 2.0];
    for (i, bh) in heights.iter().enumerate() {
        let bx = cx - 4.0 + i as f64 * 2.0;
        cr.move_to(bx, cy - bh / 2.0);
        cr.line_to(bx, cy + bh / 2.0);
        let _ = cr.stroke();
    }
}

fn draw_practice_hub_icon_themed(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    set_color(cr, col, 1.0);
    cr.set_line_width(1.5);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    // Center spine
    cr.move_to(cx, cy - 3.6);
    cr.line_to(cx, cy + 5.0);
    let _ = cr.stroke();
    // Left open page
    cr.move_to(cx, cy - 3.6);
    cr.curve_to(cx - 2.2, cy - 5.2, cx - 5.2, cy - 5.0, cx - 6.8, cy - 4.0);
    cr.line_to(cx - 6.8, cy + 4.4);
    cr.curve_to(cx - 5.0, cy + 3.4, cx - 2.2, cy + 3.6, cx, cy + 5.0);
    let _ = cr.stroke();
    // Right open page
    cr.move_to(cx, cy - 3.6);
    cr.curve_to(cx + 2.2, cy - 5.2, cx + 5.2, cy - 5.0, cx + 6.8, cy - 4.0);
    cr.line_to(cx + 6.8, cy + 4.4);
    cr.curve_to(cx + 5.0, cy + 3.4, cx + 2.2, cy + 3.6, cx, cy + 5.0);
    let _ = cr.stroke();
}

fn draw_recall_icon_themed(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let scale = w.min(h) / 16.0;
    let _ = cr.save();
    cr.translate(w / 2.0, h / 2.0);
    cr.scale(scale, scale);
    set_color(cr, col, 1.0);
    cr.set_line_width(1.3);
    cr.set_line_cap(LineCap::Round);
    let r = 5.3;
    let start = -135.0_f64.to_radians();
    let end = 145.0_f64.to_radians();
    cr.arc(0.0, 0.0, r, start, end);
    let _ = cr.stroke();
    let ax = r * start.cos();
    let ay = r * start.sin();
    let _ = cr.save();
    cr.translate(ax, ay);
    cr.rotate(start - PI / 2.0);
    cr.move_to(2.2, 0.0);
    cr.line_to(-1.6, -1.9);
    cr.line_to(-1.0, 0.0);
    cr.line_to(-1.6, 1.9);
    cr.close_path();
    let _ = cr.fill();
    let _ = cr.restore();
    cr.arc(0.0, 0.0, 1.8, 0.0, 2.0 * PI);
    let _ = cr.fill();
    let _ = cr.restore();
}

fn draw_close_icon_themed(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    set_color(cr, col, 1.0);
    cr.set_line_width(1.65);
    cr.set_line_cap(LineCap::Round);
    cr.move_to(cx - 4.2, cy - 4.2);
    cr.line_to(cx + 4.2, cy + 4.2);
    cr.move_to(cx + 4.2, cy - 4.2);
    cr.line_to(cx - 4.2, cy + 4.2);
    let _ = cr.stroke();
}

fn draw_plus_icon_themed(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    set_color(cr, col, 1.0);
    cr.set_line_width(1.65);
    cr.set_line_cap(LineCap::Round);
    cr.move_to(cx - 4.6, cy);
    cr.line_to(cx + 4.6, cy);
    cr.move_to(cx, cy - 4.6);
    cr.line_to(cx, cy + 4.6);
    let _ = cr.stroke();
}

fn draw_minus_icon_themed(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    set_color(cr, col, 1.0);
    cr.set_line_width(1.65);
    cr.set_line_cap(LineCap::Round);
    cr.move_to(cx - 4.6, cy);
    cr.line_to(cx + 4.6, cy);
    let _ = cr.stroke();
}

fn draw_chevron_themed(cr: &Context, w: f64, h: f64, col: ThemeColor, dir: &str) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    set_color(cr, col, 1.0);
    cr.set_line_width(1.6);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    match dir {
        "left" => {
            cr.move_to(cx + 2.2, cy - 4.2);
            cr.line_to(cx - 2.2, cy);
            cr.line_to(cx + 2.2, cy + 4.2);
        }
        "right" => {
            cr.move_to(cx - 2.2, cy - 4.2);
            cr.line_to(cx + 2.2, cy);
            cr.line_to(cx - 2.2, cy + 4.2);
        }
        "up" => {
            cr.move_to(cx - 4.2, cy + 2.2);
            cr.line_to(cx, cy - 2.2);
            cr.line_to(cx + 4.2, cy + 2.2);
        }
        _ => {
            cr.move_to(cx - 4.2, cy - 2.2);
            cr.line_to(cx, cy + 2.2);
            cr.line_to(cx + 4.2, cy - 2.2);
        }
    }
    let _ = cr.stroke();
}

fn draw_reset_icon_themed(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    set_color(cr, col, 1.0);
    cr.set_line_width(1.55);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    let r = 4.9;
    let start = -0.8 * PI;
    cr.arc(cx, cy, r, start, 0.85 * PI);
    let _ = cr.stroke();
    let ax = cx + r * start.cos();
    let ay = cy + r * start.sin();
    cr.move_to(ax - 0.6, ay - 2.8);
    cr.line_to(ax, ay);
    cr.line_to(ax + 2.8, ay + 0.4);
    let _ = cr.stroke();
}

fn draw_pencil_icon_themed(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    set_color(cr, col, 1.0);
    let _ = cr.save();
    cr.translate(cx, cy);
    cr.rotate(-PI / 4.0);
    // Solid eraser cap on upper-right end
    rounded_rect(cr, 3.6, -2.0, 2.4, 4.0, 0.9);
    let _ = cr.fill();
    // Solid pencil barrel (1.0px negative-space ferrule gap at x = 2.6..3.6)
    cr.rectangle(-3.2, -2.0, 5.8, 4.0);
    let _ = cr.fill();
    // Solid triangular tip pointing lower-left
    cr.move_to(-3.2, -2.0);
    cr.line_to(-6.4, 0.0);
    cr.line_to(-3.2, 2.0);
    cr.close_path();
    let _ = cr.fill();
    let _ = cr.restore();
}

fn draw_trash_icon_themed(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    set_color(cr, col, 1.0);
    cr.set_line_width(1.4);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    cr.move_to(cx - 5.2, cy - 3.4);
    cr.line_to(cx + 5.2, cy - 3.4);
    cr.move_to(cx - 2.0, cy - 3.4);
    cr.line_to(cx - 2.0, cy - 5.2);
    cr.line_to(cx + 2.0, cy - 5.2);
    cr.line_to(cx + 2.0, cy - 3.4);
    let _ = cr.stroke();
    cr.move_to(cx - 3.9, cy - 3.2);
    cr.line_to(cx - 3.2, cy + 5.4);
    cr.line_to(cx + 3.2, cy + 5.4);
    cr.line_to(cx + 3.9, cy - 3.2);
    let _ = cr.stroke();
}

fn draw_star_icon_themed(cr: &Context, w: f64, h: f64, col: ThemeColor, filled: bool) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    set_color(cr, col, 1.0);
    cr.set_line_width(1.4);
    cr.set_line_join(LineJoin::Round);
    let outer = 5.6;
    let inner = 2.5;
    for i in 0..10 {
        let ang = -PI / 2.0 + i as f64 * (PI / 5.0);
        let r = if i % 2 == 0 { outer } else { inner };
        let px = cx + r * ang.cos();
        let py = cy + r * ang.sin();
        if i == 0 {
            cr.move_to(px, py);
        } else {
            cr.line_to(px, py);
        }
    }
    cr.close_path();
    if filled {
        let _ = cr.fill();
    } else {
        let _ = cr.stroke();
    }
}

fn draw_folder_icon_themed(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    set_color(cr, col, 1.0);
    cr.set_line_width(1.45);
    cr.set_line_join(LineJoin::Round);
    cr.move_to(cx - 6.0, cy - 4.2);
    cr.line_to(cx - 1.6, cy - 4.2);
    cr.line_to(cx - 0.2, cy - 2.4);
    cr.line_to(cx + 6.0, cy - 2.4);
    cr.line_to(cx + 6.0, cy + 4.8);
    cr.line_to(cx - 6.0, cy + 4.8);
    cr.close_path();
    let _ = cr.stroke();
}

fn draw_more_icon_themed(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    set_color(cr, col, 1.0);
    for dx in [-4.4, 0.0, 4.4] {
        cr.arc(cx + dx, cy, 1.45, 0.0, 2.0 * PI);
        let _ = cr.fill();
    }
}

/// Theme-aware entry point for rendering any [`UiIcon`] variant onto Cairo.
#[allow(dead_code)] // Called by `src/ui/kit/` `IconView` and Phase 2 migrations.
pub fn draw_ui_icon(
    cr: &Context,
    w: f64,
    h: f64,
    icon: UiIcon,
    palette: &ThemePalette,
    active: bool,
) {
    let col = if active {
        palette.on_accent
    } else {
        palette.fg_secondary
    };
    match icon {
        UiIcon::Close => draw_close_icon_themed(cr, w, h, col),
        UiIcon::Plus => draw_plus_icon_themed(cr, w, h, col),
        UiIcon::Minus => draw_minus_icon_themed(cr, w, h, col),
        UiIcon::Gear => draw_gear_icon_themed(cr, w, h, col),
        UiIcon::Reset => draw_reset_icon_themed(cr, w, h, col),
        UiIcon::Back => draw_chevron_themed(cr, w, h, col, "left"),
        UiIcon::ChevronDown => draw_chevron_themed(cr, w, h, col, "down"),
        UiIcon::ChevronRight => draw_chevron_themed(cr, w, h, col, "right"),
        UiIcon::Up => draw_chevron_themed(cr, w, h, col, "up"),
        UiIcon::Down => draw_chevron_themed(cr, w, h, col, "down"),
        UiIcon::Edit => draw_pencil_icon_themed(cr, w, h, col),
        UiIcon::Trash => draw_trash_icon_themed(cr, w, h, col),
        UiIcon::Star { filled } => {
            let star_col = if filled && !active {
                palette.accent
            } else {
                col
            };
            draw_star_icon_themed(cr, w, h, star_col, filled);
        }
        UiIcon::ExtLink => draw_extlink_icon_with_color(cr, w, h, col),
        UiIcon::Folder => draw_folder_icon_themed(cr, w, h, col),
        UiIcon::More => draw_more_icon_themed(cr, w, h, col),
        UiIcon::RecSession => draw_rec_session_icon_themed(cr, w, h, col),
        UiIcon::PracticeHub => draw_practice_hub_icon_themed(cr, w, h, col),
        UiIcon::Recall => draw_recall_icon_themed(cr, w, h, col),
        UiIcon::SeekBack => draw_seek_icon_with_color(cr, w, h, -1, col),
        UiIcon::SeekFwd => draw_seek_icon_with_color(cr, w, h, 1, col),
        UiIcon::Prev => draw_step_icon_with_color(cr, w, h, -1, col),
        UiIcon::Next => draw_step_icon_with_color(cr, w, h, 1, col),
        UiIcon::AutoSwitch => draw_auto_icon_with_color(cr, w, h, col),
        UiIcon::Loop => draw_loop_icon_with_color(cr, w, h, col),
        UiIcon::Tabs => draw_tabs_icon_with_color(cr, w, h, col),
        UiIcon::Follow => draw_follow_icon_with_color(cr, w, h, col),
        UiIcon::Metronome => draw_metronome_icon_with_color(cr, w, h, col),
        UiIcon::Tuner => draw_tuner_icon_with_color(cr, w, h, col),
        UiIcon::Transpose => draw_transpose_icon_with_color(cr, w, h, col),
        UiIcon::Power => draw_power_icon_with_color(cr, w, h, col),
        UiIcon::Play { playing } => {
            let play_col = if playing || active {
                palette.on_accent
            } else {
                palette.fg_secondary
            };
            draw_play_icon_with_color(cr, w, h, playing, play_col);
        }
        UiIcon::Volume { vol, muted } => {
            let vol_col = if active {
                palette.on_accent
            } else if muted || vol == 0 {
                palette.fg_muted
            } else {
                palette.fg_secondary
            };
            draw_vol_icon_with_color(cr, w, h, vol as f64, muted, vol_col);
        }
        UiIcon::Bias(state) => {
            let (bias_col, bias_alpha) = if state.pinned || active {
                (palette.on_accent, 1.0)
            } else if state.launching {
                (palette.fg_secondary, 0.50)
            } else if state.visible || state.hidden {
                (palette.fg_secondary, 1.0)
            } else {
                (palette.fg_muted, 1.0)
            };
            draw_bias_icon_with_color(cr, w, h, state, bias_col, bias_alpha, palette.sem_red);
        }
        UiIcon::AudioMix {
            kind,
            crossed,
            active: mix_active,
            enabled,
        } => {
            let key = if crossed {
                format!("no_{}", kind.as_str())
            } else {
                kind.as_str().to_string()
            };
            let (mix_col, mix_alpha) = if mix_active || active {
                (palette.on_accent, 1.0)
            } else if enabled {
                (palette.fg_secondary, 1.0)
            } else {
                (palette.fg_muted, 0.45)
            };
            draw_mix_icon_with_color(cr, w, h, &key, mix_col, mix_alpha);
        }
        UiIcon::PracticeRec { live, disabled } => {
            draw_practice_rec_icon_themed(cr, w, h, live, disabled, palette, active);
        }
        UiIcon::Eye { visible, enabled } => {
            let (eye_col, eye_alpha) = if !enabled {
                (palette.fg_muted, 0.55)
            } else if visible || active {
                (palette.on_accent, 1.0)
            } else {
                (palette.fg_secondary, 1.0)
            };
            draw_eye_icon_with_color(cr, w, h, visible, eye_col, eye_alpha);
        }
        UiIcon::EditScene { scene, pinned } => {
            let edit_col = if pinned || active {
                palette.on_accent
            } else if let Some(s) = scene {
                palette.scene_colors(s).0
            } else {
                palette.fg_secondary
            };
            draw_edit_icon_with_color(cr, w, h, edit_col);
        }
        UiIcon::MetronomeSound(sound) => {
            draw_metronome_sound_icon_with_color(cr, w, h, sound, col);
        }
    }
}

pub fn rounded_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 1.5 * PI);
    cr.close_path();
}

fn draw_mix_glyph(cr: &Context, w: f64, h: f64, kind: &str, col: ThemeColor, alpha: f64) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    let _ = cr.save();
    set_color(cr, col, alpha);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    match kind {
        "full" => {
            // Pure solid disc silhouette with clean center hole
            cr.push_group();
            set_color(cr, col, alpha);
            cr.arc(cx, cy, 7.2, 0.0, 2.0 * PI);
            let _ = cr.fill();
            cr.set_operator(Operator::DestOut);
            set_color(cr, col, 1.0);
            cr.arc(cx, cy, 2.2, 0.0, 2.0 * PI);
            let _ = cr.fill();
            let _ = cr.pop_group_to_source();
            let _ = cr.paint();
        }
        "bass" => {
            // B1: Fender 4-in-line bass headstock (4 big knobs)
            cr.translate(cx - 12.0, cy - 9.0);
            cr.move_to(10.4, 16.9);
            cr.line_to(10.4, 9.5);
            cr.curve_to(10.4, 6.2, 9.4, 4.2, 10.6, 2.1);
            cr.curve_to(11.4, 0.8, 14.3, 0.9, 15.1, 2.4);
            cr.curve_to(15.9, 4.0, 15.4, 6.0, 16.2, 8.2);
            cr.curve_to(17.0, 10.3, 15.3, 12.6, 14.6, 14.4);
            cr.line_to(14.4, 16.9);
            cr.close_path();
            let _ = cr.fill();
            cr.set_line_width(1.35);
            for py in [3.1, 6.7, 10.3, 13.9] {
                cr.move_to(7.8, py);
                cr.line_to(10.8, py);
                let _ = cr.stroke();
                cr.arc(6.5, py, 1.95, 0.0, 2.0 * PI);
                let _ = cr.fill();
            }
        }
        "guitar" => {
            // G2: Classic 3+3 open-book guitar headstock (6 compact knobs)
            cr.translate(cx - 12.0, cy - 9.0);
            cr.move_to(9.6, 17.0);
            cr.line_to(8.5, 11.8);
            cr.line_to(7.9, 2.9);
            cr.curve_to(9.3, 1.9, 10.67, 1.77, 12.0, 2.5);
            cr.curve_to(13.33, 1.77, 14.7, 1.9, 16.1, 2.9);
            cr.line_to(15.5, 11.8);
            cr.line_to(14.4, 17.0);
            cr.close_path();
            let _ = cr.fill();
            cr.set_line_width(1.05);
            for py in [4.4, 8.2, 12.0] {
                cr.move_to(6.4, py);
                cr.line_to(8.8, py);
                let _ = cr.stroke();
                cr.arc(5.4, py, 1.28, 0.0, 2.0 * PI);
                let _ = cr.fill();
                cr.move_to(15.2, py);
                cr.line_to(17.6, py);
                let _ = cr.stroke();
                cr.arc(18.6, py, 1.28, 0.0, 2.0 * PI);
                let _ = cr.fill();
            }
        }
        "vocals" => {
            rounded_rect(cr, cx - 2.7, cy - 7.1, 5.4, 8.6, 2.7);
            let _ = cr.fill();
            cr.set_line_width(1.55);
            cr.arc(cx, cy - 1.1, 4.7, 0.05, PI - 0.05);
            let _ = cr.stroke();
            cr.move_to(cx, cy + 3.6);
            cr.line_to(cx, cy + 6.5);
            cr.move_to(cx - 3.3, cy + 6.5);
            cr.line_to(cx + 3.3, cy + 6.5);
            let _ = cr.stroke();
        }
        "drums" => {
            // Pure solid drum silhouette with crossed drumsticks above
            cr.set_line_width(1.6);
            cr.move_to(cx - 6.1, cy - 7.1);
            cr.line_to(cx + 4.1, cy - 2.0);
            cr.move_to(cx + 6.1, cy - 7.1);
            cr.line_to(cx - 4.1, cy - 2.0);
            let _ = cr.stroke();
            let _ = cr.save();
            cr.translate(cx, cy - 0.6);
            cr.scale(6.6, 1.9);
            cr.arc(0.0, 0.0, 1.0, 0.0, 2.0 * PI);
            let _ = cr.restore();
            let _ = cr.fill();
            cr.new_path();
            let _ = cr.save();
            cr.translate(cx, cy - 0.6);
            cr.scale(6.6, 1.9);
            cr.arc_negative(0.0, 0.0, 1.0, PI, 0.0);
            let _ = cr.restore();
            let _ = cr.save();
            cr.translate(cx, cy + 4.8);
            cr.scale(6.6, 2.2);
            cr.arc(0.0, 0.0, 1.0, 0.0, PI);
            let _ = cr.restore();
            cr.close_path();
            let _ = cr.fill();
        }
        _ => {}
    }
    let _ = cr.restore();
}

fn draw_mix_icon_with_color(
    cr: &Context,
    w: f64,
    h: f64,
    mode_key: &str,
    col: ThemeColor,
    alpha: f64,
) {
    let crossed = mode_key.starts_with("no_");
    let kind = mode_key.strip_prefix("no_").unwrap_or(mode_key);
    let _ = cr.save();
    cr.push_group();
    draw_mix_glyph(cr, w, h, kind, col, alpha);
    if crossed {
        let (cx, cy) = (w / 2.0, h / 2.0);
        cr.set_line_cap(LineCap::Round);
        cr.set_operator(Operator::DestOut);
        set_color(cr, col, 1.0);
        cr.set_line_width(3.4);
        cr.move_to(cx - 8.2, cy - 6.2);
        cr.line_to(cx + 8.2, cy + 6.2);
        let _ = cr.stroke();
        cr.set_operator(Operator::Over);
        set_color(cr, col, alpha);
        cr.set_line_width(1.9);
        cr.move_to(cx - 8.2, cy - 6.2);
        cr.line_to(cx + 8.2, cy + 6.2);
        let _ = cr.stroke();
    }
    let _ = cr.pop_group_to_source();
    let _ = cr.paint();
    let _ = cr.restore();
}

fn draw_play_icon_with_color(cr: &Context, w: f64, h: f64, playing: bool, col: ThemeColor) {
    set_color(cr, col, 1.0);
    if playing {
        let (bw, bh, gap, r) = (3.8, 11.4, 3.2, 1.1);
        let x0 = (w - (bw * 2.0 + gap)) / 2.0;
        let y0 = (h - bh) / 2.0;
        rounded_rect(cr, x0, y0, bw, bh, r);
        let _ = cr.fill();
        rounded_rect(cr, x0 + bw + gap, y0, bw, bh, r);
        let _ = cr.fill();
    } else {
        let (tw, th) = (9.6, 11.4);
        let cy = h / 2.0;
        let x0 = w / 2.0 - tw * 0.43;
        cr.move_to(x0, cy - th / 2.0);
        cr.line_to(x0 + tw, cy);
        cr.line_to(x0, cy + th / 2.0);
        cr.close_path();
        let _ = cr.fill_preserve();
        cr.set_line_join(LineJoin::Round);
        cr.set_line_width(0.8);
        let _ = cr.stroke();
    }
}

fn draw_step_icon_with_color(cr: &Context, w: f64, h: f64, direction: i32, col: ThemeColor) {
    set_color(cr, col, 1.0);
    let (bw, bh, gap, tw, th) = (2.2, 9.6, 1.4, 7.2, 9.6);
    let total_w = bw + gap + tw;
    let x0 = (w - total_w) / 2.0;
    let cy = h / 2.0;
    cr.set_line_join(LineJoin::Round);
    cr.set_line_width(0.7);
    if direction < 0 {
        rounded_rect(cr, x0, cy - bh / 2.0, bw, bh, 0.8);
        let _ = cr.fill();
        cr.move_to(x0 + bw + gap, cy);
        cr.line_to(x0 + total_w, cy - th / 2.0);
        cr.line_to(x0 + total_w, cy + th / 2.0);
        cr.close_path();
        let _ = cr.fill_preserve();
        let _ = cr.stroke();
    } else {
        cr.move_to(x0, cy - th / 2.0);
        cr.line_to(x0 + tw, cy);
        cr.line_to(x0, cy + th / 2.0);
        cr.close_path();
        let _ = cr.fill_preserve();
        let _ = cr.stroke();
        rounded_rect(cr, x0 + tw + gap, cy - bh / 2.0, bw, bh, 0.8);
        let _ = cr.fill();
    }
}

fn draw_seek_icon_with_color(cr: &Context, w: f64, h: f64, direction: i32, col: ThemeColor) {
    set_color(cr, col, 1.0);
    let (tw, th, overlap) = (6.6, 9.0, 5.4);
    let total_w = tw + overlap;
    let x0 = (w - total_w) / 2.0;
    let cy = h / 2.0;
    cr.set_line_join(LineJoin::Round);
    cr.set_line_width(0.7);
    for dx in [0.0, overlap] {
        if direction < 0 {
            cr.move_to(x0 + dx, cy);
            cr.line_to(x0 + dx + tw, cy - th / 2.0);
            cr.line_to(x0 + dx + tw, cy + th / 2.0);
        } else {
            cr.move_to(x0 + dx, cy - th / 2.0);
            cr.line_to(x0 + dx + tw, cy);
            cr.line_to(x0 + dx, cy + th / 2.0);
        }
        cr.close_path();
        let _ = cr.fill_preserve();
        let _ = cr.stroke();
    }
}

fn draw_vol_icon_with_color(cr: &Context, w: f64, h: f64, vol: f64, muted: bool, col: ThemeColor) {
    let is_muted = muted || vol <= 0.5;
    set_color(cr, col, 1.0);
    let (ox, oy) = ((w - 16.0) / 2.0, (h - 14.0) / 2.0);
    cr.move_to(ox + 1.0, oy + 4.8);
    cr.line_to(ox + 4.0, oy + 4.8);
    cr.line_to(ox + 7.6, oy + 1.6);
    cr.line_to(ox + 7.6, oy + 12.4);
    cr.line_to(ox + 4.0, oy + 9.2);
    cr.line_to(ox + 1.0, oy + 9.2);
    cr.close_path();
    let _ = cr.fill();
    cr.set_line_width(1.6);
    cr.set_line_cap(LineCap::Round);
    if is_muted {
        cr.move_to(ox + 10.6, oy + 4.4);
        cr.line_to(ox + 15.0, oy + 9.6);
        cr.move_to(ox + 15.0, oy + 4.4);
        cr.line_to(ox + 10.6, oy + 9.6);
        let _ = cr.stroke();
    } else {
        cr.arc(ox + 7.4, oy + 7.0, 3.6, -0.75, 0.75);
        let _ = cr.stroke();
        if vol > 50.0 {
            cr.arc(ox + 7.4, oy + 7.0, 6.4, -0.75, 0.75);
            let _ = cr.stroke();
        }
    }
}

fn draw_auto_icon_with_color(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    set_color(cr, col, 1.0);
    cr.move_to(cx + 1.4, cy - 6.8);
    cr.line_to(cx - 4.7, cy + 0.8);
    cr.line_to(cx - 0.1, cy + 0.8);
    cr.line_to(cx - 1.5, cy + 6.8);
    cr.line_to(cx + 4.8, cy - 1.0);
    cr.line_to(cx + 0.2, cy - 1.0);
    cr.close_path();
    let _ = cr.fill();
}

fn draw_edit_icon_with_color(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    // Matches BIAS FX 2's SCENE icon: three filled dots in a right-pointing triangle
    let (cx, cy) = (w / 2.0, h / 2.0);
    let r = 2.05;
    set_color(cr, col, 1.0);
    for (dx, dy) in [(-3.0, -3.6), (-3.0, 3.6), (3.4, 0.0)] {
        cr.arc(cx + dx, cy + dy, r, 0.0, 2.0 * PI);
        let _ = cr.fill();
    }
}

pub fn draw_scene_semaphore_dot(
    cr: &Context,
    w: f64,
    h: f64,
    scene_col: ThemeColor,
    selected: bool,
    enabled: bool,
) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    let alpha = if !enabled {
        0.38
    } else if selected {
        1.0
    } else {
        0.55
    };
    let radius = (w.min(h) * 0.23).clamp(3.8, 5.2);
    set_color(cr, scene_col, alpha);
    cr.arc(cx, cy, radius, 0.0, 2.0 * PI);
    let _ = cr.fill();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecSceneDotState {
    Selected,
    HasMain,
    HasTake,
    Empty,
}

pub fn draw_rec_scene_dot(
    cr: &Context,
    w: f64,
    h: f64,
    scene_col: ThemeColor,
    on_scene_col: ThemeColor,
    state: RecSceneDotState,
) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    if state == RecSceneDotState::Selected {
        rounded_rect(cr, 0.5, 0.5, w - 1.0, h - 1.0, 4.0);
        set_color(cr, scene_col, 1.0);
        let _ = cr.fill();
        set_color(cr, on_scene_col, 0.92);
        cr.arc(cx, cy, 2.6, 0.0, 2.0 * PI);
        let _ = cr.fill();
    } else {
        let (alpha, radius) = match state {
            RecSceneDotState::HasMain => (0.95, (w.min(h) * 0.24).clamp(4.0, 5.2)),
            RecSceneDotState::HasTake => (0.62, (w.min(h) * 0.23).clamp(3.8, 5.0)),
            RecSceneDotState::Empty | RecSceneDotState::Selected => {
                (0.34, (w.min(h) * 0.21).clamp(3.5, 4.6))
            }
        };
        set_color(cr, scene_col, alpha);
        cr.arc(cx, cy, radius, 0.0, 2.0 * PI);
        let _ = cr.fill();
    }
}

pub fn draw_numbered_scene_dot(
    cr: &Context,
    w: f64,
    h: f64,
    (scene_col, on_scene_col): (ThemeColor, ThemeColor),
    number: i32,
    selected: bool,
    enabled: bool,
) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    let s = w.min(h);
    let (bg_alpha, radius) = if !enabled {
        (0.14, s * 0.40)
    } else if selected {
        (1.0, s * 0.44)
    } else {
        (0.24, s * 0.40)
    };
    set_color(cr, scene_col, bg_alpha);
    cr.arc(cx, cy, radius, 0.0, 2.0 * PI);
    let _ = cr.fill();

    let text = number.to_string();
    cr.select_font_face("sans-serif", FontSlant::Normal, FontWeight::Bold);
    cr.set_font_size(if number >= 10 { 9.5 } else { 10.5 });
    if let Ok(ext) = cr.text_extents(&text) {
        if !enabled {
            set_color(cr, scene_col, 0.35);
        } else if selected {
            set_color(cr, on_scene_col, 1.0);
        } else {
            set_color(cr, scene_col, 0.92);
        }
        cr.move_to(
            cx - ext.width() / 2.0 - ext.x_bearing(),
            cy - ext.height() / 2.0 - ext.y_bearing(),
        );
        let _ = cr.show_text(&text);
    }
}

fn draw_loop_icon_with_color(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    let r = 5.6;
    set_color(cr, col, 1.0);
    cr.set_line_width(1.7);
    cr.set_line_cap(LineCap::Round);
    cr.arc(cx, cy, r, -2.55, -0.35);
    let _ = cr.stroke();
    let (tx, ty) = (cx + r * (-0.35f64).cos(), cy + r * (-0.35f64).sin());
    cr.move_to(tx + 1.2, ty + 1.5);
    cr.line_to(tx - 3.0, ty - 0.1);
    cr.line_to(tx + 1.2, ty - 2.9);
    cr.close_path();
    let _ = cr.fill();
    cr.arc(cx, cy, r, 0.59, 2.79);
    let _ = cr.stroke();
    let (bx, by) = (cx + r * 2.79f64.cos(), cy + r * 2.79f64.sin());
    cr.move_to(bx - 1.2, by - 1.5);
    cr.line_to(bx + 3.0, by + 0.1);
    cr.line_to(bx - 1.2, by + 2.9);
    cr.close_path();
    let _ = cr.fill();
}

fn draw_tabs_icon_with_color(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (ox, oy) = ((w - 16.0) / 2.0, (h - 12.0) / 2.0);
    set_color(cr, col, 1.0);
    cr.set_line_width(1.3);
    cr.set_line_cap(LineCap::Round);
    let ys = [oy, oy + 3.8, oy + 7.6, oy + 11.4];
    for &y in &ys {
        cr.move_to(ox + 0.5, y);
        cr.line_to(ox + 15.5, y);
    }
    let _ = cr.stroke();
    for (dx, li) in [(3.6, 1), (8.2, 0), (12.6, 2)] {
        cr.arc(ox + dx, ys[li], 2.05, 0.0, 2.0 * PI);
        let _ = cr.fill();
    }
}

fn draw_follow_icon_with_color(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    set_color(cr, col, 1.0);
    cr.set_line_width(1.5);
    cr.arc(cx, cy, 4.5, 0.0, 2.0 * PI);
    let _ = cr.stroke();
    cr.arc(cx, cy, 1.6, 0.0, 2.0 * PI);
    let _ = cr.fill();
    cr.set_line_cap(LineCap::Round);
    for (dx, dy) in [(0.0, -6.5), (0.0, 6.5), (-6.5, 0.0), (6.5, 0.0)] {
        cr.move_to(cx + dx * 0.65, cy + dy * 0.65);
        cr.line_to(cx + dx, cy + dy);
    }
    let _ = cr.stroke();
}

fn draw_extlink_icon_with_color(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    set_color(cr, col, 1.0);
    cr.set_line_width(1.5);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    cr.move_to(cx - 0.5, cy - 4.5);
    cr.line_to(cx - 5.0, cy - 4.5);
    cr.line_to(cx - 5.0, cy + 4.8);
    cr.line_to(cx + 4.3, cy + 4.8);
    cr.line_to(cx + 4.3, cy + 0.5);
    let _ = cr.stroke();
    cr.move_to(cx + 0.6, cy - 4.5);
    cr.line_to(cx + 5.0, cy - 4.5);
    cr.line_to(cx + 5.0, cy - 0.1);
    let _ = cr.stroke();
    cr.move_to(cx - 1.0, cy + 1.0);
    cr.line_to(cx + 4.8, cy - 4.3);
    let _ = cr.stroke();
}

fn draw_gear_icon_themed(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    let _ = cr.save();
    cr.push_group();
    set_color(cr, col, 1.0);
    // Solid central hub disc
    cr.arc(cx, cy, 4.9, 0.0, 2.0 * PI);
    let _ = cr.fill();
    // 8 integrated rounded stubby teeth protruding to r = 6.8
    for i in 0..8 {
        let ang = i as f64 * (PI / 4.0);
        let _ = cr.save();
        cr.translate(cx, cy);
        cr.rotate(ang);
        rounded_rect(cr, -1.15, -6.8, 2.3, 3.0, 0.6);
        let _ = cr.fill();
        let _ = cr.restore();
    }
    // Punched hollow circular center
    cr.set_operator(Operator::DestOut);
    set_color(cr, col, 1.0);
    cr.arc(cx, cy, 2.3, 0.0, 2.0 * PI);
    let _ = cr.fill();
    let _ = cr.pop_group_to_source();
    let _ = cr.paint();
    let _ = cr.restore();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BiasIconState {
    pub visible: bool,
    pub hidden: bool,
    pub launching: bool,
    pub pinned: bool,
    pub alert: bool,
}

fn draw_bias_icon_with_color(
    cr: &Context,
    w: f64,
    h: f64,
    state: BiasIconState,
    col: ThemeColor,
    alpha: f64,
    alert_col: ThemeColor,
) {
    let BiasIconState {
        visible,
        hidden,
        launching,
        pinned: _,
        alert,
    } = state;
    let crossed = !visible && !hidden && !launching;
    let (cx, cy) = (w / 2.0, h / 2.0);
    let _ = cr.save();
    cr.push_group();
    set_color(cr, col, alpha);
    rounded_rect(cr, cx - 5.2, cy - 6.6, 10.4, 13.2, 2.0);
    let _ = cr.fill();
    rounded_rect(cr, cx - 6.4, cy - 1.6, 1.4, 2.6, 0.5);
    let _ = cr.fill();
    rounded_rect(cr, cx + 5.0, cy - 1.6, 1.4, 2.6, 0.5);
    let _ = cr.fill();
    cr.set_operator(Operator::DestOut);
    set_color(cr, col, 1.0);
    cr.arc(cx - 2.2, cy - 3.4, 1.35, 0.0, 2.0 * PI);
    let _ = cr.fill();
    cr.arc(cx + 2.2, cy - 3.4, 1.35, 0.0, 2.0 * PI);
    let _ = cr.fill();
    rounded_rect(cr, cx - 3.6, cy + 0.2, 7.2, 4.9, 1.0);
    let _ = cr.fill();
    cr.set_operator(Operator::Over);
    set_color(cr, col, alpha);
    rounded_rect(cr, cx - 2.4, cy + 1.3, 4.8, 2.7, 0.5);
    let _ = cr.fill();
    if crossed {
        cr.set_line_cap(LineCap::Round);
        cr.set_operator(Operator::DestOut);
        set_color(cr, col, 1.0);
        cr.set_line_width(3.2);
        cr.move_to(cx - 6.8, cy - 6.0);
        cr.line_to(cx + 6.8, cy + 6.0);
        let _ = cr.stroke();
        cr.set_operator(Operator::Over);
        set_color(cr, col, alpha);
        cr.set_line_width(1.6);
        cr.move_to(cx - 6.8, cy - 6.0);
        cr.line_to(cx + 6.8, cy + 6.0);
        let _ = cr.stroke();
    }
    let _ = cr.pop_group_to_source();
    let _ = cr.paint();
    if alert && (visible || hidden) {
        set_color(cr, alert_col, 1.0);
        cr.arc(cx + 5.8, cy - 5.2, 2.5, 0.0, 2.0 * PI);
        let _ = cr.fill();
    }
    let _ = cr.restore();
}

fn draw_metronome_icon_with_color(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    set_color(cr, col, 1.0);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    cr.set_line_width(1.5);
    // A-frame body
    cr.move_to(cx - 5.2, cy + 5.8);
    cr.line_to(cx - 1.8, cy - 5.4);
    cr.line_to(cx + 1.8, cy - 5.4);
    cr.line_to(cx + 5.2, cy + 5.8);
    cr.close_path();
    let _ = cr.stroke();
    // Base horizontal bar
    cr.move_to(cx - 3.6, cy + 2.6);
    cr.line_to(cx + 3.6, cy + 2.6);
    let _ = cr.stroke();
    // Angled pendulum arm + bob
    cr.set_line_width(1.6);
    cr.move_to(cx, cy + 4.4);
    cr.line_to(cx + 4.6, cy - 4.2);
    let _ = cr.stroke();
    cr.arc(cx + 2.8, cy - 0.8, 1.45, 0.0, 2.0 * PI);
    let _ = cr.fill();
}

fn draw_tuner_icon_with_color(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    set_color(cr, col, 1.0);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    cr.set_line_width(1.6);
    // Two parallel prongs joined by semicircular U-curve
    cr.move_to(cx - 3.2, cy - 6.2);
    cr.line_to(cx - 3.2, cy - 0.4);
    cr.arc_negative(cx, cy - 0.4, 3.2, PI, 0.0);
    cr.line_to(cx + 3.2, cy - 6.2);
    let _ = cr.stroke();
    // Vertical stem
    cr.move_to(cx, cy + 2.8);
    cr.line_to(cx, cy + 6.0);
    let _ = cr.stroke();
    // Foot dot
    cr.arc(cx, cy + 6.1, 1.15, 0.0, 2.0 * PI);
    let _ = cr.fill();
}

fn draw_transpose_icon_with_color(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    set_color(cr, col, 1.0);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);

    // Flat (♭) silhouette on the left
    let fx = cx - 5.8;
    cr.set_line_width(1.4);
    cr.move_to(fx, cy - 5.4);
    cr.line_to(fx, cy + 4.2);
    cr.curve_to(fx + 3.6, cy + 2.4, fx + 4.0, cy - 1.2, fx, cy - 0.1);
    let _ = cr.stroke();

    // Sharp (♯) silhouette on the right
    let sx = cx + 3.4;
    cr.set_line_width(1.3);
    cr.move_to(sx - 1.6, cy - 4.8);
    cr.line_to(sx - 1.6, cy + 5.6);
    cr.move_to(sx + 1.6, cy - 5.6);
    cr.line_to(sx + 1.6, cy + 4.8);
    cr.move_to(sx - 3.5, cy - 0.9);
    cr.line_to(sx + 3.5, cy - 2.3);
    cr.move_to(sx - 3.5, cy + 2.3);
    cr.line_to(sx + 3.5, cy + 0.9);
    let _ = cr.stroke();
}

fn draw_power_icon_with_color(cr: &Context, w: f64, h: f64, col: ThemeColor) {
    let (cx, cy) = (w / 2.0, h / 2.0 + 0.5);
    let r = (w.min(h).min(16.0) * 0.34).max(3.5);
    set_color(cr, col, 1.0);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_width(1.6);
    // Open circle arc (gap at top around -PI/2)
    let gap = 0.62;
    cr.arc(cx, cy, r, -PI / 2.0 + gap, 1.5 * PI - gap);
    let _ = cr.stroke();
    // Vertical stem
    cr.move_to(cx, cy - r - 1.4);
    cr.line_to(cx, cy - 0.4);
    let _ = cr.stroke();
}

fn draw_eye_icon_with_color(
    cr: &Context,
    w: f64,
    h: f64,
    visible: bool,
    col: ThemeColor,
    alpha: f64,
) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    let _ = cr.save();
    cr.push_group();
    set_color(cr, col, alpha);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    cr.set_line_width(1.5);
    // Almond eye outline
    cr.move_to(cx - 7.0, cy);
    cr.curve_to(cx - 3.6, cy - 5.2, cx + 3.6, cy - 5.2, cx + 7.0, cy);
    cr.curve_to(cx + 3.6, cy + 5.2, cx - 3.6, cy + 5.2, cx - 7.0, cy);
    cr.close_path();
    let _ = cr.stroke();
    // Center pupil
    cr.arc(cx, cy, 2.2, 0.0, 2.0 * PI);
    let _ = cr.fill();
    if !visible {
        cr.set_operator(Operator::DestOut);
        set_color(cr, col, 1.0);
        cr.set_line_width(3.2);
        cr.move_to(cx - 6.8, cy - 5.8);
        cr.line_to(cx + 6.8, cy + 5.8);
        let _ = cr.stroke();
        cr.set_operator(Operator::Over);
        set_color(cr, col, alpha);
        cr.set_line_width(1.55);
        cr.move_to(cx - 6.8, cy - 5.8);
        cr.line_to(cx + 6.8, cy + 5.8);
        let _ = cr.stroke();
    }
    let _ = cr.pop_group_to_source();
    let _ = cr.paint();
    let _ = cr.restore();
}

fn draw_metronome_sound_icon_with_color(
    cr: &Context,
    w: f64,
    h: f64,
    sound: crate::click_audio::MetronomeSound,
    col: ThemeColor,
) {
    use crate::click_audio::MetronomeSound;
    let (cx, cy) = (w / 2.0, h / 2.0);
    let _ = cr.save();
    set_color(cr, col, 1.0);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);

    match sound {
        MetronomeSound::Woodblock => {
            cr.set_line_width(1.45);
            rounded_rect(cr, cx - 6.5, cy - 1.2, 13.0, 6.6, 1.6);
            let _ = cr.stroke();
            // Resonant horizontal slit
            cr.move_to(cx - 4.0, cy + 2.1);
            cr.line_to(cx + 4.0, cy + 2.1);
            let _ = cr.stroke();
            // Mallet head tapping top + angled stick
            cr.arc(cx + 1.2, cy - 4.0, 1.4, 0.0, 2.0 * PI);
            let _ = cr.fill();
            cr.move_to(cx + 2.2, cy - 4.6);
            cr.line_to(cx + 6.4, cy - 6.4);
            let _ = cr.stroke();
        }
        MetronomeSound::Rimshot => {
            cr.set_line_width(1.4);
            // Angled snare drum rim ellipse
            let _ = cr.save();
            cr.translate(cx - 0.5, cy + 2.0);
            cr.scale(1.0, 0.45);
            cr.arc(0.0, 0.0, 6.4, 0.0, 2.0 * PI);
            let _ = cr.restore();
            let _ = cr.stroke();
            // Diagonal drumstick crossing the rim edge
            cr.set_line_width(1.6);
            cr.move_to(cx - 6.5, cy - 4.5);
            cr.line_to(cx + 5.5, cy + 1.5);
            let _ = cr.stroke();
            // Impact accent ticks near strike point
            cr.set_line_width(1.2);
            cr.move_to(cx + 2.0, cy - 3.6);
            cr.line_to(cx + 3.2, cy - 5.4);
            let _ = cr.stroke();
            cr.move_to(cx + 4.6, cy - 2.2);
            cr.line_to(cx + 6.4, cy - 3.2);
            let _ = cr.stroke();
        }
        MetronomeSound::Digital => {
            cr.set_line_width(1.55);
            cr.move_to(cx - 7.0, cy + 3.8);
            cr.line_to(cx - 4.8, cy + 3.8);
            cr.line_to(cx - 4.8, cy - 4.2);
            cr.line_to(cx - 1.2, cy - 4.2);
            cr.line_to(cx - 1.2, cy + 3.8);
            cr.line_to(cx + 2.2, cy + 3.8);
            cr.line_to(cx + 2.2, cy - 4.2);
            cr.line_to(cx + 5.8, cy - 4.2);
            cr.line_to(cx + 5.8, cy + 3.8);
            cr.line_to(cx + 7.2, cy + 3.8);
            let _ = cr.stroke();
        }
        MetronomeSound::Cowbell => {
            cr.set_line_width(1.45);
            // Trapezoidal cowbell body
            cr.move_to(cx - 3.2, cy - 3.5);
            cr.line_to(cx + 3.2, cy - 3.5);
            cr.line_to(cx + 5.8, cy + 5.5);
            cr.line_to(cx - 5.8, cy + 5.5);
            cr.close_path();
            let _ = cr.stroke();
            // U-loop mounting bracket at top
            cr.arc(cx, cy - 3.5, 2.1, PI, 2.0 * PI);
            let _ = cr.stroke();
            // Inner bottom rim line
            cr.set_line_width(1.2);
            cr.move_to(cx - 4.1, cy + 3.3);
            cr.curve_to(cx - 1.5, cy + 2.5, cx + 1.5, cy + 2.5, cx + 4.1, cy + 3.3);
            let _ = cr.stroke();
        }
        MetronomeSound::HiHat => {
            cr.set_line_width(1.4);
            // Vertical center rod
            cr.move_to(cx, cy - 6.2);
            cr.line_to(cx, cy + 6.2);
            let _ = cr.stroke();
            // Top clutch bar
            cr.move_to(cx - 2.0, cy - 4.2);
            cr.line_to(cx + 2.0, cy - 4.2);
            let _ = cr.stroke();
            // Opposed shallow cymbal profiles
            cr.set_line_width(1.55);
            cr.move_to(cx - 7.0, cy - 0.5);
            cr.curve_to(cx - 3.2, cy - 3.2, cx + 3.2, cy - 3.2, cx + 7.0, cy - 0.5);
            let _ = cr.stroke();
            cr.move_to(cx - 7.0, cy + 0.5);
            cr.curve_to(cx - 3.2, cy + 3.2, cx + 3.2, cy + 3.2, cx + 7.0, cy + 0.5);
            let _ = cr.stroke();
        }
    }
    let _ = cr.restore();
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk4::cairo::{Format, ImageSurface};

    fn render_dot(scene_col: ThemeColor, selected: bool, enabled: bool) -> (i32, Vec<u8>) {
        let (w, h) = (24, 22);
        let mut surface = ImageSurface::create(Format::ARgb32, w, h).expect("create surface");
        {
            let cr = Context::new(&surface).expect("create context");
            draw_scene_semaphore_dot(&cr, w as f64, h as f64, scene_col, selected, enabled);
        }
        surface.flush();
        let stride = surface.stride() as usize;
        let data = surface.data().expect("surface data").to_vec();
        (stride as i32, data)
    }

    fn px_bgra(data: &[u8], stride: i32, x: i32, y: i32) -> [u8; 4] {
        let idx = (y * stride + x * 4) as usize;
        [data[idx], data[idx + 1], data[idx + 2], data[idx + 3]]
    }

    fn alpha_mask(data: &[u8], stride: i32, w: i32, h: i32) -> Vec<bool> {
        let mut mask = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                mask.push(px_bgra(data, stride, x, y)[3] > 0);
            }
        }
        mask
    }

    #[test]
    fn draw_scene_semaphore_dot_keeps_circle_size_and_uses_full_opacity_when_selected() {
        let scene_col = ThemePalette::dark().scenes[0];
        let (stride_sel, data_sel) = render_dot(scene_col, true, true);
        let (stride_unsel, data_unsel) = render_dot(scene_col, false, true);
        let (stride_dis, data_dis) = render_dot(scene_col, true, false);

        let sel_center = px_bgra(&data_sel, stride_sel, 12, 11);
        let sel_corner = px_bgra(&data_sel, stride_sel, 2, 2);
        let expected_b = (scene_col.b() * 255.0).round() as i32;
        let expected_g = (scene_col.g() * 255.0).round() as i32;
        let expected_r = (scene_col.r() * 255.0).round() as i32;
        assert_eq!(sel_center[3], 255, "selected center should be opaque");
        assert!(
            (sel_center[0] as i32 - expected_b).abs() <= 1
                && (sel_center[1] as i32 - expected_g).abs() <= 1
                && (sel_center[2] as i32 - expected_r).abs() <= 1,
            "selected center BGRA {sel_center:?} should match scene_col RGB ({expected_r}, {expected_g}, {expected_b})"
        );
        assert_eq!(sel_corner[3], 0, "selected corner should be transparent");

        let unsel_center = px_bgra(&data_unsel, stride_unsel, 12, 11);
        let unsel_corner = px_bgra(&data_unsel, stride_unsel, 2, 2);
        let expected_unsel_a = (0.55_f64 * 255.0).round() as i32;
        assert!(
            (unsel_center[3] as i32 - expected_unsel_a).abs() <= 1,
            "unselected center alpha {} should be near {}",
            unsel_center[3],
            expected_unsel_a
        );
        assert!(unsel_center[3] < sel_center[3]);
        assert_eq!(
            unsel_corner[3], 0,
            "unselected corner should be transparent"
        );

        assert_eq!(
            alpha_mask(&data_sel, stride_sel, 24, 22),
            alpha_mask(&data_unsel, stride_unsel, 24, 22),
            "selected and unselected dots must have identical circle silhouettes"
        );

        let dis_center = px_bgra(&data_dis, stride_dis, 12, 11);
        let dis_corner = px_bgra(&data_dis, stride_dis, 2, 2);
        let expected_dis_a = (0.38_f64 * 255.0).round() as i32;
        assert!(
            (dis_center[3] as i32 - expected_dis_a).abs() <= 1,
            "disabled center alpha {} should be near {}",
            dis_center[3],
            expected_dis_a
        );
        assert_eq!(dis_corner[3], 0, "disabled corner should be transparent");
    }
}
