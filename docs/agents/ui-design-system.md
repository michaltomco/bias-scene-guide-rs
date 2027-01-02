# UI Design System Reference

Read this guide before modifying `src/ui/`, `src/icons.rs`, `crates/maple-core/src/theme.rs`, or `crates/maple-core/src/toolbar_dropdowns.rs`.

## Authoritative files

- `crates/maple-core/src/theme.rs` — design tokens & `ThemeColor`
- `src/ui/kit/` — typed widgets, `UiClass`/`UiState`/`UiIcon`, delayed help & `SheetHost`
- `src/ui/css.rs` — token-only component CSS
- `crates/maple-core/src/toolbar_dropdowns.rs` — overlay state machine, alignment & policy
- `docs/adr/0007-ui-design-system-and-agent-enforcement.md` — architecture & enforcement decision record

## Adding a floating toolbar popover

Floating toolbar popovers are auto-mounted by shell construction rather than at their builder call site:

1. Register the `OverlayId` variant in `OverlayId::TOOLBAR_POPOVERS` in `crates/maple-core/src/toolbar_dropdowns.rs` (with its `OverlaySpec` entry).
2. Return `(anchor, drawer)` from `toolbar_dropdown_widgets` in `src/ui/dropdowns.rs`.
3. Store the constructed popover handle on `App` (e.g. `a.inst_detect.popover = Some(frame.root.clone())`) and call `wire_toolbar_dropdown_motion`; have the builder return `()` instead of an unused handle.
4. Rely on the central `for &dd in OverlayId::TOOLBAR_POPOVERS` loop in `src/ui/mod.rs` to call `configure_floating_dropdown(&card_overlay, &d, spec.width, spec.align)` (and mount `OverlayTier::Tier2Sheet` overlays directly). Floating child menus in `OverlayId::SUBMENUS` mount in the loop immediately after so they stack above parent popovers.

## Floating toolbar dropdown alignment

- **Left-side toolbar dropdowns** MUST align their **left edge** to the anchor button's left edge (`DropdownAlign::Start`, GTK `Align::Start` + `margin_start`) and expand rightward.
- **Right-side toolbar dropdowns** MUST align their **right edge** to the anchor button's right edge (`DropdownAlign::End`, GTK `Align::End` + `margin_end`) and expand leftward — never approximate right-edge alignment via `Align::Start` + `margin_start`.

## Floating sub-dropdown menus

Inside popovers (e.g. BIAS Presets, BIAS Output, Tab Parts):

- Mount on `card_overlay` *after* parent popovers (`UiClass::PopoverFrame`) so they float above without pushing sibling rows down.
- Use `BtnAction` trigger buttons (`TextBody` + optional `TextMono`/`TextMuted` + `UiIcon::ChevronDown`), keeping the trigger button neutral when open (do not set `UiState::Active` or highlight the trigger button).
- Use `UiClass::BtnCardRow` (`500 11px sans-serif`, `4px` vertical row spacing, `--accent` selected outline) for every option row — matching the BIAS Presets dropdown look.
- Mirror alignment with the parent side (`DropdownAlign::Start` expanding rightward on left-side controls; `DropdownAlign::End` expanding leftward on right-side controls).
- Never call `set_visible(...)` while holding an `App` `RefCell` borrow (extract handles, drop borrow, then toggle visibility).

## Power & `−`/`+` controls

- Use one canonical `28×28` `BtnFlatIcon` + `UiIcon::Power` design placed on the side closest to its toolbar anchor (leftmost on left-side popovers, rightmost on right-side popovers).
- Render `−`/`+` stepper buttons compact (`18×18`, `.btn-flat-icon.is-compact`, `Align::Center`) while keeping the `−`/`+` glyph at full size.

## Typed kit label helpers

- Use `kit::set_button_label(&btn, text)` to update the visible text of action/toggle buttons (handles both plain `Label` children and icon-plus-label `GtkBox` containers).
- Use `SwitchRow::set_label(text)` to update a switch row's visible label and accessible name.
- Never downcast internal GTK child trees in `src/ui/` modules just to mutate label text.

## Visual verification

Run `./scripts/capture-ui` and visually inspect the generated PNGs in `target/ui-snapshots/`:

- Use `--components` for widget or theme token changes.
- Use full-window wide (`1260×780`) + compact (`560×720`) captures for layout, toolbar, or overlay changes.
- Batch multiple themes or surfaces in a single invocation (e.g. `--theme dark,light --surface main,looper`) so the binary builds once, and pass `--no-build` when reusing an already-built binary.
- Use `--dry-run` to inspect resolved paths and capture targets without launching a compositor or compiling.
- Guard startup background worker seeds and main-thread channel drains on `!capture_mode` so live worker events never overwrite seeded capture state.
