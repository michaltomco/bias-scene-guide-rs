# Desktop & Pro-Audio UX/UI Design Principles and Viable Approaches

**Ticket**: [fretline#132](https://github.com/michaltomco/fretline/issues/132) (Parent map: [#131](https://github.com/michaltomco/fretline/issues/131))
**Branch**: `research/desktop-pro-audio-ux-ui`
**Scope**: Primary-source UX/UI design principles and desktop/pro-audio paradigms for a minimalist GTK4 guitar & bass practice studio, covering (1) GNOME HIG (GTK4) vs. DAW/pro-audio/hardware-pedal UI patterns, (2) minimalist icon-driven controls & silhouette iconography, (3) Fitts's law & spatial-locality dropdown/popover ergonomics, (4) tooltip & progressive-disclosure help ergonomics, (5) arm's-length legibility & narrow/tiled-window density, and (6) three genuinely distinct visual/UX directions worth prototyping for Fretline.
**Out of Scope**: Pixel-level mocks, CSS theme rewrites, modifying live application code, and mobile/touch-only layouts.

---

## Executive Summary & Local Codebase Grounding

Fretline sits at the intersection of a **native GTK4 Linux desktop utility** and a **single-window pro-audio practice studio**. That hybrid position explains why blind adherence to either generic GNOME app chrome or skeuomorphic amp-sim racks creates friction: generic HIG encourages text-heavy inline labels and instant tooltips, while traditional DAWs crowd fixed panels that collapse poorly at tiled widths.

| Dimension | Current Fretline Grounding | Location |
| :--- | :--- | :--- |
| Window / Card Bounds | `MIN_CARD_W = 520`, `DEFAULT_CARD_W = 1040`, `MIN_CARD_H = 420` | `src/prefs.rs` |
| Floating Toolbar Dropdowns | 10 dropdowns coordinated headlessly (`Sound`, `Transpose`, `BiasSound`, `Metronome`, `Tuner`, `Edit`, `Looper`, `Practice`, `PracticeHub`, `Recall`); `DropdownAlign::Start` (left-side) vs. `DropdownAlign::End` (right-side) | `src/toolbar_dropdowns.rs` |
| Hover Dropdown Timing | `HOVER_CLOSE_DELAY_MS = 160`, `DROPDOWN_GAP_Y = 4.0`, `DROPDOWN_EDGE_PAD = 12`, `DROPDOWN_BOTTOM_PAD = 16` | `src/toolbar_dropdowns.rs` |
| Tooltip Mechanism | Widespread native `widget.set_tooltip_text(...)` across `src/ui/` (e.g., `songs_dialog.rs`, `routines.rs`), inheriting GTK4's non-configurable fixed hover timeout | `src/ui/` |
| Vertical Hierarchy Preference | Player / transport controls above live **Tabs** (**Tab Timeline**), **Playback Timeline** with **Scene** spans and **Loops** | `GLOSSARY.md` |

Key cross-cutting takeaways:
1. **Borrow GNOME/GTK4's structural hygiene** (borderless flat toolbar buttons, light-dismiss `GtkPopover`/`Esc`, `AdwBreakpoint`-style responsive collapse in `sp` units), **not** its verbose prose or mandatory instant hover tooltips.
2. **Use icon-only controls selectively**: universal transport/media/audio metaphors can stay icon-only, while domain-specific Fretline concepts (**Preset Set**, **Recall Buffer**, **Mastery State**, **Speed Ramp**) need either a 1–2 word label or a strongly distinct silhouette + learnable first-contact help.
3. **GTK4 cannot slow down native tooltips**: `GtkSettings:gtk-tooltip-timeout` is deprecated and ignored. Achieving a calm ~5 s hover-help delay or on-demand mini-tutorial requires replacing `set_tooltip_text` on calm surfaces with a custom `GtkEventControllerMotion` + `g_timeout_add` + `GtkPopover` (or a toggleable **Info View / Quick Help** mode modeled on Ableton Live and Logic Pro).
4. **Harden hover dropdowns against the Steering Law**: `HOVER_CLOSE_DELAY_MS = 160` helps, and pairing it with a diagonal "safe triangle" grace zone plus pinning high-frequency actions right under the trigger button minimizes Fitts's law travel time and accidental dismissal.

---

## 1. GNOME HIG (GTK4) vs. DAW / Pro-Audio / Hardware-Pedal UI Patterns

| Paradigm | Core Strengths | Weaknesses for a Practice Studio | Primary Source |
| :--- | :--- | :--- | :--- |
| **GNOME HIG (GTK4 / Libadwaita)** | Flat, borderless header bar controls; clean progressive disclosure via light-dismiss `GtkPopover` (`Esc` closes, generally under 1/3 of parent window); adaptive `AdwBreakpoint` + `AdwToolbarView` using scalable pixels (`sp`). | Assumes office/utility pacing; encourages mandatory tooltips on every header-bar control; avoids high-density live instrument telemetry (meters, waveforms, synced bars). | [GNOME HIG — Header Bars](https://developer.gnome.org/hig/patterns/containers/header-bars.html) · [Popovers](https://developer.gnome.org/hig/patterns/containers/popovers.html) · [Tooltips](https://developer.gnome.org/hig/patterns/feedback/tooltips.html) · [Libadwaita `AdwBreakpoint`](https://gnome.pages.gitlab.gnome.org/libadwaita/doc/main/class.Breakpoint.html) · [Libadwaita `AdwToolbarView`](https://gnome.pages.gitlab.gnome.org/libadwaita/doc/main/class.ToolbarView.html) |
| **Ableton Live** | Single-window flat geometry; zero skeuomorphism; **Info View** (`?`) shows name + function + tips for whatever control is under the pointer without cluttering the main canvas with floating popups. | Info View occupies a permanent corner dock when enabled; dense parameter grids assume keyboard + wide monitor familiarity. | [Ableton Live Manual — Info View](https://www.ableton.com/en/live-manual/12/first-steps/#info-view) |
| **Logic Pro** | **Quick Help** (`?` button or `Cmd+/`) switches cleanly between three user-chosen modes: *Inspector Pane*, *Floating Window*, or *Bubbles at Pointer Location*. Clean Control Bar transport cluster at top. | Multi-pane Inspector/Browser hierarchy is far heavier than a compact `520px` practice window. | [Apple Support — Logic Pro Quick Help](https://support.apple.com/guide/logicpro/use-quick-help-lgcp1f8c7d3c/mac) |
| **Guitar Pro 8** | Docked **Editing Palette** groups notation/effect icons by category; **Command Palette** (`Ctrl+E` / `Cmd+E`) lets power users trigger any action or toggle by typing without memorizing icon grids or opening nested menus. | Desktop notation workstation chrome assumes long seated editing sessions rather than instrument-in-lap practice. | [Guitar Pro 8 — Command Palette](https://support.guitar-pro.com/hc/en-us/articles/4418120713745-The-Command-Palette) · [Editing Palette](https://www.guitar-pro.com/) |
| **BIAS FX 2 Desktop** | Hardware-inspired **Scene Mode** (4 switchable rig states per **Preset**); clean horizontal top bar for global utilities (preset, tuner, looper, settings); drag-and-drop signal chain. | Skeuomorphic pedal graphics consume huge vertical height and hurt narrow-window legibility when paired with live **Tabs**. | [Positive Grid — Scene Mode](https://help.positivegrid.com/hc/en-us/articles/360039405871-What-is-Scene-Mode-) · [Signal Path](https://help.positivegrid.com/hc/en-us/articles/360039405431-Managing-the-Signal-Path) |
| **Moises** | Radical simplicity for musicians practicing *away from the mouse*: high-contrast section chips (`Intro`, `Verse`, `Chorus`), isolated stem sliders, tempo/key pills, and one-tap **Loop** activation. | Hides power-user editing and routing capabilities; minimal keyboard-first desktop ergonomics. | [Moises Help Center](https://help.moises.ai/) |
| **Studio Hardware / Pedalboards** | Instantaneous legibility of **state** (lit/unlit LED, bold numeric BPM/scene index, distinct physical silhouettes), zero modal popups, muscle-memory spatial stability (controls never jump). | Fixed hardware surface cannot paginate or hide secondary tools—must show everything or bury functions behind cryptic long-press chords. | Cross-referenced with [BIAS FX 2 Scene Mode](https://help.positivegrid.com/hc/en-us/articles/360039405871-What-is-Scene-Mode-) & WCAG 2.2 legibility baselines below. |

**Synthesis for Fretline**: Keep GNOME/GTK4's flat container geometry, light-dismiss popovers, and breakpoint collapsing; keep BIAS FX 2 / pedalboard's high-contrast active state signaling (`Scene 1–4`, recording LED, **Loop** active ring); keep Ableton/Logic's **on-demand contextual help** so practice surfaces stay visually quiet; and consider Guitar Pro 8's **Command Palette** (`Ctrl+K`/`Ctrl+E`) as an ultra-compact escape hatch for power actions that would otherwise crowd the toolbar.

---

## 2. Minimalist Icon-Driven Controls & Silhouette Iconography

### What Primary Research Shows

* **Empirical Icon vs. Label Study (Wiedenbeck, 1999)**: In a controlled study of novice learning and retention comparing *text-only*, *icon-only*, and *icon+label* interfaces (*Behaviour & Information Technology*, 18(2), 68–82), icon-only controls produced slower initial learning and more errors than labeled or redundant icon+label controls; combining icons with short labels delivered the strongest initial comprehension while supporting eventual icon recognition. ([Taylor & Francis — Wiedenbeck 1999](https://www.tandfonline.com/doi/abs/10.1080/014492999119129))
* **Nielsen Norman Group (Icon Usability)**: NN/g emphasizes that *universal icons are rare* (only a handful such as play/pause, search, home, print, and close are reliably recognized without text). Most domain-specific icons are ambiguous across users and force "hunt-and-peck" hovering, which raises interaction cost. ([NN/g — Icon Usability](https://www.nngroup.com/articles/icon-usability/))
* **Design-System Copy Caps**:
  * **Carbon Design System**: Icon-only buttons are allowed when the icon is universally clear and **must** carry a tooltip with a **1–2 word** description in sentence case. ([Carbon — Tooltip Usage](https://carbondesignsystem.com/components/tooltip/usage/))
  * **Microsoft Fluent / Windows Apps**: Label most controls inline; reserve tooltips for unlabeled icon-only toolbar controls. Never repeat an already visible label verbatim in a tooltip. ([Microsoft Learn — Tooltips](https://learn.microsoft.com/en-us/windows/apps/design/controls/tooltips))
  * **GNOME HIG**: Header bar controls should be concise and minimal so windows shrink gracefully; button labels use short header-capitalized verbs/nouns without trailing prose. ([GNOME HIG — Writing Style](https://developer.gnome.org/hig/guidelines/writing.html))
  * **Apple HIG**: Prefer crisp, consistent vector silhouettes (SF Symbols paradigm) with uniform stroke weight, pairing short 1–2 word labels whenever ambiguity could slow action. ([Apple HIG — Buttons](https://developer.apple.com/design/human-interface-guidelines/buttons) · [SF Symbols](https://developer.apple.com/design/human-interface-guidelines/sf-symbols))

### Practical Decision Rule for Fretline

| Control Category | Examples in Fretline | Recommended Representation | Word / Char Budget |
| :--- | :--- | :--- | :--- |
| **Universal media / utility glyphs** | Play/Pause, Prev/Next, Stop, Close (`×`), Search, Add (`+`), Settings gear, Loop arrows | **Icon-only** (strong silhouette, `>= 16px` glyph inside `>= 28–36px` hit box) | `0` visible words; `1–2` words in delayed help/accessible label |
| **Numeric / live readout pills** | Speed (`100%`), **Transpose** (`+0`), Tempo (`120`), **Scene** (`1–4`), **Instrument** Mix | **Icon (optional) + compact value** | `2–5` chars (e.g., `100%`, `-2 st`, `S2`) |
| **Domain-specific studio actions** | **Recall Buffer**, **Preset Set**, **Speed Ramp**, **Practice Routine**, **Mastery State**, **Re-Tuning** | **Distinct silhouette + 1-word label** at `>= DEFAULT_CARD_W`, collapsing to **silhouette-only** below narrow breakpoint (`~600px`) | `1` word (`~4–9` chars; hard cap `2` words / `14` chars) |
| **Secondary / destructive / config actions** | Export FLAC, Copy Preset Set, Unlink Song, Delete Take | Inside popover/menu with **verb + object** short label | `2–3` words; never full-sentence buttons |

**Silhouette Design Checklist**:
* Test every custom SVG icon at `16×16px` filled in solid monochrome (squint test): if two icons read as similar squares/circles (e.g., `Practice` vs. `PracticeHub` vs. `Playlist`), redesign the outer contour before shipping.
* Prefer **filled active / outline inactive** state pairing (Material Design 3 toggle pattern) so a guitarist glancing from arm's length immediately reads *engaged* vs. *bypassed* without reading text. ([Material Design 3 — Icon Buttons](https://m3.material.io/components/icon-buttons/overview))

---

## 3. Fitts's Law & Spatial-Locality Dropdown / Popover Ergonomics

### Primary HCI Laws

* **Fitts's Law (Fitts, 1954; MacKenzie, 1992)**: Acquisition time scales logarithmically with movement distance $D$ and inversely with target width $W$: $MT = a + b \log_2(1 + D/W)$. Minimizing distance from the trigger button to the **most frequent control inside a dropdown** and widening clickable rows (full-row hit targets rather than tiny icon badges) directly reduces acquisition time.
* **Accot–Zhai Steering Law (Accot & Zhai, CHI '97)**: Moving a pointer along a constrained 2D corridor—such as moving from a toolbar pill straight down or diagonally into a dropdown or submenu—follows $MT = a + b \int_C \frac{ds}{W(s)}$. Narrow gaps or rigid hover bounds force slow, cautious steering and cause accidental collapses. ([Accot & Zhai — CHI '97](https://en.wikipedia.org/wiki/Steering_law))
* **Safe Triangle / Grace Polygon**: Popularized for mega-menus (dating back to Bruce Tognazzini's early Macintosh interface work and later documented by Ben Kamens for Amazon), an invisible triangular safe zone anchored between the cursor's exit point and the opposite corners of the open popover allows diagonal pointer travel without prematurely closing the menu. ([Interface Lineage — Safe Triangle](https://interfacelineage.com/))

### Concrete Mitigations for Fretline's Floating Dropdowns

Fretline's `src/toolbar_dropdowns.rs` already gets two key things right:
* **Edge alignment** (`DropdownAlign::Start` for left-side triggers, `DropdownAlign::End` for right-side triggers) keeps the popover anchored directly beneath the trigger—minimizing $D$ and avoiding cross-screen cursor travel.
* **Small vertical gap** (`DROPDOWN_GAP_Y = 4.0`) + **`HOVER_CLOSE_DELAY_MS = 160`** softens transient pointer exits.

To eliminate remaining hover-and-click friction:
1. **Top-load high-frequency actions**: Inside every dropdown, place the primary toggle / #1 action in the **top row immediately under the trigger edge** (`0–44px` from anchor bottom). Reserve the bottom of the popover for infrequent settings and destructive actions (putting destructive buttons farthest from the trigger doubles as accidental-click protection).
2. **Eliminate the hover gap logically**: Bridge the `4px` `DROPDOWN_GAP_Y` visually with a transparent hit-bridge (or treat pointer coordinates inside the trigger–dropdown bounding bridge as "inside") so moving straight down never starts the close timer.
3. **Add a diagonal safe triangle** on hover-open transitions: if the pointer leaves the trigger moving *toward* the dropdown box (or moves diagonally toward a neighboring row inside a stacked menu), keep the current dropdown open until either the timeout expires or velocity stops pointing at the dropdown.
4. **Distinguish hover-peek from click-lock**: Hovering may preview a dropdown, but **any click inside (or clicking the trigger while hovered) locks it open** until explicit outside-click or `Esc`—preventing the worst failure mode where a user moves slightly off a slider handle and loses the popover mid-adjustment. (Fretline's `focus_protected` flag already points in this direction for `Transpose`, `Edit`, and `Looper`.)
5. **Respect WCAG 2.2 SC 1.4.13 (Content on Hover or Focus)**: Any hover-revealed popover/tooltip must be **Dismissable** (`Esc`), **Hoverable** (pointer can move onto it without it closing), and **Persistent** (stays visible while hovered or focused). ([W3C — WCAG 2.2 SC 1.4.13](https://www.w3.org/WAI/WCAG22/Understanding/content-on-hover-or-focus.html))

---

## 4. Tooltip & Progressive-Disclosure Help Ergonomics

### Standard Platform Tooltip Timings (Primary Comparison)

| Platform / System | Default Initial Hover Delay | Consecutive / Reshow Delay | Configurable? | Primary Source |
| :--- | :--- | :--- | :--- | :--- |
| **GTK 4 (`GtkTooltip`)** | ~`500 ms` (hardcoded) | ~`60 ms` (browse mode) | **No.** `GtkSettings:gtk-tooltip-timeout` is **deprecated and ignored**. | [GTK 4 Docs — `GtkSettings`](https://docs.gtk.org/gtk4/property.Settings.gtk-tooltip-timeout.html) |
| **Microsoft Win32 / WinForms** | `500 ms` (`TTDT_INITIAL` / `AutomaticDelay`) | `100 ms` (`AutomaticDelay / 5`; auto-pop `5000 ms`) | Yes (`InitialDelay`, `ReshowDelay`, `AutoPopDelay`). | [Microsoft Learn — `ToolTip.InitialDelay`](https://learn.microsoft.com/en-us/dotnet/api/system.windows.forms.tooltip.initialdelay) |
| **macOS AppKit** | `1000–2000 ms` (`NSInitialToolTipDelay`, varies by OS version) | Short browse reshow | Yes (user `defaults write -g NSInitialToolTipDelay -int <ms>`). | [Apple AppKit / macOS `NSInitialToolTipDelay` reference] |
| **Carbon Design System** | `~300 ms` hover enter | `0 ms` within same group; `~500 ms` exit grace | Yes (React/component props); keyboard focus is **immediate (`0 ms`)**. | [Carbon Design System — Tooltip](https://carbondesignsystem.com/components/tooltip/usage/) |
| **Ableton Live** | Instant in **Info View** (`?` toggled) | Instant | User toggles Info View on/off globally (`?`). | [Ableton Live Manual — Info View](https://www.ableton.com/en/live-manual/12/first-steps/#info-view) |
| **Logic Pro** | Instant when **Quick Help** (`?` / `Cmd+/`) is active | Instant | User chooses Inspector, Floating Window, or Pointer Bubble. | [Apple Support — Logic Pro Quick Help](https://support.apple.com/guide/logicpro/use-quick-help-lgcp1f8c7d3c/mac) |

### Why Instant (`500 ms`) Tooltips Feel Noisy—and Why Pure `5 s` Dwell Alone Isn't Enough

* **At `300–500 ms`**, pausing to listen to a bar or aim at a tiny knob fires floating yellow/dark bubbles right over the **Tab Timeline** or adjacent controls.
* **At `5000 ms` (5 s)**, visual noise drops to near zero for returning players, **but** a pure 5-second hover delay breaks discoverability for new controls and feels broken if a user is actively looking for help ("nothing happened, so it has no tooltip").
* **Contextual rich help (ToolClips research — Grossman & Fitzmaurice, CHI '10)**: Short, contextual micro-explanations/clips attached to controls substantially outperformed static text-only tooltips for learning complex software features—*when explicitly summoned or gated to avoid distraction*. ([Grossman & Fitzmaurice — ToolClips, CHI '10](https://www.tovigrossman.com/papers/toolclips-chi-2010))
* **Progressive Disclosure (NN/g)**: Show the primary action layer by default; defer explanations, shortcuts, and mini-tutorials to a secondary on-demand layer. Never hide *essential* error or format rules exclusively inside tooltips. ([NN/g — Progressive Disclosure](https://www.nngroup.com/articles/progressive-disclosure/) · [NN/g — Tooltip Guidelines](https://www.nngroup.com/articles/tooltip-guidelines/))

### Recommended Two-Tier Help Architecture for Fretline

Because GTK4 ignores `gtk-tooltip-timeout`, replace noisy `set_tooltip_text` calls on calm practice surfaces with a **custom GTK4 help controller** (`GtkEventControllerMotion` + `g_timeout_add` + lightweight `GtkPopover`):

1. **Tier 1 — Calm Delayed Micro-Label (`2.5–5.0 s` dwell, configurable)**:
   * Default quiet dwell (e.g., `~5 s` in **Calm Practice** mode, or `1.5–2 s` in standard mode).
   * Shows only **Name + Shortcut** (e.g., `Transpose  ·  [ / ]`), never a paragraph.
   * **Keyboard focus exception**: Keep accessibility/screen-reader labels populated via `accessible_label` and allow immediate display on keyboard focus or `Shift+F1`.
2. **Tier 2 — On-Demand Help Mode (`?` button or `F1` / `Ctrl+?`) + Mini-Tutorials**:
   * Modeled on Ableton's **Info View** / Logic Pro's **Quick Help**: toggling `?` turns every hover into an **instant** help card (0–150 ms) with a 1–2 sentence explanation, keybinding, and optional `"Show me"` / mini-loop diagram.
   * Pressing `?` again (or `Esc`) returns to completely silent tooltips.
   * Result: **zero accidental popup noise** during playing, **instant rich discoverability** the moment the user asks for help.

---

## 5. Arm's-Length Legibility & Narrow / Tiled-Window Density

Musicians read a practice app from **~70–120 cm (2.3–4 ft)** with both hands occupied on a guitar or bass—farther than typical `45–60 cm` desk reading—and often **tiled half-screen** beside a browser or BIAS FX 2 (`MIN_CARD_W = 520px`).

### Concrete Quantitative Baselines

| Metric | Standard Minimum | Recommended for Arm's-Length Practice | Primary Source |
| :--- | :--- | :--- | :--- |
| **Normal text contrast** | `4.5:1` (WCAG 2.2 AA SC 1.4.3) | `>= 7:1` for primary active labels & playhead readouts | [W3C — WCAG 2.2 SC 1.4.3](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html) |
| **Large text / bold UI glyphs** | `3:1` (>= 18pt or 14pt bold) | `>= 4.5:1` for **Scene** digits, **Transpose**, BPM, loop bar numbers | [W3C — WCAG 2.2 SC 1.4.3](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html) |
| **Pointer hit target** | `24×24 CSS px` (or 24px spacing circle, WCAG 2.2 SC 2.5.8) | `32–40px` toolbar pills; `44×44` equivalent for primary Play/Loop/Scene controls (Apple HIG target) | [W3C — WCAG 2.2 SC 2.5.8](https://www.w3.org/WAI/WCAG22/Understanding/target-size-minimum.html) · [Apple HIG — Buttons](https://developer.apple.com/design/human-interface-guidelines/buttons) |
| **Numeric stability** | Proportional digits jitter horizontally | Always use `font-variant-numeric: tabular-nums` (or monospace) on clocks, BPM, speed `%`, bar counters | General typography / DAW transport best practice |
| **Responsive breakpoints** | Material 3: Compact `< 600dp`, Medium `600–839dp`, Expanded `840–1199dp` | Align Fretline breakpoints with `MIN_CARD_W = 520px` and `DEFAULT_CARD_W = 1040px`: **Compact (`520–679px`)**, **Medium (`680–959px`)**, **Expanded (`>= 960px`)** | [Material Design 3 — Window Size Classes](https://m3.material.io/foundations/layout/applying-layout/window-size-classes) · [Libadwaita `AdwBreakpoint`](https://gnome.pages.gitlab.gnome.org/libadwaita/doc/main/class.Breakpoint.html) |

### Progressive Collapse Strategy (Never Clip or Wrap Erratically)

1. **Tier 1 (Always visible at `520px`)**: Play/Pause, compact **Playback Timeline**, active **Scene** badge, **Loop** toggle, **Speed `%`**, and the **Tab Timeline** below (Player-above-Tabs hierarchy stays unbroken).
2. **Tier 2 (Compact icons at `520–679px`, icon + 1-word label at `>= 680px`)**: `Sound`, `Transpose`, `BiasSound`, `Metronome`, `Tuner`, `Recall`.
3. **Tier 3 (Visible pills at `>= 840px`, folded into single `•••` overflow popover below)**: Secondary management (`Edit`, catalog/admin tools, **PracticeHub** deep views, `?` Help toggle if narrow).
4. **Never drop into a 2-line wrapping toolbar** unless explicitly designed as a secondary drawer: vertical pixels in a `420px`–tall window (`MIN_CARD_H`) belong to the **Tab Timeline**.

---

## 6. Three Viable Visual / UX Directions to Prototype for Fretline

Each direction below preserves Fretline's **Player-above-Tabs** layout, floating dropdown alignment rules (`Start` / `End`), and `520px–1040px` tiled-window flexibility, while representing a genuinely distinct design philosophy worth A/B prototyping.

### Direction A — *Silent Studio Strip* (Ultra-Minimalist Icon-Driven DAW)
* **Inspiration**: Ableton Live flat chrome + Moises minimalism + GNOME flat header buttons.
* **Layout & Chrome**: Single ultra-slim top transport/tool strip (`~36–40px` height) with monochrome silhouette icons and compact numeric pills (`100%`, `+0`, `S1–S4`); hairline **Playback Timeline** directly beneath; **Tab Timeline** gets maximum vertical real estate (`> 75%` of window height).
* **Help Model**: Custom `5 s` quiet hover dwell (Name + Shortcut only) + a subtle `?` icon toggling an Ableton-style **Info Bar** strip on demand.
* **Dropdown Ergonomics**: Compact, borderless dark popovers with primary toggle pinned directly under trigger edge and safe-triangle hover bridge.
* **Strengths**: Maximum tab space at `MIN_CARD_W = 520px`; zero visual fatigue during long practice sessions; cleanest fit with the minimalist icon-only preference.
* **Trade-offs**: Steepest first-hour learning curve for Fretline-specific icons (**Recall Buffer**, **Preset Set**, **Speed Ramp**) unless silhouette design is exceptionally clear and `?` help is easy to discover.

### Direction B — *Hardware Deck* (High-Contrast Stage / Pedalboard Clarity)
* **Inspiration**: Studio hardware interfaces + BIAS FX 2 **Scene Mode** + WCAG AAA arm's-length legibility.
* **Layout & Chrome**: Slightly taller, high-contrast transport/deck header (`~48–56px`) with unmistakable tactile **active state** styling (bright accent rings/fills on active **Scene** `1–4`, **Loop**, **Count-In**, **Recall**), larger tabular-nums readouts (`BPM`, bar:beat, `%`), and generous `36–40px` hit targets. **Tab Timeline** sits cleanly underneath in a dark high-contrast frame.
* **Help Model**: Fewer ambiguous icons (short 1-word micro-labels integrated below/beside key glyphs at `>= 680px`, collapsing to icon+active-dot at `520px`); delayed `~3–5 s` tooltips plus inline keyboard-shortcut hints inside popovers.
* **Dropdown Ergonomics**: Click-first/click-locked popovers with large rows (`36px+` tall) designed for quick glances with a guitar strapped on—less reliance on delicate hover steering.
* **Strengths**: Best arm's-length legibility and active-state certainty while playing; lowest error rate for **Scene** / **Loop** switching; naturally feels like real guitar/bass gear.
* **Trade-offs**: Gives up ~12–16px of vertical height to the deck header; slightly more visual weight than a pure minimalist strip.

### Direction C — *Command-First Adaptive Shell* (GNOME HIG Hygiene + Power-User Palette)
* **Inspiration**: Modern Libadwaita (`AdwToolbarView` + `AdwBreakpoint`) + Guitar Pro 8 **Command Palette** (`Ctrl+E` / `Ctrl+K`) + Logic Pro **Quick Help**.
* **Layout & Chrome**: Radical toolbar restraint—only the 4–5 highest-frequency live controls stay visible in the Player strip (Play/Pause, **Playback Timeline**, **Scene**, **Loop**, Speed). Secondary tools (`Edit`, `Tuner`, `Re-Tuning`, **Practice Routine** manager, **Lick Library** actions) live behind **one crisp icon+dropdown cluster** *and* an instant fuzzy **Command Palette** (`Ctrl+K`) that doubles as both launcher and inline help (`Transpose +2`, `Open Tuner`, `Toggle Count-In`).
* **Help Model**: Logic-style toggleable **Quick Help** (`?`) + `5 s` quiet hover fallback; every row in the Command Palette shows its action name, current state, and keybinding.
* **Dropdown Ergonomics**: Tiny, flat popover count drastically lowers Steering Law errors and removes toolbar crowding entirely at `520px`.
* **Strengths**: Easiest path to keeping `520px` spotless as features grow (**Licks**, **Routines**, **Repertoire**, **Speed Ramp**); scales effortlessly for keyboard-first power users without adding permanent buttons.
* **Trade-offs**: Hides less-frequent features one layer deeper; requires a crisp keyboard shortcut mental model (mouse-only users may miss hidden tools unless the `•••` / **Command Palette** trigger is clearly discoverable).

### Side-by-Side Comparison

| Criterion | A: Silent Studio Strip | B: Hardware Deck | C: Command-First Adaptive |
| :--- | :--- | :--- | :--- |
| Vertical space for **Tab Timeline** | **Highest** (`~36–40px` bar) | Moderate (`~48–56px` bar) | **Highest** (`~38–42px` bar) |
| Arm's-length legibility (1 m+) | Moderate | **Highest** | High (fewer elements to scan) |
| `520px` tiled-window fit | High (icon-only risk) | Moderate (tight with labels) | **Highest** (progressive collapse) |
| First-contact discoverability | Low–Moderate (needs `?` help) | **Highest** | Moderate (palette + `•••`) |
| Alignment with minimalist icon-only preference | **Strongest** | Moderate (hybrid pills) | **Strong** |
| Engineering / prototype cost in GTK4 | Low | Low–Moderate | Moderate (needs fuzzy palette) |

**Suggested prototyping path**: Build lightweight side-by-side HTML/CSS or GTK4 throwaway prototypes of **A** and **B** (plus the `Ctrl+K` overlay idea from **C** layered onto whichever base wins) at *both* `520×420` (minimum tiled) and `1040×680` (default), then evaluate from ~1 meter away while holding an instrument.

---

## Primary Sources Index

* GNOME Human Interface Guidelines: [Header Bars](https://developer.gnome.org/hig/patterns/containers/header-bars.html), [Popovers](https://developer.gnome.org/hig/patterns/containers/popovers.html), [Tooltips](https://developer.gnome.org/hig/patterns/feedback/tooltips.html), [Writing Style](https://developer.gnome.org/hig/guidelines/writing.html)
* GTK 4 & Libadwaita API Docs: [`GtkSettings:gtk-tooltip-timeout`](https://docs.gtk.org/gtk4/property.Settings.gtk-tooltip-timeout.html), [`AdwBreakpoint`](https://gnome.pages.gitlab.gnome.org/libadwaita/doc/main/class.Breakpoint.html), [`AdwToolbarView`](https://gnome.pages.gitlab.gnome.org/libadwaita/doc/main/class.ToolbarView.html)
* Apple HIG: [Buttons](https://developer.apple.com/design/human-interface-guidelines/buttons), [Labels](https://developer.apple.com/design/human-interface-guidelines/labels), [Popovers](https://developer.apple.com/design/human-interface-guidelines/popovers), [SF Symbols](https://developer.apple.com/design/human-interface-guidelines/sf-symbols)
* Microsoft Learn: [Tooltips Guidance](https://learn.microsoft.com/en-us/windows/apps/design/controls/tooltips), [`ToolTip.InitialDelay`](https://learn.microsoft.com/en-us/dotnet/api/system.windows.forms.tooltip.initialdelay)
* IBM Carbon Design System: [Tooltip Usage](https://carbondesignsystem.com/components/tooltip/usage/)
* Google Material Design 3: [Icon Buttons](https://m3.material.io/components/icon-buttons/overview), [Tooltips](https://m3.material.io/components/tooltips/overview), [Window Size Classes](https://m3.material.io/foundations/layout/applying-layout/window-size-classes)
* W3C WCAG 2.2: [SC 1.4.3 Contrast (Minimum)](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html), [SC 1.4.13 Content on Hover or Focus](https://www.w3.org/WAI/WCAG22/Understanding/content-on-hover-or-focus.html), [SC 2.5.8 Target Size (Minimum)](https://www.w3.org/WAI/WCAG22/Understanding/target-size-minimum.html)
* HCI Research & Usability: [Wiedenbeck (1999) — *Icons and Labels*](https://www.tandfonline.com/doi/abs/10.1080/014492999119129), [Accot & Zhai (CHI '97) — *Steering Law*](https://en.wikipedia.org/wiki/Steering_law), [Grossman & Fitzmaurice (CHI '10) — *ToolClips*](https://www.tovigrossman.com/papers/toolclips-chi-2010), [NN/g — Icon Usability](https://www.nngroup.com/articles/icon-usability/), [NN/g — Tooltip Guidelines](https://www.nngroup.com/articles/tooltip-guidelines/), [NN/g — Progressive Disclosure](https://www.nngroup.com/articles/progressive-disclosure/), [Safe Triangle Lineage](https://interfacelineage.com/)
* Pro-Audio & Practice App Manuals: [Ableton Live — Info View](https://www.ableton.com/en/live-manual/12/first-steps/#info-view), [Logic Pro — Quick Help](https://support.apple.com/guide/logicpro/use-quick-help-lgcp1f8c7d3c/mac), [Guitar Pro 8 — Command Palette](https://support.guitar-pro.com/hc/en-us/articles/4418120713745-The-Command-Palette), [BIAS FX 2 — Scene Mode](https://help.positivegrid.com/hc/en-us/articles/360039405871-What-is-Scene-Mode-), [BIAS FX 2 — Signal Path](https://help.positivegrid.com/hc/en-us/articles/360039405431-Managing-the-Signal-Path), [Moises Help Center](https://help.moises.ai/)
