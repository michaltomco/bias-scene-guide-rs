/// Pure-token Silent Studio Strip component CSS (GTK >= 4.16 `:root` + `color-mix()`).
///
/// Zero raw color literals allowed — every color derives from `:root` tokens emitted
/// by `crate::theme::ThemePalette::to_root_css()`. Selector class names maintain exact
/// bidirectional parity with `UiClass::ALL ∪ UiState::ALL ∪ scene-1..=16`.
pub(crate) const COMPONENT_CSS: &str = r#"
/* Shell & Chrome */
.win {
  background: var(--bg-win);
  color: var(--fg);
  border: 0;
  border-radius: 0;
}
.header {
  background: var(--bg-win);
  min-height: 36px;
  padding: 0 10px;
  border-bottom: 1px solid var(--border);
}
.header-title {
  font: 700 13px sans-serif;
  color: var(--fg);
}
.header-subtitle {
  font: 500 11px sans-serif;
  color: var(--fg-secondary);
}
.player-strip {
  background: var(--bg-win);
  padding: 6px 10px;
}
.player-card {
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 8px;
  padding: 8px 10px;
}
.player-card.is-tabs-collapsed {
  border-radius: 10px;
}
.mix-bar {
  background: var(--surface-well);
  border: 1px solid var(--border);
  border-radius: 6px;
  padding: 2px;
}
.mix-btn {
  background: transparent;
  color: var(--fg-secondary);
  border: 0;
  box-shadow: none;
  border-radius: 4px;
  min-width: 34px;
  min-height: 22px;
  padding: 0;
}
.mix-btn:hover {
  background: var(--surface-hover);
  color: var(--fg);
}
.mix-btn.is-active {
  background: var(--accent);
  color: var(--on-accent);
}
.mix-btn.is-compact {
  min-width: 24px;
  min-height: 22px;
}
.transport-bar {
  background: transparent;
  padding: 0;
}
.toolbar-group {
  background: transparent;
  padding: 0;
}
.meta-row {
  background: transparent;
  padding: 2px 0;
}

/* Overlays */
.popover-frame {
  background: var(--surface-raised);
  border: 1px solid var(--border-strong);
  border-radius: 8px;
  padding: 8px;
  box-shadow: 0 12px 28px var(--shadow-popover);
}
.popover-frame .btn-flat-icon {
  min-width: 28px;
  min-height: 28px;
  padding: 0;
}
.btn-flat-icon.is-compact,
.popover-frame .btn-flat-icon.is-compact {
  min-width: 18px;
  min-height: 18px;
  border-radius: 4px;
  padding: 0;
}
.popover-frame .input {
  min-height: 26px;
  padding: 0 6px;
}
.popover-zone {
  background: transparent;
}
.sheet-frame {
  background: var(--surface-raised);
  border: 1px solid var(--border-strong);
  border-radius: 8px;
  box-shadow: 0 16px 36px var(--shadow-sheet);
}
.sheet-header {
  background: var(--surface);
  border-bottom: 1px solid var(--border);
  padding: 8px 12px;
  border-radius: 8px 8px 0 0;
}
.sheet-body {
  background: var(--surface-raised);
  padding: 10px 12px;
}
.sheet-footer {
  background: var(--surface);
  border-top: 1px solid var(--border);
  padding: 8px 12px;
  border-radius: 0 0 8px 8px;
}
.push-header {
  background: var(--surface);
  border-bottom: 1px solid var(--border);
  padding: 6px 10px;
}
.modal-frame {
  background: var(--surface-raised);
  border: 1px solid var(--border-strong);
  border-radius: 8px;
  padding: 12px;
  box-shadow: 0 16px 36px var(--shadow-sheet);
}
.scrim {
  background: var(--scrim);
}
.banner {
  background: var(--surface-well);
  border: 1px solid var(--border);
  border-radius: 6px;
  padding: 6px 10px;
  color: var(--fg-secondary);
}
.banner.is-ok {
  border-color: color-mix(in srgb, var(--sem-green) 55%, transparent);
  background: color-mix(in srgb, var(--sem-green) 14%, transparent);
  color: var(--sem-green);
}
.banner.is-warn {
  border-color: color-mix(in srgb, var(--sem-amber) 55%, transparent);
  background: color-mix(in srgb, var(--sem-amber) 14%, transparent);
  color: var(--sem-amber);
}
.banner.is-danger {
  border-color: color-mix(in srgb, var(--sem-red) 55%, transparent);
  background: color-mix(in srgb, var(--sem-red) 14%, transparent);
  color: var(--sem-red);
}

/* Controls */
.btn-flat-icon {
  background: var(--surface-raised);
  color: var(--fg-secondary);
  border: 1px solid var(--border);
  border-radius: 6px;
  min-width: 28px;
  min-height: 28px;
  padding: 0;
}
.btn-flat-icon:hover {
  background: var(--surface-hover);
  border-color: var(--border-strong);
  color: var(--fg);
}
.btn-flat-icon:active {
  background: color-mix(in srgb, var(--surface-hover) 88%, black);
}
.btn-flat-icon:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -1px;
}
.btn-flat-icon:disabled {
  opacity: 0.40;
}
.btn-flat-icon.is-active,
.btn-flat-icon.is-open,
.btn-flat-icon.is-rec-live {
  background: var(--accent);
  border-color: var(--accent);
  color: var(--on-accent);
}
.btn-flat-icon.is-active:hover,
.btn-flat-icon.is-open:hover,
.btn-flat-icon.is-rec-live:hover {
  background: var(--accent-hi);
  border-color: var(--accent-hi);
}
.btn-flat-icon.is-muted {
  color: var(--fg-muted);
}
.btn-play {
  background: var(--surface-raised);
  color: var(--fg);
  border: 1px solid var(--border);
  border-radius: 6px;
  min-width: 34px;
  min-height: 28px;
  padding: 0;
}
.btn-play:hover {
  background: var(--surface-hover);
  border-color: var(--border-strong);
}
.btn-play:active {
  background: color-mix(in srgb, var(--surface-hover) 88%, black);
}
.btn-play:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -1px;
}
.btn-play:disabled {
  opacity: 0.40;
}
.btn-play.is-active {
  background: var(--accent);
  border-color: var(--accent);
  color: var(--on-accent);
}
.btn-play.is-active:hover {
  background: var(--accent-hi);
  border-color: var(--accent-hi);
}
.btn-action {
  background: var(--surface);
  color: var(--fg);
  border: 1px solid var(--border);
  border-radius: 6px;
  font: 600 11px sans-serif;
  min-height: 28px;
  padding: 0 10px;
}
.btn-action:hover {
  background: var(--surface-hover);
  border-color: var(--border-strong);
}
.btn-action.is-active {
  background: var(--accent);
  border-color: var(--accent);
  color: var(--on-accent);
}
.btn-action.is-active:hover {
  background: var(--accent-hi);
  border-color: var(--accent-hi);
}
.btn-action.is-active .text-body,
.btn-action.is-active .text-muted,
.btn-action.is-active .text-secondary,
.btn-action.is-active .text-mono {
  color: var(--on-accent);
}
.btn-action:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -1px;
}
.btn-action:disabled {
  opacity: 0.40;
}
.btn-primary {
  background: var(--accent);
  color: var(--on-accent);
  border: 1px solid var(--accent);
  border-radius: 6px;
  font: 700 11px sans-serif;
  min-height: 28px;
  padding: 0 10px;
}
.btn-primary:hover {
  background: var(--accent-hi);
  border-color: var(--accent-hi);
}
.btn-primary:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -1px;
}
.btn-primary:disabled {
  opacity: 0.40;
}
.btn-ghost {
  background: transparent;
  color: var(--fg-secondary);
  border: 1px solid transparent;
  border-radius: 6px;
  font: 600 11px sans-serif;
  min-height: 28px;
  padding: 0 8px;
}
.btn-ghost:hover {
  background: var(--surface-hover);
  color: var(--fg);
}
.btn-ghost:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -1px;
}
.btn-danger {
  background: color-mix(in srgb, var(--sem-red) 14%, transparent);
  color: var(--sem-red);
  border: 1px solid color-mix(in srgb, var(--sem-red) 50%, transparent);
  border-radius: 6px;
  font: 700 11px sans-serif;
  min-height: 28px;
  padding: 0 10px;
}
.btn-danger:hover {
  background: color-mix(in srgb, var(--sem-red) 24%, transparent);
}
.btn-danger.is-confirming {
  background: var(--sem-red);
  border-color: var(--sem-red);
  color: var(--on-accent);
}
.btn-danger:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -1px;
}
.btn-pill {
  background: var(--surface);
  color: var(--fg-secondary);
  border: 1px solid var(--border);
  border-radius: 99px;
  font: 600 11px sans-serif;
  min-height: 24px;
  padding: 0 10px;
}
.btn-pill:hover {
  background: var(--surface-hover);
  color: var(--fg);
}
.btn-pill.is-active {
  background: var(--accent);
  border-color: var(--accent);
  color: var(--on-accent);
}
.btn-segmented {
  background: transparent;
  color: var(--fg-secondary);
  border: 0;
  border-radius: 4px;
  font: 600 11px sans-serif;
  min-height: 26px;
  padding: 0 8px;
}
.btn-segmented:hover {
  background: var(--surface-hover);
  color: var(--fg);
}
.btn-segmented.is-active {
  background: var(--accent);
  color: var(--on-accent);
}
.btn-card-row {
  background: var(--surface);
  color: var(--fg);
  border: 1px solid var(--border);
  border-radius: 6px;
  font: 500 11px sans-serif;
  padding: 6px 10px;
}
.btn-card-row:hover {
  background: var(--surface-hover);
  border-color: var(--border-strong);
}
.btn-card-row.is-selected {
  border-color: var(--accent);
}
.segmented-well {
  background: var(--surface-well);
  border: 1px solid var(--border);
  border-radius: 6px;
  padding: 2px;
}
.switch-row {
  background: transparent;
  border-radius: 6px;
  padding: 4px 6px;
  min-height: 28px;
}
.switch-row:hover {
  background: var(--surface-hover);
}
.switch-row:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -1px;
}
.switch-track {
  background: var(--surface-well);
  border: 1px solid var(--border-strong);
  border-radius: 99px;
  min-width: 30px;
  min-height: 16px;
  padding: 2px;
}
.switch-track.is-active {
  background: var(--accent);
  border-color: var(--accent);
}
.switch-knob {
  background: var(--fg-secondary);
  border-radius: 99px;
  min-width: 12px;
  min-height: 12px;
  margin-left: 0;
  transition: margin-left 80ms ease-out;
}
.switch-track.is-active .switch-knob {
  background: var(--on-accent);
  margin-left: 14px;
}
.slider {
  background: transparent;
  border: none;
  outline: none;
  box-shadow: none;
  padding: 6px 0;
}
.slider contents {
  border: none;
  outline: none;
  box-shadow: none;
}
.slider trough {
  background: var(--surface-well);
  border: none;
  outline: none;
  box-shadow: none;
  border-radius: 99px;
  min-height: 4px;
  margin: 0;
}
.slider highlight {
  background: var(--accent);
  border: none;
  outline: none;
  box-shadow: none;
  border-radius: 99px;
  min-height: 4px;
  margin: 0;
}
.slider slider {
  background: var(--fg-secondary);
  border: none;
  border-radius: 99px;
  outline: none;
  box-shadow: none;
  min-width: 10px;
  min-height: 10px;
  margin: -3px 0;
}
.slider:hover slider {
  background: var(--fg);
}
.slider:active slider {
  background: var(--accent-hi);
}
scrollbar {
  background: transparent;
  border: none;
  box-shadow: none;
}
scrollbar trough {
  background: transparent;
  border: none;
  box-shadow: none;
}
scrollbar slider {
  background: var(--border-strong);
  border: none;
  box-shadow: none;
  border-radius: 99px;
}
scrollbar slider:hover {
  background: var(--fg-muted);
}
scrollbar slider:hover:active,
scrollbar slider:active {
  background: var(--accent);
}
.input {
  background: var(--surface-well);
  color: var(--fg);
  border: 1px solid var(--border);
  border-radius: 6px;
  font: 500 11px sans-serif;
  min-height: 28px;
  padding: 0 8px;
}
.input:focus {
  border-color: var(--accent);
}
.chip {
  background: var(--surface-well);
  color: var(--fg-secondary);
  border: 1px solid var(--border);
  border-radius: 99px;
  font: 600 10px monospace;
  font-variant-numeric: tabular-nums;
  padding: 1px 7px;
}
.chip.is-active {
  background: var(--accent);
  border-color: var(--accent);
  color: var(--on-accent);
}
.chip.is-ok {
  border-color: color-mix(in srgb, var(--sem-green) 55%, transparent);
  background: color-mix(in srgb, var(--sem-green) 14%, transparent);
  color: var(--sem-green);
}
.chip.is-warn {
  border-color: color-mix(in srgb, var(--sem-amber) 55%, transparent);
  background: color-mix(in srgb, var(--sem-amber) 14%, transparent);
  color: var(--sem-amber);
}
.chip.is-danger {
  border-color: color-mix(in srgb, var(--sem-red) 55%, transparent);
  background: color-mix(in srgb, var(--sem-red) 14%, transparent);
  color: var(--sem-red);
}
.badge {
  background: var(--surface-well);
  color: var(--fg-secondary);
  border: 1px solid var(--border);
  border-radius: 4px;
  font: 700 9px monospace;
  font-variant-numeric: tabular-nums;
  padding: 1px 5px;
}
.scene-dot {
  border-radius: 99px;
  min-width: 18px;
  min-height: 18px;
}
.divider {
  background: var(--border);
  min-height: 1px;
  min-width: 1px;
}

/* Typography */
.text-micro {
  font: 700 9px monospace;
  letter-spacing: 0.45px;
  font-variant-numeric: tabular-nums;
  color: var(--fg-muted);
}
.text-mono {
  font: 600 10px monospace;
  font-variant-numeric: tabular-nums;
  color: var(--fg-secondary);
}
.text-body {
  font: 500 11px sans-serif;
  color: var(--fg);
}
.text-title {
  font: 700 12px sans-serif;
  color: var(--fg);
}
.text-song {
  font: 700 13px sans-serif;
  color: var(--fg);
}
.text-muted {
  color: var(--fg-muted);
}
.text-secondary {
  color: var(--fg-secondary);
}

/* Content & Surfaces */
.card {
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 6px;
  padding: 8px 10px;
}
.list-row {
  background: transparent;
  border: 1px solid transparent;
  border-radius: 6px;
  padding: 4px 8px;
}
.list-row:hover {
  background: var(--surface-hover);
}
.list-row.is-selected {
  background: color-mix(in srgb, var(--accent) 14%, transparent);
  border-color: color-mix(in srgb, var(--accent) 45%, transparent);
}
.accordion {
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 6px;
}
.empty-state {
  color: var(--fg-muted);
  font: 500 11px sans-serif;
  padding: 16px;
}
.tab-subbar {
  background: var(--surface);
  border-top: 1px solid var(--border);
  min-height: 26px;
  padding: 0 8px;
}
.rec-band {
  background: color-mix(in srgb, var(--sem-red) 12%, transparent);
  border: 1px solid color-mix(in srgb, var(--sem-red) 45%, transparent);
  border-radius: 6px;
  padding: 4px 8px;
}

/* Help */
.help-card {
  background: var(--surface-raised);
  border: 1px solid var(--border-strong);
  border-radius: 8px;
  padding: 8px 10px;
  box-shadow: 0 12px 28px var(--shadow-popover);
}
.info-strip {
  background: var(--canvas);
  border-top: 1px solid var(--border);
  min-height: 26px;
  padding: 0 10px;
  color: var(--fg-secondary);
}
.info-strip.is-help-mode {
  border-top-color: var(--accent);
  color: var(--fg);
}
.keycap {
  background: var(--surface-well);
  color: var(--fg-secondary);
  border: 1px solid var(--border-strong);
  border-radius: 4px;
  font: 700 9px monospace;
  font-variant-numeric: tabular-nums;
  padding: 1px 5px;
}
.help-pill {
  background: var(--accent);
  color: var(--on-accent);
  border-radius: 99px;
  font: 700 10px sans-serif;
  min-height: 20px;
  padding: 0 8px;
}

/* Scene 1..16 semantic hues */
.scene-1 { background: var(--scene-1); color: var(--on-scene-1); }
.scene-2 { background: var(--scene-2); color: var(--on-scene-2); }
.scene-3 { background: var(--scene-3); color: var(--on-scene-3); }
.scene-4 { background: var(--scene-4); color: var(--on-scene-4); }
.scene-5 { background: var(--scene-5); color: var(--on-scene-5); }
.scene-6 { background: var(--scene-6); color: var(--on-scene-6); }
.scene-7 { background: var(--scene-7); color: var(--on-scene-7); }
.scene-8 { background: var(--scene-8); color: var(--on-scene-8); }
.scene-9 { background: var(--scene-9); color: var(--on-scene-9); }
.scene-10 { background: var(--scene-10); color: var(--on-scene-10); }
.scene-11 { background: var(--scene-11); color: var(--on-scene-11); }
.scene-12 { background: var(--scene-12); color: var(--on-scene-12); }
.scene-13 { background: var(--scene-13); color: var(--on-scene-13); }
.scene-14 { background: var(--scene-14); color: var(--on-scene-14); }
.scene-15 { background: var(--scene-15); color: var(--on-scene-15); }
.scene-16 { background: var(--scene-16); color: var(--on-scene-16); }
"#;

/// Composes `palette`'s `:root` token stylesheet with [`COMPONENT_CSS`].
pub(crate) fn build_app_css(palette: &crate::theme::ThemePalette) -> String {
    crate::theme::build_app_css(palette, COMPONENT_CSS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::ThemePalette;
    use crate::ui::kit::{UiClass, UiState};
    use std::cell::RefCell;
    use std::collections::BTreeSet;
    use std::rc::Rc;

    fn strip_css_comments(src: &str) -> String {
        let mut out = String::with_capacity(src.len());
        let bytes = src.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    if bytes[i] == b'\n' {
                        out.push('\n');
                    }
                    i += 1;
                }
                i += 2;
                continue;
            }
            out.push(bytes[i] as char);
            i += 1;
        }
        out
    }

    fn extract_css_class_selectors(css: &str) -> BTreeSet<String> {
        let stripped = strip_css_comments(css);
        let mut out = BTreeSet::new();
        let mut in_block = false;
        let bytes = stripped.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'{' => in_block = true,
                b'}' => in_block = false,
                b'.' if !in_block => {
                    let start = i + 1;
                    let mut end = start;
                    while end < bytes.len() {
                        let ch = bytes[end];
                        if ch.is_ascii_alphanumeric() || ch == b'-' || ch == b'_' {
                            end += 1;
                        } else {
                            break;
                        }
                    }
                    if end > start {
                        out.insert(stripped[start..end].to_string());
                    }
                    i = end;
                    continue;
                }
                _ => {}
            }
            i += 1;
        }
        out
    }

    #[test]
    fn css_class_parity_is_bidirectional() {
        let actual = extract_css_class_selectors(COMPONENT_CSS);
        let mut expected = BTreeSet::new();
        for cls in UiClass::ALL {
            expected.insert(cls.as_str().to_string());
        }
        for st in UiState::ALL {
            expected.insert(st.as_str().to_string());
        }
        for n in 1..=16 {
            expected.insert(format!("scene-{n}"));
        }
        let missing_in_css: Vec<_> = expected.difference(&actual).collect();
        let extra_in_css: Vec<_> = actual.difference(&expected).collect();
        assert!(
            missing_in_css.is_empty() && extra_in_css.is_empty(),
            "COMPONENT_CSS <-> UiClass/UiState/scene-1..16 mismatch:\n  missing in CSS: {missing_in_css:?}\n  extra in CSS: {extra_in_css:?}"
        );
    }

    #[test]
    #[allow(clippy::disallowed_methods)] // Permanent test seam verifying GTK CSS parsing.
    fn css_parses_with_zero_errors_all_themes() {
        let errs = crate::tab_view::tests::with_gtk_thread(|| {
            let errors = Rc::new(RefCell::new(Vec::<String>::new()));
            let provider = gtk4::CssProvider::new();
            let errs_c = errors.clone();
            provider.connect_parsing_error(move |_prov, section, err| {
                let loc = section.start_location();
                errs_c.borrow_mut().push(format!(
                    "CSS parse error at {}:{}: {}",
                    loc.lines() + 1,
                    loc.line_chars() + 1,
                    err.message()
                ));
            });

            let palettes = [
                ThemePalette::dark(),
                ThemePalette::light(),
                crate::theme::load_named_omarchy_theme(
                    "lupine",
                    "mode = \"dark\"\nbackground = \"#1d1924\"\nforeground = \"#e4deee\"\naccent = \"#b794f4\"\n",
                ),
                crate::theme::load_named_omarchy_theme(
                    "tokyo-night",
                    "mode = \"dark\"\nbackground = \"#1a1b26\"\nforeground = \"#a9b1d6\"\naccent = \"#7aa2f7\"\n",
                ),
                crate::theme::load_named_omarchy_theme(
                    "vantablack",
                    "mode = \"dark\"\nbackground = \"#000000\"\nforeground = \"#ffffff\"\naccent = \"#8d8d8d\"\n",
                ),
                crate::theme::load_named_omarchy_theme(
                    "white",
                    "mode = \"light\"\nbackground = \"#ffffff\"\nforeground = \"#000000\"\naccent = \"#6e6e6e\"\n",
                ),
            ];

            for pal in palettes {
                let css = build_app_css(&pal);
                assert_eq!(css, format!("{}\n{}", pal.to_root_css(), COMPONENT_CSS));
                #[allow(deprecated)]
                provider.load_from_data(&css);
            }

            errors.borrow().clone()
        });
        assert!(
            errs.is_empty(),
            "COMPONENT_CSS parse errors across themes:\n{}",
            errs.join("\n")
        );
    }
}
