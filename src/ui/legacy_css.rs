pub(super) const LEGACY_APP_CSS: &str = r#"
window { background: #191919; color: #efefef; border: 0; border-radius: 0; }
label { font: 14px sans-serif; }
button { background: transparent; color: #cfcfcf; box-shadow: none; border: 0; padding: 0; min-width: 24px; min-height: 24px; }
.play-btn.playing { background: #ea9e24; color: #141414; }
.seg-group { background: #161616; border-radius: 8px; padding: 2px; }
.seg-btn { background: transparent; color: #b0b0b0; border-radius: 6px; font-size: 12px; font-weight: bold; min-height: 26px; padding: 0 10px; }
.seg-btn:hover { color: #efefef; background: #2a2a2a; }
.seg-btn:disabled { color: #555555; }
.seg-btn.seg-on { background: #ea9e24; color: #141414; }
.auto-btn.auto-unlinked { opacity: 0.45; }
.song-btn.songs-open { background: #262626; border-color: #ea9e24; color: #ea9e24; }
.song-row-title { font: 600 12px sans-serif; color: #efefef; }
.song-row-dur { font: 600 11px monospace; color: #888888; }
.song-pill { font: 700 10px sans-serif; border-radius: 4px; padding: 1px 5px; background: #2d2d2d; color: #b0b0b0; }
.song-pill-warn { background: rgba(234, 158, 36, 0.18); color: #f6b84a; }
.pset-err-lbl { font: 600 11px sans-serif; color: #f08a86; }
.preset-hint { font: 10px sans-serif; color: #9a9a9a; }
.tcode { font: 600 11px monospace; color: #888888; }
.vol-box.vol-muted .vol-scale highlight { background: #555555; }
.auto-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 6px; min-width: 28px; min-height: 28px; padding: 0; }
.auto-btn:hover { background: #383838; color: #efefef; }
.auto-btn:disabled { opacity: 0.38; }
.auto-btn.auto-on { background: #ea9e24; color: #141414; }
.auto-btn.auto-on:hover { background: #f0ab3a; color: #141414; }
.vol-scale { padding: 0; margin: 0; min-height: 16px; border: none; outline: none; }
.vol-scale contents { padding: 0; margin: 0; border: none; }
.vol-scale trough { background: #161616; border: none; outline: none; box-shadow: none; border-radius: 2px; min-height: 4px; margin: 0; }
.vol-scale highlight { background: #ea9e24; border: none; box-shadow: none; border-radius: 2px; min-height: 4px; }
.vol-scale slider { background: #b0b0b0; border: none; outline: none; box-shadow: none; border-radius: 50%; min-width: 10px; min-height: 10px; margin: -3px 0; }
.vol-scale slider:hover { background: #dcdcdc; }
.edit-btn.edit-on { background: #ea9e24; color: #141414; }
.edit-btn.edit-on:hover { background: #f0ab3a; color: #141414; }
.edit-hdr { font: 700 10px sans-serif; color: #6e6e6e; }
.edit-time { background: #222222; color: #efefef; border: 1px solid #363636; border-radius: 6px; font: 600 12px monospace; min-height: 24px; min-width: 58px; padding: 0 4px; caret-color: #ea9e24; outline: none; box-shadow: none; }
.edit-time:focus-within { border-color: #ea9e24; outline: none; box-shadow: none; }
.edit-time > text { outline: none; }
.edit-time > text > selection, .edit-time selection { background-color: #ea9e24; color: #141414; }
.edit-del { background: transparent; color: #888888; border-radius: 6px; font-size: 13px; font-weight: bold; min-width: 22px; min-height: 24px; padding: 0; }
.edit-del:hover { background: rgba(235, 87, 82, 0.22); color: #eb5752; }
.edit-empty { font: 12px sans-serif; color: #6e6e6e; padding: 6px 0; }
.edit-scroll scrollbar, .edit-scroll scrollbar.overlay-indicator, .edit-scroll scrollbar.overlay-indicator.hovering, .edit-scroll scrollbar.overlay-indicator.dragging { background: transparent; border: none; box-shadow: none; margin: 0; padding: 0; transition: none; }
.edit-scroll scrollbar trough { background: transparent; border: none; box-shadow: none; margin: 0; padding: 0; min-width: 6px; }
.edit-scroll scrollbar slider, .edit-scroll scrollbar.hovering slider, .edit-scroll scrollbar.dragging slider { background: #484848; border: none; box-shadow: none; border-radius: 99px; min-width: 4px; min-height: 24px; margin: 2px 1px; transition: none; }
.edit-scroll scrollbar slider:hover { background: #707070; }
.edit-scroll scrollbar slider:active { background: #ea9e24; }
.edit-scroll overshoot, .edit-scroll undershoot { background: none; border: none; box-shadow: none; }
.loop-btn.loop-on { background: #ea9e24; color: #141414; }
.loop-btn.loop-on:hover { background: #f0ab3a; color: #141414; }
.loop-hdr { font: 700 10px sans-serif; color: #888888; letter-spacing: 0.6px; }
.count-in-badge.count-in-preroll { background: rgba(234, 158, 36, 0.25); color: #f6b84a; }
.loop-ab-lbl { font: 700 10px sans-serif; color: #888888; }
.loop-nudge { background: #2c2c2c; color: #b0b0b0; border-radius: 4px; font-size: 13px; font-weight: bold; min-width: 18px; min-height: 18px; padding: 0; }
.loop-nudge:hover { background: #383838; color: #efefef; }
.loop-nudge:disabled { background: #222222; color: #505050; }
.loop-scene-dot { border-radius: 3px; font: 700 9px sans-serif; min-width: 14px; min-height: 14px; padding: 0 2px; }
.loop-scene-dot.sc-on-1 { background: #eb9e24; color: #141414; }
.loop-scene-dot.sc-on-2 { background: #e07557; color: #141414; }
.loop-scene-dot.sc-on-3 { background: #5cbdb8; color: #141414; }
.loop-scene-dot.sc-on-4 { background: #eb5752; color: #141414; }
.loop-scene-dot.sc-on-5 { background: #94c752; color: #141414; }
.loop-scene-dot.sc-on-6 { background: #5c94f0; color: #141414; }
.loop-scene-dot.sc-on-7 { background: #b87aeb; color: #141414; }
.loop-scene-dot.sc-on-8 { background: #f0cc42; color: #141414; }
.loop-scene-dot.sc-on-9 { background: #eb70b3; color: #141414; }
.loop-scene-dot.sc-on-10 { background: #47d194; color: #141414; }
.loop-scene-dot.sc-on-11 { background: #f58a3d; color: #141414; }
.loop-scene-dot.sc-on-12 { background: #80a8db; color: #141414; }
.loop-scene-dot.sc-on-13 { background: #d6a870; color: #141414; }
.loop-scene-dot.sc-on-14 { background: #8adbdf; color: #141414; }
.loop-scene-dot.sc-on-15 { background: #cc6685; color: #141414; }
.loop-scene-dot.sc-on-16 { background: #a8d694; color: #141414; }
.tabs-btn.tabs-on { background: #ea9e24; color: #141414; }
.tabs-btn.tabs-on:hover { background: #f0ab3a; color: #141414; }
.tab-setup-entry { background: #222222; color: #efefef; border: 1px solid #363636; border-radius: 6px; font: 12px sans-serif; min-height: 26px; padding: 0 8px; caret-color: #ea9e24; outline: none; box-shadow: none; }
.tab-setup-entry:focus-within { border-color: #ea9e24; outline: none; box-shadow: none; }
.tab-setup-entry > text { outline: none; }
.tab-setup-entry > text > selection, .tab-setup-entry selection { background-color: #ea9e24; color: #141414; }
.tab-small-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 6px; font: 600 11px sans-serif; min-height: 26px; padding: 0 8px; }
.tab-small-btn:hover { background: #383838; color: #efefef; }
.tab-small-btn.tab-on { background: #ea9e24; color: #141414; }
.width-preset { background: #262626; color: #b0b0b0; border-radius: 6px; font: 600 11px monospace; min-height: 24px; padding: 0 6px; }
.width-preset:hover { background: #333333; color: #efefef; }
.width-preset.width-preset-on { background: #ea9e24; color: #141414; }
.settings-sep { background: #333333; min-height: 1px; margin: 2px 0; }
.rec-status-lbl { font: 600 11px monospace; color: #a8a8a8; }
.loop-btn.loop-panel-on { background: #ea9e24; color: #141414; }
.loop-btn.loop-panel-on:hover { background: #f0ab3a; color: #141414; }
.tuner-btn.tuner-on { background: #ea9e24; color: #141414; }
.tuner-btn.tuner-on:hover { background: #f0ab3a; color: #141414; }
.sound-row.vol-muted .vol-scale highlight { background: #555555; }
.sound-row.sound-row-disabled .vol-scale highlight { background: #555555; }
.practice-seg-group { background: #181818; border: 1px solid #363636; border-radius: 5px; padding: 1px; }
.practice-seg-btn { background: transparent; color: #888888; border-radius: 4px; padding: 1px 8px; font: 600 10px sans-serif; min-height: 20px; }
.practice-seg-btn:hover { color: #efefef; }
.practice-seg-btn.seg-on { background: #333333; color: #efefef; }
.lick-tab-btn { font: 700 11px sans-serif; min-height: 24px; }
.lick-search { background: #161616; color: #efefef; border: 1px solid #363636; border-radius: 6px; font: 11px sans-serif; min-height: 26px; padding: 0 7px; caret-color: #ea9e24; }
.lick-search:focus-within { border-color: #ea9e24; }
.lick-chip { background: #262626; color: #b0b0b0; border: 1px solid #363636; border-radius: 6px; font: 600 10px sans-serif; min-height: 24px; padding: 0 7px; }
.lick-chip:hover { background: #333333; color: #efefef; }
.lick-chip.lick-chip-on { background: rgba(234, 158, 36, 0.18); border-color: #ea9e24; color: #f6b84a; }
.lick-add-btn { background: #ea9e24; color: #141414; border-radius: 6px; font: 700 14px sans-serif; min-width: 26px; min-height: 26px; padding: 0; }
.lick-add-btn:hover { background: #f6b84a; }
.lick-banner { background: rgba(234, 158, 36, 0.14); border: 1px solid rgba(234, 158, 36, 0.45); border-radius: 6px; padding: 4px 8px; }
.lick-banner-lbl { font: 600 10px sans-serif; color: #f6b84a; }
.lick-banner-btn { background: #ea9e24; color: #141414; border-radius: 5px; font: 700 10px sans-serif; min-height: 22px; padding: 0 8px; }
.lick-row { background: #222222; border: 1px solid #2e2e2e; border-radius: 6px; padding: 6px 8px; }
.lick-row:hover { border-color: #3c3c3c; }
.lick-title-btn { background: transparent; color: #efefef; font: 600 12px sans-serif; padding: 0; min-height: 22px; }
.lick-title-btn:hover { color: #f6b84a; }
.lick-icon-btn { background: #2c2c2c; color: #cfcfcf; border-radius: 5px; font: 700 11px sans-serif; min-width: 24px; min-height: 22px; padding: 0 4px; }
.lick-icon-btn:hover { background: #383838; color: #ffffff; }
.lick-icon-btn:disabled { opacity: 0.35; }
.lick-icon-btn.lick-fav-on { color: #f6b84a; }
.lick-icon-btn.lick-prev-on { background: #ea9e24; color: #141414; }
.lick-del-confirm { background: rgba(235, 87, 82, 0.24); border: 1px solid #eb5752; color: #ffd2d0; border-radius: 5px; font: 700 10px sans-serif; min-height: 22px; padding: 0 6px; }
.lick-meta { padding-left: 1px; }
.lick-badge-missing { background: rgba(235, 87, 82, 0.18); color: #f08a86; border-radius: 4px; font: 700 10px sans-serif; padding: 1px 5px; }
.lick-badge-preset { background: rgba(234, 158, 36, 0.18); color: #f6b84a; border-radius: 4px; font: 700 10px sans-serif; padding: 1px 5px; }
.lick-tag-lbl { font: 600 10px sans-serif; color: #888888; }
.lick-editor { background: #161616; border: 1px solid #2e2e2e; border-radius: 6px; padding: 7px 8px; margin-top: 2px; }
.lick-edit-entry { background: #222222; color: #efefef; border: 1px solid #363636; border-radius: 5px; font: 11px sans-serif; min-height: 24px; padding: 0 6px; caret-color: #ea9e24; }
.lick-edit-entry:focus-within { border-color: #ea9e24; }
.lick-save-btn { background: #ea9e24; color: #141414; border-radius: 6px; font: 700 10px sans-serif; min-height: 24px; padding: 0 10px; }
.lick-empty-box { background: #161616; border: 1px solid #2b2b2b; border-radius: 6px; padding: 18px 12px; }
.lick-empty-lbl { font: 11px sans-serif; color: #888888; padding: 16px 8px; }
.lick-info-strip { background: #161616; border: 1px solid #2b2b2b; border-radius: 8px; min-height: 28px; padding: 3px 10px; }

.sm-btn-primary { background: #ea9e24; border: 1px solid #f6b84a; color: #161006; border-radius: 4px; font: 700 10px sans-serif; min-height: 22px; padding: 2px 7px; }
.sm-btn-primary:hover { background: #f6b84a; }
.sm-btn-primary:disabled { opacity: 0.35; }
.card-click-hdr { background: transparent; color: #efefef; padding: 2px 4px; min-height: 24px; }
.card-click-hdr:hover { background: rgba(255, 255, 255, 0.04); border-radius: 4px; }
.pl-card { background: #242424; border: 1px solid #363636; border-radius: 6px; padding: 5px 7px; }
.pl-card.pl-card-active { background: #241e13; border-color: #ea9e24; }
.pl-chev { font: 10px sans-serif; color: #888888; }
.pl-meta-lbl { font: 600 10px monospace; color: #888888; }
.pl-playing-badge { background: rgba(234, 158, 36, 0.16); border: 1px solid rgba(234, 158, 36, 0.45); color: #f6b84a; border-radius: 4px; font: 700 9px sans-serif; padding: 1px 5px; }
.pl-body { padding: 3px 2px 2px 8px; border-top: 1px solid #2b2b2b; }
.pl-song-row { background: #1e1e1e; border: 1px solid #2b2b2b; border-radius: 4px; padding: 3px 6px; }
.pl-song-row.pl-song-row-active { background: #261f13; border-color: #ea9e24; }
.pl-song-row.pl-song-missing { opacity: 0.6; }
.pl-song-title { font: 600 11px sans-serif; color: #efefef; }
.pl-picker-toggle { background: #2c2c2c; color: #b0b0b0; border: 1px solid #363636; border-radius: 4px; font: 600 10px sans-serif; min-height: 22px; padding: 1px 8px; }
.pl-picker-toggle:hover { background: #383838; color: #efefef; }
.pl-inline-picker { background: #161616; border: 1px solid #2b2b2b; border-radius: 6px; padding: 6px; }
.pl-picker-row { background: transparent; color: #efefef; border-radius: 4px; padding: 3px 6px; min-height: 22px; }
.pl-picker-row:hover { background: #2a2a2a; }
.pl-dup-badge { font: 700 10px monospace; color: #888888; }
.pl-dup-badge-on { font: 700 10px monospace; color: #f6b84a; }
.rep-tab-strip { margin-bottom: 2px; }
.rep-tab-btn { font: 700 11px sans-serif; min-height: 24px; }
.rep-pane { min-width: 0; }
.rep-controls-row { margin-bottom: 2px; }
.rep-chip { background: #262626; color: #b0b0b0; border: 1px solid #363636; border-radius: 5px; font: 600 10px sans-serif; min-height: 22px; padding: 0 6px; }
.rep-chip:hover { background: #333333; color: #efefef; }
.rep-chip.rep-chip-on { background: rgba(234, 158, 36, 0.14); border-color: #ea9e24; color: #f6b84a; }
.rep-sort-btn { background: #222222; color: #cfcfcf; border: 1px solid #363636; border-radius: 5px; font: 600 10px sans-serif; min-height: 22px; padding: 0 7px; }
.rep-sort-btn:hover { background: #303030; color: #efefef; border-color: #444444; }
.rep-quick-btn { background: rgba(234, 158, 36, 0.14); color: #f6b84a; border: 1px solid rgba(234, 158, 36, 0.52); border-radius: 5px; font: 700 10px monospace; min-height: 22px; padding: 0 7px; }
.rep-quick-btn:hover { background: rgba(234, 158, 36, 0.24); border-color: #f6b84a; }
.rep-quick-btn:disabled { opacity: 0.45; }
.rep-add-btn { background: #262626; color: #cfcfcf; border: 1px solid #3a3a3a; border-radius: 4px; font: 700 12px sans-serif; min-width: 24px; min-height: 22px; padding: 0; }
.rep-add-btn:hover { background: #343434; color: #f6b84a; border-color: rgba(234, 158, 36, 0.55); }
.rep-error-lbl { font: 600 10px sans-serif; color: #f08a86; background: rgba(235, 87, 82, 0.14); border: 1px solid rgba(235, 87, 82, 0.45); border-radius: 5px; padding: 4px 7px; }
.rep-song-card { background: #242424; border: 1px solid #323232; border-radius: 6px; padding: 4px 6px; }
.rep-song-card.rep-song-card-expanded { background: #241e13; border-color: rgba(234, 158, 36, 0.52); }
.rep-song-hdr { background: transparent; color: #efefef; padding: 2px 2px; min-height: 24px; border-radius: 4px; }
.rep-song-hdr:hover { background: rgba(255, 255, 255, 0.04); }
.rep-song-title { font: 600 12px sans-serif; color: #efefef; }
.rep-frac { font: 600 10px monospace; color: #b0b0b0; }
.rep-chev { font: 700 10px sans-serif; color: #888888; }
.rep-pill { border-radius: 4px; font: 600 9px sans-serif; padding: 1px 6px; border: 1px solid transparent; }
.rep-pill-progress { background: rgba(234, 158, 36, 0.14); border-color: rgba(234, 158, 36, 0.52); color: #f6b84a; }
.rep-pill-not-started { background: #2a2a2a; border-color: #3a3a3a; color: #b0b0b0; }
.rep-pill-no-loops { background: #1e1e1e; border-color: #333333; color: #888888; }
.rep-pill-learned { background: rgba(234, 158, 36, 0.10); border-color: rgba(234, 158, 36, 0.35); color: #f3d289; }
.rep-sub-list { margin-top: 2px; padding-top: 3px; border-top: 1px solid #302819; }
.rep-loop-row { background: #1a1a1a; border: 1px solid #2b2b2b; border-radius: 5px; padding: 3px 6px; }
.rep-loop-lbl { font: 500 11px sans-serif; color: #efefef; }
.rep-muted-lbl { font: 11px sans-serif; color: #888888; }
.rep-mastery-btn { border-radius: 4px; font: 600 9px sans-serif; min-height: 20px; padding: 0 7px; border: 1px solid transparent; }
.rep-mastery-btn:hover { filter: brightness(1.12); }
.rep-speed-lbl { font: 600 10px monospace; color: #b0b0b0; }
.rep-primary-icon-btn { background: #ea9e24; border: 1px solid #f6b84a; border-radius: 4px; min-width: 24px; min-height: 22px; padding: 0; }
.rep-primary-icon-btn:hover { background: #f6b84a; }
"#;
