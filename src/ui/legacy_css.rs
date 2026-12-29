pub(super) const LEGACY_APP_CSS: &str = r#"
window { background: #191919; color: #efefef; border: 0; border-radius: 0; }
label { font: 14px sans-serif; }
button { background: transparent; color: #cfcfcf; box-shadow: none; border: 0; padding: 0; min-width: 24px; min-height: 24px; }
.bias-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 30px; min-height: 30px; padding: 0; }
.bias-btn:hover { background: #383838; color: #efefef; }
.bias-btn.bias-on { background: #ea9e24; color: #141414; }
.bias-btn.bias-on:hover { background: #f0ab3a; color: #141414; }
.bias-btn.bias-alert { border: 1px solid rgba(235, 87, 82, 0.72); background: rgba(235, 87, 82, 0.14); }
.bias-btn.bias-alert:hover { background: rgba(235, 87, 82, 0.24); }
.bias-route-sep { background: #2d2d2d; min-height: 1px; margin: 2px 0; }
.bias-route-status { font: 600 10px sans-serif; color: #9a9a9a; }
.bias-route-status.route-ok { color: #3dc775; }
.bias-route-status.route-warn { color: #eb5752; }
.bias-route-status.route-reamp { color: #ea9e24; }
.bias-fix-btn { background: rgba(235, 87, 82, 0.16); color: #f6b3b0; border: 1px solid rgba(235, 87, 82, 0.55); border-radius: 6px; font: 700 11px sans-serif; min-height: 26px; padding: 2px 8px; }
.bias-fix-btn:hover { background: rgba(235, 87, 82, 0.28); color: #ffffff; }
.bias-sink-btn { background: #1d1d1d; color: #cfcfcf; border: 1px solid transparent; border-radius: 6px; font: 600 11px sans-serif; min-height: 25px; padding: 2px 8px; }
.bias-sink-btn:hover { background: #2b2b2b; color: #efefef; }
.bias-sink-btn.bias-sink-active { background: rgba(61, 199, 117, 0.14); border-color: rgba(61, 199, 117, 0.55); color: #3dc775; }
.bias-sink-btn.bias-sink-active:hover { background: rgba(61, 199, 117, 0.22); }
.scene-semaphore { background: #141414; border: 1px solid #2b2b2b; border-radius: 99px; padding: 3px 5px; }
.scene-dot-btn { background: transparent; border-radius: 99px; min-width: 24px; min-height: 24px; padding: 0; }
.scene-dot-btn:hover { background: rgba(255, 255, 255, 0.08); }
.scene-dot-btn:disabled { opacity: 0.45; }
.player { background: #222222; border-radius: 10px; padding: 10px 12px; }
.play-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 34px; min-height: 30px; padding: 0; }
.play-btn:hover { background: #383838; color: #efefef; }
.play-btn.playing { background: #ea9e24; color: #141414; }
.step-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 26px; min-height: 30px; padding: 0; }
.step-btn:hover { background: #383838; color: #efefef; }
.seg-group { background: #161616; border-radius: 8px; padding: 2px; }
.seg-btn { background: transparent; color: #b0b0b0; border-radius: 6px; font-size: 12px; font-weight: bold; min-height: 26px; padding: 0 10px; }
.seg-btn:hover { color: #efefef; background: #2a2a2a; }
.seg-btn:disabled { color: #555555; }
.seg-btn.seg-on { background: #ea9e24; color: #141414; }
.seg-mix { font-size: 11px; min-width: 56px; min-height: 28px; padding: 0; }
.seg-sep { background: #2a2a2a; min-width: 1px; margin: 4px 2px; }
.auto-btn.auto-unlinked { opacity: 0.45; }
.song-btn { background: transparent; color: #efefef; border: 1px solid transparent; border-radius: 8px; padding: 3px 10px; font-size: 18px; font-weight: bold; }
.song-btn:hover { background: #262626; border-color: #363636; }
.song-btn.songs-open { background: #262626; border-color: #ea9e24; color: #ea9e24; }
.songs-drawer { background: #1e1e1e; border: 1px solid #444444; border-radius: 8px; padding: 8px; box-shadow: 0 6px 18px rgba(0, 0, 0, 0.65); }
.song-row { background: #222222; border: 1px solid transparent; border-radius: 6px; padding: 6px 8px; }
.song-row:hover { background: #2c2c2c; }
.song-row.song-row-on { background: rgba(234, 158, 36, 0.12); border-color: rgba(234, 158, 36, 0.55); }
.song-row-title { font: 600 12px sans-serif; color: #efefef; }
.song-row-dur { font: 600 11px monospace; color: #888888; }
.song-pill { font: 700 10px sans-serif; border-radius: 4px; padding: 1px 5px; background: #2d2d2d; color: #b0b0b0; }
.song-pill-warn { background: rgba(234, 158, 36, 0.18); color: #f6b84a; }
.song-link-btn { background: #2c2c2c; color: #ea9e24; border-radius: 6px; font: 600 11px sans-serif; min-height: 26px; padding: 4px 8px; }
.song-link-btn:hover { background: #383838; color: #f5b342; }
.song-presets-sub { background: #161616; border: 1px solid #2e2e2e; border-radius: 6px; padding: 6px 8px; margin-left: 8px; }
.song-sub-item { background: #222222; border: 1px solid transparent; border-radius: 5px; padding: 4px 7px; min-height: 24px; }
.song-sub-item:hover { background: #2c2c2c; }
.song-sub-item.song-row-on { background: rgba(234, 158, 36, 0.12); border-color: rgba(234, 158, 36, 0.55); }
.song-sub-new { color: #ea9e24; font: 600 11px sans-serif; }
.pset-row-box { background: transparent; }
.pset-sel-row { background: #222222; border: 1px solid #323232; border-radius: 6px; padding: 4px 6px; }
.pset-avail-row { background: #1e1e1e; border: 1px solid #2b2b2b; border-radius: 6px; padding: 4px 6px; }
.pset-range-pill { font: 700 10px monospace; border-radius: 4px; padding: 1px 5px; background: rgba(234, 158, 36, 0.18); color: #f6b84a; }
.pset-order-btn { background: #2c2c2c; color: #cfcfcf; border-radius: 4px; font: 700 11px sans-serif; min-width: 22px; min-height: 22px; padding: 0 4px; }
.pset-order-btn:hover { background: #3c3c3c; color: #ffffff; }
.pset-order-btn:disabled { opacity: 0.35; }
.pset-err-lbl { font: 600 11px sans-serif; color: #f08a86; }
.preset-hint { font: 10px sans-serif; color: #9a9a9a; }
.tcode { font: 600 11px monospace; color: #888888; }
.tl-hover-pill { background: #141414; color: #efefef; border: 1px solid #484848; border-radius: 5px; font: 700 11px monospace; padding: 2px 6px; box-shadow: 0 2px 6px rgba(0, 0, 0, 0.55); }
.vol-box { background: #222222; border-radius: 8px; padding: 0 8px 0 0; min-height: 30px; }
.vol-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 30px; min-height: 30px; padding: 0; }
.vol-btn:hover { background: #383838; color: #efefef; }
.vol-box.vol-muted .vol-scale highlight { background: #555555; }
.vol-box.vol-muted .vol-pct { color: #555555; }
.auto-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 6px; min-width: 30px; min-height: 30px; padding: 0; }
.auto-btn:hover { background: #383838; color: #efefef; }
.auto-btn:disabled { opacity: 0.38; }
.auto-btn.auto-on { background: #ea9e24; color: #141414; }
.auto-btn.auto-on:hover { background: #f0ab3a; color: #141414; }
.vol-pct { font: 600 10px monospace; color: #888888; padding: 0; margin: 0; }
.vol-scale { padding: 0; margin: 0; min-height: 16px; border: none; outline: none; }
.vol-scale contents { padding: 0; margin: 0; border: none; }
.vol-scale trough { background: #161616; border: none; outline: none; box-shadow: none; border-radius: 2px; min-height: 4px; margin: 0; }
.vol-scale highlight { background: #ea9e24; border: none; box-shadow: none; border-radius: 2px; min-height: 4px; }
.vol-scale slider { background: #b0b0b0; border: none; outline: none; box-shadow: none; border-radius: 50%; min-width: 10px; min-height: 10px; margin: -3px 0; }
.vol-scale slider:hover { background: #dcdcdc; }
.edit-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 30px; min-height: 30px; padding: 0; }
.edit-btn:hover { background: #383838; color: #efefef; }
.edit-btn.edit-on { background: #ea9e24; color: #141414; }
.edit-btn.edit-on:hover { background: #f0ab3a; color: #141414; }
.edit-drawer { padding: 8px 10px; }
.edit-hdr { font: 700 10px sans-serif; color: #6e6e6e; }
.edit-ord { font: 600 11px monospace; color: #888888; }
.edit-scene-group { background: transparent; border: 0; padding: 0 2px; }
.edit-sc { background: transparent; border-radius: 99px; min-width: 20px; min-height: 20px; padding: 0; }
.edit-sc:hover { background: rgba(255, 255, 255, 0.08); }
.edit-sc-badge { background: #222222; border: 1px solid #363636; border-radius: 99px; min-width: 34px; min-height: 24px; padding: 0 4px; }
.edit-sc-badge:hover { background: #2d2d2d; border-color: #555555; }
.edit-sc-badge.edit-sc-badge-open { background: #2d2d2d; border-color: #ea9e24; }
.edit-sc-grid { background: #161616; border: 1px solid #2e2e2e; border-radius: 6px; padding: 4px; margin-left: 25px; margin-bottom: 2px; }
.edit-sc-grid-btn { background: transparent; border-radius: 99px; min-width: 26px; min-height: 26px; padding: 0; }
.edit-sc-grid-btn:hover { background: rgba(255, 255, 255, 0.10); }
.edit-set-bar { padding: 0 2px; }
.edit-set-action { background: #262626; color: #cfcfcf; border: 1px solid #363636; border-radius: 6px; font: 600 10px sans-serif; min-height: 24px; padding: 0 8px; }
.edit-set-action:hover { background: #333333; color: #ffffff; }
.edit-set-action:disabled { opacity: 0.4; }
.edit-set-promote { background: rgba(234, 158, 36, 0.16); color: #f6b84a; border: 1px solid rgba(234, 158, 36, 0.45); border-radius: 6px; font: 600 10px sans-serif; min-height: 24px; padding: 0 8px; }
.edit-set-promote:hover { background: rgba(234, 158, 36, 0.28); color: #ffd07a; }
.edit-time { background: #222222; color: #efefef; border: 1px solid #363636; border-radius: 6px; font: 600 12px monospace; min-height: 24px; min-width: 58px; padding: 0 4px; caret-color: #ea9e24; outline: none; box-shadow: none; }
.edit-time:focus-within { border-color: #ea9e24; outline: none; box-shadow: none; }
.edit-time > text { outline: none; }
.edit-time > text > selection, .edit-time selection { background-color: #ea9e24; color: #141414; }
.edit-del { background: transparent; color: #888888; border-radius: 6px; font-size: 13px; font-weight: bold; min-width: 22px; min-height: 24px; padding: 0; }
.edit-del:hover { background: rgba(235, 87, 82, 0.22); color: #eb5752; }
.edit-add { background: #2c2c2c; color: #b0b0b0; border-radius: 6px; font-size: 15px; font-weight: bold; min-height: 26px; padding: 0 10px; }
.edit-add:hover { background: #383838; color: #efefef; }
.edit-empty { font: 12px sans-serif; color: #6e6e6e; padding: 6px 0; }
.edit-scroll scrollbar, .edit-scroll scrollbar.overlay-indicator, .edit-scroll scrollbar.overlay-indicator.hovering, .edit-scroll scrollbar.overlay-indicator.dragging { background: transparent; border: none; box-shadow: none; margin: 0; padding: 0; transition: none; }
.edit-scroll scrollbar trough { background: transparent; border: none; box-shadow: none; margin: 0; padding: 0; min-width: 6px; }
.edit-scroll scrollbar slider, .edit-scroll scrollbar.hovering slider, .edit-scroll scrollbar.dragging slider { background: #484848; border: none; box-shadow: none; border-radius: 99px; min-width: 4px; min-height: 24px; margin: 2px 1px; transition: none; }
.edit-scroll scrollbar slider:hover { background: #707070; }
.edit-scroll scrollbar slider:active { background: #ea9e24; }
.edit-scroll overshoot, .edit-scroll undershoot { background: none; border: none; box-shadow: none; }
.loop-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 30px; min-height: 30px; padding: 0; }
.loop-btn:hover { background: #383838; color: #efefef; }
.loop-btn.loop-on { background: #ea9e24; color: #141414; }
.loop-btn.loop-on:hover { background: #f0ab3a; color: #141414; }
.loop-drawer { padding: 8px 10px; }
.loop-hdr { font: 700 10px sans-serif; color: #888888; letter-spacing: 0.6px; }
.loop-power-btn { background: #2c2c2c; color: #cfcfcf; border-radius: 6px; min-width: 30px; min-height: 30px; padding: 0; }
.loop-power-btn:hover { background: #383838; color: #ffffff; }
.loop-power-btn.power-on { background: #ea9e24; color: #141414; }
.loop-power-btn.power-on:hover { background: #f0ab3a; color: #141414; }
.loop-toggle-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 6px; font: 700 10px sans-serif; min-height: 24px; padding: 0 9px; }
.loop-toggle-btn:hover { background: #383838; color: #efefef; }
.loop-toggle-btn.loop-toggle-on { background: #ea9e24; color: #141414; }
.loop-toggle-btn.loop-toggle-on:hover { background: #f0ab3a; color: #141414; }
.loop-toggle-btn.dim { opacity: 0.6; }
.loop-speed-row { background: #222222; border-radius: 7px; padding: 4px 6px; }
.loop-speed-row.dim { opacity: 0.55; }
.loop-speed-row.dim .vol-scale highlight { background: #555555; }
.loop-speed-val { background: #2c2c2c; color: #cfcfcf; border-radius: 5px; font: 700 10px monospace; min-width: 40px; min-height: 22px; padding: 0 5px; }
.loop-speed-val:hover { background: #383838; color: #ffffff; }
.loop-speed-val.speed-active { background: #ea9e24; color: #141414; }
.loop-speed-val.speed-active:hover { background: #f0ab3a; color: #141414; }
.count-in-badge { background: #ea9e24; color: #141414; border-radius: 4px; font: 700 11px monospace; padding: 0 8px; }
.count-in-badge.count-in-preroll { background: rgba(234, 158, 36, 0.25); color: #f6b84a; }
.loop-ab-lbl { font: 700 10px sans-serif; color: #888888; }
.loop-time-val { background: #222222; border: 1px solid #363636; border-radius: 5px; font: 600 12px monospace; color: #efefef; min-height: 24px; padding: 0 6px; }
.loop-time-val.dim { color: #6e6e6e; }
.loop-dash { font: 600 12px monospace; color: #6e6e6e; }
.loop-nudge { background: #2c2c2c; color: #b0b0b0; border-radius: 5px; font-size: 13px; font-weight: bold; min-width: 22px; min-height: 24px; padding: 0; }
.loop-nudge:hover { background: #383838; color: #efefef; }
.loop-nudge:disabled { background: #222222; color: #505050; }
.loop-row-box { background: #222222; border: 1px solid transparent; border-radius: 6px; padding: 3px 6px; }
.loop-row-box.in-loop { background: rgba(234, 158, 36, 0.14); border-color: rgba(234, 158, 36, 0.65); }
.loop-select-btn { background: transparent; border-radius: 4px; padding: 1px 2px; min-height: 22px; }
.loop-select-btn:hover { background: rgba(255, 255, 255, 0.05); }
.loop-name { font: 600 12px sans-serif; color: #efefef; }
.loop-row-box.in-loop .loop-name { color: #f6b84a; }
.loop-time-meta { font: 600 10px monospace; color: #888888; }
.loop-rename-btn { background: transparent; color: #7a7a7a; border-radius: 4px; font-size: 11px; min-width: 20px; min-height: 20px; padding: 0; }
.loop-rename-btn:hover { background: #333333; color: #efefef; }
.loop-rename-entry { background: #181818; color: #efefef; border: 1px solid #ea9e24; border-radius: 4px; font: 600 12px sans-serif; min-height: 22px; padding: 0 5px; caret-color: #ea9e24; outline: none; box-shadow: none; }
.loop-scene-hdr { font: 700 9px sans-serif; color: #6e6e6e; letter-spacing: 0.5px; }
.loop-scene-chip { background: #262626; color: #efefef; border-radius: 5px; font: 600 10px monospace; min-height: 22px; padding: 0 7px; }
.loop-scene-chip:hover { background: #343434; }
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
.tabs-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 30px; min-height: 30px; padding: 0; }
.tabs-btn:hover { background: #383838; color: #efefef; }
.tabs-btn.tabs-on { background: #ea9e24; color: #141414; }
.tabs-btn.tabs-on:hover { background: #f0ab3a; color: #141414; }
.tabs-drawer { background: #161616; border-radius: 8px; padding: 8px 10px; }
.tab-frame { background: #161616; border: 1px solid #262626; border-radius: 6px; }
.tab-icon-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 6px; min-width: 26px; min-height: 26px; padding: 0; }
.tab-icon-btn:hover { background: #383838; color: #efefef; }
.tab-icon-btn:disabled { background: #222222; color: #555555; }
.tab-icon-btn.tab-icon-on { background: #ea9e24; color: #141414; }
.tab-part-btn { background: #222222; color: #efefef; border: 1px solid #363636; border-radius: 6px; font: 600 12px sans-serif; min-height: 26px; padding: 0 10px; box-shadow: none; }
.tab-part-btn:hover { background: #2d2d2d; border-color: #484848; }
.tab-part-btn.tab-on { background: #ea9e24; color: #141414; border-color: #ea9e24; }
.tab-parts-box { background: #1e1e1e; border: 1px solid #444444; border-radius: 8px; padding: 5px; box-shadow: 0 6px 18px rgba(0, 0, 0, 0.65); }
.tab-part-item { background: #262626; color: #cfcfcf; border-radius: 5px; font: 600 11px sans-serif; min-height: 24px; padding: 0 8px; }
.tab-part-item:hover { background: #333333; color: #efefef; }
.tab-part-item.tab-part-active { background: #ea9e24; color: #141414; }
.tab-part-meta { font: 600 10px monospace; color: #888888; }
.tab-part-item.tab-part-active .tab-part-meta { color: #2a2010; }
.tab-setup-entry { background: #222222; color: #efefef; border: 1px solid #363636; border-radius: 6px; font: 12px sans-serif; min-height: 26px; padding: 0 8px; caret-color: #ea9e24; outline: none; box-shadow: none; }
.tab-setup-entry:focus-within { border-color: #ea9e24; outline: none; box-shadow: none; }
.tab-setup-entry > text { outline: none; }
.tab-setup-entry > text > selection, .tab-setup-entry selection { background-color: #ea9e24; color: #141414; }
.tab-import-btn { background: #2c2c2c; color: #efefef; border-radius: 6px; font: 600 12px sans-serif; min-height: 28px; padding: 0 12px; }
.tab-import-btn:hover { background: #383838; }
.tab-small-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 6px; font: 600 11px sans-serif; min-height: 26px; padding: 0 8px; }
.tab-small-btn:hover { background: #383838; color: #efefef; }
.tab-small-btn.tab-on { background: #ea9e24; color: #141414; }
.tab-settings-box { background: #1e1e1e; border: 1px solid #444444; border-radius: 8px; padding: 8px; box-shadow: 0 6px 18px rgba(0, 0, 0, 0.65); }
.tab-anchor-bar { font: 600 11px monospace; color: #cfcfcf; }
.tab-status { font: 11px sans-serif; color: #eb5752; }
.app-settings-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 26px; min-height: 26px; padding: 0; }
.app-settings-btn:hover { background: #383838; color: #efefef; }
.app-settings-btn.app-settings-on { background: #ea9e24; color: #141414; }
.app-settings-btn.app-settings-on:hover { background: #f0ab3a; color: #141414; }
.app-settings-drawer { background: #1e1e1e; border: 1px solid #444444; border-radius: 8px; padding: 10px 12px; box-shadow: 0 6px 18px rgba(0, 0, 0, 0.65); }
.width-val { font: 600 11px monospace; color: #efefef; }
.width-preset { background: #262626; color: #b0b0b0; border-radius: 6px; font: 600 11px monospace; min-height: 24px; padding: 0 6px; }
.width-preset:hover { background: #333333; color: #efefef; }
.width-preset.width-preset-on { background: #ea9e24; color: #141414; }
.settings-sep { background: #333333; min-height: 1px; margin: 2px 0; }
.rec-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 30px; min-height: 30px; padding: 0; }
.rec-btn:hover { background: #383838; color: #efefef; }
.rec-btn.rec-on { background: #ea9e24; color: #141414; }
.rec-btn.rec-live { background: #eb5752; color: #141414; }
.rec-drawer { background: #161616; border-radius: 8px; padding: 8px 10px; }
.rec-slot-pill { background: #222222; color: #cfcfcf; border: 1px solid #363636; border-radius: 6px; font: 700 11px sans-serif; min-height: 24px; padding: 0 9px; }
.rec-slot-pill:hover { background: #2d2d2d; color: #efefef; }
.rec-slot-pill.rec-slot-empty { opacity: 0.58; color: #9a9a9a; border-style: dashed; }
.rec-slot-pill.rec-slot-on.rec-slot-empty { opacity: 1.0; color: #141414; border-style: solid; }
.rec-slot-pill.rec-slot-done { border-color: rgba(61, 199, 117, 0.65); color: #67d694; }
.rec-slot-pill.rec-slot-on { background: #ea9e24; border-color: #ea9e24; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-done { background: #3dc775; border-color: #3dc775; color: #141414; }
.rec-slot-pill.rec-slot-drop-hover { border-color: #ffffff; box-shadow: 0 0 0 1px #ffffff; }
.rec-slot-pill:disabled { opacity: 0.45; }
.rec-slot-pill.rec-slot-grp-1 { border-color: #eb9e24; color: #f6b84a; background: rgba(235, 158, 36, 0.16); }
.rec-slot-pill.rec-slot-grp-2 { border-color: #e07557; color: #f0957a; background: rgba(224, 117, 87, 0.16); }
.rec-slot-pill.rec-slot-grp-3 { border-color: #5cbdb8; color: #82d4cf; background: rgba(92, 189, 184, 0.16); }
.rec-slot-pill.rec-slot-grp-4 { border-color: #eb5752; color: #f28480; background: rgba(235, 87, 82, 0.16); }
.rec-slot-pill.rec-slot-grp-5 { border-color: #94c752; color: #b1da7b; background: rgba(148, 199, 82, 0.16); }
.rec-slot-pill.rec-slot-grp-6 { border-color: #5c94f0; color: #86b2f6; background: rgba(92, 148, 240, 0.16); }
.rec-slot-pill.rec-slot-grp-7 { border-color: #b87aeb; color: #cfa2f2; background: rgba(184, 122, 235, 0.16); }
.rec-slot-pill.rec-slot-grp-8 { border-color: #f0cc42; color: #f5db74; background: rgba(240, 204, 66, 0.16); }
.rec-slot-pill.rec-slot-grp-9 { border-color: #eb70b3; color: #f29ac9; background: rgba(235, 112, 179, 0.16); }
.rec-slot-pill.rec-slot-grp-10 { border-color: #47d194; color: #75dfb0; background: rgba(71, 209, 148, 0.16); }
.rec-slot-pill.rec-slot-grp-11 { border-color: #f58a3d; color: #f8ac73; background: rgba(245, 138, 61, 0.16); }
.rec-slot-pill.rec-slot-grp-12 { border-color: #80a8db; color: #a5c3e8; background: rgba(128, 168, 219, 0.16); }
.rec-slot-pill.rec-slot-grp-13 { border-color: #d6a870; color: #e2c299; background: rgba(214, 168, 112, 0.16); }
.rec-slot-pill.rec-slot-grp-14 { border-color: #8adbdf; color: #ade8eb; background: rgba(138, 219, 223, 0.16); }
.rec-slot-pill.rec-slot-grp-15 { border-color: #cc6685; color: #dc8fa6; background: rgba(204, 102, 133, 0.16); }
.rec-slot-pill.rec-slot-grp-16 { border-color: #a8d694; color: #c3e4b4; background: rgba(168, 214, 148, 0.16); }
.rec-slot-pill.rec-slot-on.rec-slot-grp-1 { background: #eb9e24; border-color: #eb9e24; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-2 { background: #e07557; border-color: #e07557; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-3 { background: #5cbdb8; border-color: #5cbdb8; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-4 { background: #eb5752; border-color: #eb5752; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-5 { background: #94c752; border-color: #94c752; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-6 { background: #5c94f0; border-color: #5c94f0; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-7 { background: #b87aeb; border-color: #b87aeb; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-8 { background: #f0cc42; border-color: #f0cc42; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-9 { background: #eb70b3; border-color: #eb70b3; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-10 { background: #47d194; border-color: #47d194; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-11 { background: #f58a3d; border-color: #f58a3d; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-12 { background: #80a8db; border-color: #80a8db; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-13 { background: #d6a870; border-color: #d6a870; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-14 { background: #8adbdf; border-color: #8adbdf; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-15 { background: #cc6685; border-color: #cc6685; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-16 { background: #a8d694; border-color: #a8d694; color: #141414; }
.rec-slot-drop-zone { min-width: 24px; min-height: 24px; border-radius: 6px; border: 1px dashed transparent; padding: 0 6px; font: 700 10px sans-serif; color: transparent; }
.rec-slot-drop-zone.rec-drop-active { border-color: #666666; background: rgba(255, 255, 255, 0.05); color: #9a9a9a; }
.rec-slot-drop-zone.rec-drop-hover { border-color: #ea9e24; background: rgba(234, 158, 36, 0.16); color: #f6b84a; }
.rec-pills-scroll scrollbar, .rec-pills-scroll scrollbar.overlay-indicator, .rec-pills-scroll scrollbar.overlay-indicator.hovering, .rec-pills-scroll scrollbar.overlay-indicator.dragging { background: transparent; border: none; box-shadow: none; margin: 0; padding: 0; transition: none; }
.rec-pills-scroll scrollbar trough { background: transparent; border: none; box-shadow: none; min-height: 4px; }
.rec-pills-scroll scrollbar slider, .rec-pills-scroll scrollbar.hovering slider, .rec-pills-scroll scrollbar.dragging slider { background: #484848; border: none; border-radius: 99px; min-height: 3px; min-width: 20px; margin: 1px 0; transition: none; }
.rec-pills-scroll overshoot, .rec-pills-scroll undershoot { background: none; border: none; box-shadow: none; }
.rec-waveform { background: #161616; border: 1px solid #2b2b2b; border-radius: 6px; }
.rec-rec-btn { background: #2d4c73; color: #efefef; border-radius: 6px; font: 700 12px sans-serif; min-height: 28px; padding: 0 12px; }
.rec-rec-btn:hover { background: #385e8c; }
.rec-rec-btn.rec-live { background: #eb5752; color: #141414; }
.rec-rec-btn.rec-live:hover { background: #f26c67; }
.rec-play-btn { background: #2c2c2c; color: #efefef; border-radius: 6px; font: 600 12px sans-serif; min-height: 28px; padding: 0 10px; }
.rec-play-btn:hover { background: #3a3a3a; }
.rec-play-btn.playing { background: #5cbdb8; color: #141414; }
.rec-toggle-chk { font: 600 11px sans-serif; color: #cfcfcf; }
.rec-bpm-spin { background: #222222; color: #efefef; border: 1px solid #363636; border-radius: 6px; font: 600 11px monospace; min-height: 24px; }
.rec-bpm-spin > text { min-width: 44px; padding: 0 4px; }
.rec-status-lbl { font: 600 11px monospace; color: #a8a8a8; }
.rec-meter trough { background: #222222; border-radius: 4px; min-height: 8px; }
.rec-meter progress { background: #3dc775; border-radius: 4px; min-height: 8px; }
.rec-meter.meter-warn progress { background: #ea9e24; }
.rec-meter.meter-hot progress { background: #eb5752; }
.rec-take-row { background: #222222; border: 1px solid #2e2e2e; border-radius: 6px; padding: 5px 8px; }
.rec-take-row.take-main { background: rgba(61, 199, 117, 0.09); border-color: rgba(61, 199, 117, 0.45); }
.rec-take-title { font: 700 12px monospace; color: #efefef; }
.rec-take-meta { font: 11px monospace; color: #9a9a9a; }
.rec-main-badge { background: rgba(61, 199, 117, 0.22); color: #67d694; border-radius: 4px; padding: 1px 6px; font: 700 10px sans-serif; }
.rec-clip-badge { background: rgba(235, 87, 82, 0.22); color: #f08a86; border-radius: 4px; padding: 1px 5px; font: 700 10px sans-serif; }
.rec-take-btn { background: #2c2c2c; color: #cfcfcf; border-radius: 5px; font: 600 11px sans-serif; min-height: 24px; min-width: 26px; padding: 0 7px; }
.rec-take-btn:hover { background: #3a3a3a; color: #efefef; }
.rec-take-btn.take-playing { background: #5cbdb8; color: #141414; }
.rec-take-del:hover { background: rgba(235, 87, 82, 0.22); color: #eb5752; }
.rec-tabs-frame { background: #121212; border: 1px solid #262626; border-radius: 6px; }
.metro-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 30px; min-height: 30px; padding: 0; }
.metro-btn:hover { background: #383838; color: #efefef; }
.metro-btn.metro-on { background: #ea9e24; color: #141414; }
.metro-btn.metro-on:hover { background: #f0ab3a; color: #141414; }
.metro-btn.metro-panel-on { background: #ea9e24; color: #141414; }
.metro-btn.metro-panel-on:hover { background: #f0ab3a; color: #141414; }
.loop-btn.loop-panel-on { background: #ea9e24; color: #141414; }
.loop-btn.loop-panel-on:hover { background: #f0ab3a; color: #141414; }
.metro-preset-btn { background: #262626; color: #cfcfcf; border-radius: 6px; min-width: 34px; min-height: 32px; padding: 0; }
.metro-preset-btn:hover { background: #363636; color: #ffffff; }
.metro-preset-btn.metro-preset-on { background: #ea9e24; color: #141414; }
.metro-preset-btn.metro-preset-on:hover { background: #f0ab3a; color: #141414; }
.tuner-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 30px; min-height: 30px; padding: 0; }
.tuner-btn:hover { background: #383838; color: #efefef; }
.tuner-btn.tuner-on { background: #ea9e24; color: #141414; }
.tuner-btn.tuner-on:hover { background: #f0ab3a; color: #141414; }
.tuner-drawer { padding: 8px 10px; }
.tuner-ref-lbl { font: 600 10px monospace; color: #8c8c8c; padding: 0 2px; }
.tuner-ref-btn { background: #262626; color: #b0b0b0; border-radius: 5px; font: 700 11px monospace; min-width: 22px; min-height: 22px; padding: 0; }
.tuner-ref-btn:hover { background: #363636; color: #efefef; }
.song-add-btn { background: #262626; color: #ea9e24; border: 1px dashed #4a4a4a; border-radius: 6px; font: 600 11px sans-serif; min-height: 28px; padding: 4px 10px; }
.song-add-btn:hover { background: #303030; border-color: #ea9e24; color: #f5b342; }
.song-add-btn.stem-running { background: rgba(234, 158, 36, 0.16); border-style: solid; border-color: rgba(234, 158, 36, 0.65); color: #f5b342; }
.stem-dialog { background: #191919; color: #efefef; }
.stem-progress trough { background: #262626; border-radius: 5px; min-height: 10px; }
.stem-progress progress { background: #ea9e24; border-radius: 5px; min-height: 10px; }
.stem-progress.stem-ok progress { background: #3dc775; }
.stem-progress.stem-err progress { background: #eb5752; }
.stem-log-scroll { background: #121212; border: 1px solid #2e2e2e; border-radius: 6px; }
.stem-log { font: 11px monospace; color: #a8a8a8; padding: 6px 8px; }
.stem-primary-btn { background: #ea9e24; color: #141414; border-radius: 6px; font: 700 12px sans-serif; min-height: 28px; padding: 0 12px; }
.stem-primary-btn:hover { background: #f0ab3a; color: #141414; }
.stem-primary-btn:disabled { background: #2c2c2c; color: #666666; }
.stem-cancel-btn { background: rgba(235, 87, 82, 0.18); color: #f08a86; border-radius: 6px; font: 700 12px sans-serif; min-height: 28px; padding: 0 12px; }
.stem-cancel-btn:hover { background: rgba(235, 87, 82, 0.30); color: #ffffff; }
.vol-btn.sound-on { background: #ea9e24; color: #141414; }
.vol-btn.sound-on:hover { background: #f0ab3a; color: #141414; }
.transpose-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 30px; min-height: 30px; padding: 0; }
.transpose-btn:hover { background: #383838; color: #efefef; }
.transpose-btn.transpose-on { background: #ea9e24; color: #141414; }
.transpose-btn.transpose-on:hover { background: #f0ab3a; color: #141414; }
.transpose-drawer { padding: 6px 8px; }
.transpose-row { background: #222222; border-radius: 7px; padding: 4px 6px; }
.transpose-val { background: #1a1a1a; border: 1px solid #363636; border-radius: 5px; font: 700 12px monospace; color: #efefef; min-width: 44px; min-height: 24px; padding: 0 4px; caret-color: #ea9e24; outline: none; box-shadow: none; }
.transpose-val:focus-within { border-color: #ea9e24; outline: none; box-shadow: none; }
.transpose-val > text { outline: none; }
.transpose-val > text > selection, .transpose-val selection { background-color: #ea9e24; color: #141414; }
.transpose-val.transpose-active { background: rgba(234, 158, 36, 0.14); border-color: rgba(234, 158, 36, 0.65); color: #f6b84a; }
.transpose-val.transpose-active:focus-within { border-color: #ea9e24; }
.bias-win-btn { background: #2c2c2c; color: #cfcfcf; border-radius: 6px; min-width: 30px; min-height: 30px; padding: 0; }
.bias-win-btn:hover { background: #383838; color: #ffffff; }
.bias-win-btn:disabled { opacity: 0.38; }
.bias-win-btn.bias-win-on { background: #ea9e24; color: #141414; }
.bias-win-btn.bias-win-on:hover { background: #f0ab3a; color: #141414; }
.sound-drawer { padding: 8px 10px; }
.sound-row { background: #222222; border-radius: 7px; padding: 5px 8px; }
.sound-row.vol-muted .vol-scale highlight { background: #555555; }
.sound-row.vol-muted .vol-pct { color: #555555; }
.sound-row.sound-row-disabled { opacity: 0.45; }
.sound-row.sound-row-disabled .vol-scale highlight { background: #555555; }
.sound-lbl { font: 700 10px sans-serif; color: #8c8c8c; }
.sound-mute-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 6px; min-width: 24px; min-height: 24px; padding: 0; }
.sound-mute-btn:hover { background: #383838; color: #efefef; }
.toolbar-dropdown { background: #1e1e1e; border: 1px solid #444444; border-radius: 8px; padding: 8px 10px; box-shadow: 0 6px 18px rgba(0, 0, 0, 0.65); }
.practice-rec-btn { background: #2c2020; border: 1px solid #4d2c2c; color: #f08a86; border-radius: 8px; min-width: 44px; min-height: 30px; padding: 0 8px; font: 700 11px sans-serif; margin-left: 3px; }
.practice-rec-btn:hover { background: #3e2828; color: #ffd2d0; }
.practice-rec-btn.live { background: #eb5752; border-color: #eb5752; color: #ffffff; }
.practice-rec-btn.has-rec { border-color: #5cbdb8; color: #82d4cf; background: rgba(92, 189, 184, 0.12); }
.practice-rec-btn:disabled { opacity: 0.45; }
.practice-toolbar-btn { background: #2c2c2c; border: 1px solid #3c3c3c; color: #b0b0b0; border-radius: 8px; min-height: 30px; padding: 0 8px; font: 700 11px sans-serif; }
.practice-toolbar-btn:hover { background: #383838; color: #efefef; }
.practice-toolbar-btn.pinned { background: #ea9e24; border-color: #ea9e24; color: #141414; }
.practice-toolbar-btn.has-rec { border-color: rgba(92, 189, 184, 0.65); color: #82d4cf; }
.practice-toolbar-btn.live { background: #eb5752; border-color: #eb5752; color: #ffffff; }
.practice-drawer { background: #1e1e1e; border: 1px solid #444444; border-radius: 8px; padding: 9px 10px; box-shadow: 0 12px 30px rgba(0, 0, 0, 0.78); }
.practice-hdr-title { font: 700 12px sans-serif; color: #efefef; }
.practice-scope-chip { background: #2a2a2a; border: 1px solid #3a3a3a; border-radius: 5px; padding: 1px 6px; font: 600 10px monospace; color: #b0b0b0; }
.practice-summary-lbl { font: 600 10px monospace; color: #82d4cf; }
.practice-bias-banner { background: rgba(235, 87, 82, 0.14); border: 1px solid rgba(235, 87, 82, 0.45); border-radius: 6px; padding: 5px 8px; }
.practice-bias-banner-lbl { font: 600 10px sans-serif; color: #f08a86; }
.practice-pass-pill { background: #222222; border: 1px solid #363636; border-radius: 5px; padding: 2px 8px; font: 600 10px sans-serif; color: #b0b0b0; min-height: 22px; }
.practice-pass-pill:hover { background: #303030; color: #efefef; }
.practice-pass-pill.on { background: rgba(92, 189, 184, 0.18); border-color: #5cbdb8; color: #82d4cf; }
.practice-small-btn { background: #262626; border: 1px solid #363636; border-radius: 5px; padding: 2px 8px; font: 600 10px sans-serif; color: #efefef; min-height: 24px; }
.practice-small-btn:hover { background: #363636; }
.practice-small-btn.cyan-on { background: rgba(92, 189, 184, 0.22); border-color: #5cbdb8; color: #82d4cf; }
.practice-small-btn.red-on { background: rgba(235, 87, 82, 0.22); border-color: #eb5752; color: #f08a86; }
.practice-ghost-btn { background: transparent; border: 1px solid #363636; border-radius: 5px; padding: 2px 7px; font: 600 10px sans-serif; color: #888888; min-height: 24px; }
.practice-ghost-btn:hover { background: #2a2a2a; color: #efefef; }
.practice-empty-lbl { font: 11px sans-serif; color: #888888; padding: 14px 8px; background: #121212; border: 1px solid #2b2b2b; border-radius: 5px; }
.practice-canvas { border: 1px solid #2b2b2b; border-radius: 5px; }
.practice-seg-group { background: #181818; border: 1px solid #363636; border-radius: 5px; padding: 1px; }
.practice-seg-btn { background: transparent; color: #888888; border-radius: 4px; padding: 1px 8px; font: 600 10px sans-serif; min-height: 20px; }
.practice-seg-btn:hover { color: #efefef; }
.practice-seg-btn.seg-on { background: #333333; color: #efefef; }
.practice-ab-lbl { font: 600 10px monospace; color: #b0b0b0; }
.practice-ab-scale trough { background: #262626; border-radius: 3px; min-height: 5px; }
.practice-ab-scale highlight { background: #ea9e24; border-radius: 3px; min-height: 5px; }
.practice-ab-scale slider { background: #f6b84a; border-radius: 50%; min-width: 12px; min-height: 12px; }
.practice-lat-lbl { font: 600 10px sans-serif; color: #888888; }
.practice-lat-val { font: 700 11px monospace; color: #efefef; }
.practice-step-btn { background: #262626; border: 1px solid #363636; border-radius: 5px; padding: 1px 6px; font: 700 10px monospace; color: #cfcfcf; min-height: 22px; min-width: 26px; }
.practice-step-btn:hover { background: #363636; color: #ffffff; }
.practice-hub-btn { background: #2c2c2c; border: 1px solid #363636; color: #cfcfcf; border-radius: 8px; min-height: 28px; padding: 0 9px; font: 700 11px sans-serif; }
.practice-hub-btn:hover { background: #383838; color: #efefef; }
.practice-hub-btn.practice-hub-open { background: rgba(234, 158, 36, 0.16); border-color: #ea9e24; color: #f6b84a; }
.practice-hub-drawer { background: #1e1e1e; border: 1px solid #444444; border-radius: 8px; padding: 9px 10px; box-shadow: 0 12px 30px rgba(0, 0, 0, 0.78); }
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
.lick-mode-badge { background: rgba(234, 158, 36, 0.18); border: 1px solid #ea9e24; color: #f6b84a; border-radius: 5px; font: 700 10px sans-serif; padding: 2px 6px; }
.lick-return-pill { background: #2c2c2c; border: 1px solid #3c3c3c; color: #efefef; border-radius: 99px; font: 600 11px sans-serif; min-height: 24px; padding: 0 10px; }
.lick-return-pill:hover { background: #383838; border-color: #ea9e24; color: #f6b84a; }
.lick-info-strip { background: #161616; border: 1px solid #2b2b2b; border-radius: 8px; min-height: 28px; padding: 3px 10px; }

/* Recall Buffer (Variant A + Loop audition) */
.recall-pill {
    background: #242424;
    color: #d0d0d0;
    border: 1px solid #383838;
    border-radius: 99px;
    font: 700 11px monospace;
    min-height: 28px;
    padding: 0 10px;
}
.recall-pill:hover {
    background: #303030;
    color: #ffffff;
}
.recall-pill.recall-pill-open {
    border-color: #ea9e24;
    background: rgba(234, 158, 36, 0.16);
    color: #f6b84a;
}
.recall-pill.recall-pill-paused {
    color: #9e9e9e;
    border-color: #343434;
}
.recall-pill.recall-pill-bias-off {
    background: rgba(235, 87, 82, 0.12);
    border-color: rgba(235, 87, 82, 0.45);
    color: #f08a86;
}
.recall-popover {
    background: #1c1c1e;
    border: 1px solid #444448;
    border-radius: 10px;
    padding: 10px 12px;
    box-shadow: 0 10px 28px rgba(0, 0, 0, 0.72);
}
.recall-title {
    font: 700 12px sans-serif;
    color: #f0f0f0;
}
.recall-meta {
    font: 600 10px monospace;
    color: #9a9a9a;
}
.recall-frozen-badge {
    background: rgba(92, 189, 184, 0.16);
    color: #6fd1cc;
    border: 1px solid rgba(92, 189, 184, 0.40);
    border-radius: 99px;
    font: 700 10px monospace;
    min-height: 22px;
    padding: 0 8px;
}
.recall-frozen-badge:hover {
    background: rgba(92, 189, 184, 0.28);
    color: #b4f0ec;
}
.recall-bias-banner {
    background: rgba(235, 87, 82, 0.14);
    border: 1px solid rgba(235, 87, 82, 0.45);
    border-radius: 7px;
    padding: 6px 8px;
}
.recall-bias-banner-lbl {
    font: 600 11px sans-serif;
    color: #f29692;
}
.recall-reamp-banner {
    background: rgba(234, 158, 36, 0.12);
    border: 1px solid rgba(234, 158, 36, 0.40);
    border-radius: 7px;
    padding: 5px 8px;
    font: 600 10px sans-serif;
    color: #f6b84a;
}
.recall-action-btn {
    background: #2b2b30;
    color: #dfdfdf;
    border: 1px solid #3c3c44;
    border-radius: 6px;
    font: 600 11px sans-serif;
    min-height: 26px;
    padding: 0 8px;
}
.recall-action-btn:hover {
    background: #38383e;
    color: #ffffff;
}
.recall-action-btn:disabled {
    opacity: 0.4;
}
.recall-action-btn.playing {
    background: #5cbdb8;
    border-color: #5cbdb8;
    color: #141414;
}
.recall-action-btn.chip-on {
    background: rgba(234, 158, 36, 0.22);
    border-color: #ea9e24;
    color: #f6b84a;
}
.recall-action-btn.recall-clear-confirm {
    background: rgba(235, 87, 82, 0.22);
    border-color: #eb5752;
    color: #ff9c98;
}
.recall-export-btn {
    background: #ea9e24;
    color: #141414;
    border-radius: 6px;
    font: 700 11px sans-serif;
    min-height: 26px;
    padding: 0 11px;
}
.recall-export-btn:hover {
    background: #f2ad3c;
}
.recall-export-btn:disabled {
    background: #2c2c2c;
    color: #666666;
}
.recall-entry {
    background: #141416;
    color: #efefef;
    border: 1px solid #36363c;
    border-radius: 6px;
    font: 600 11px monospace;
    min-height: 26px;
    padding: 0 7px;
    caret-color: #ea9e24;
}
.recall-entry:focus-within {
    border-color: #ea9e24;
}
.recall-wave-box {
    background: #121214;
    border: 1px solid #2b2b30;
    border-radius: 6px;
}
.recall-toast {
    font: 600 10px monospace;
    color: #67d694;
}
.recall-toast.recall-toast-err {
    color: #f28480;
}
.recall-mode-tab {
    font: 700 11px sans-serif;
    min-height: 24px;
}
.recall-icon-btn {
    min-width: 28px;
    padding: 0 6px;
}
.recall-inst-btn {
    padding: 0 7px;
}
.recall-ctx-chip {
    background: #232328;
    color: #a8a8b2;
    border: 1px solid #3a3a42;
    border-radius: 6px;
    font: 600 10px sans-serif;
    min-height: 24px;
    padding: 0 7px;
}
.recall-ctx-chip:hover {
    background: #2e2e36;
    color: #efefef;
}
.recall-ctx-chip.chip-on {
    background: rgba(92, 189, 184, 0.16);
    border-color: rgba(92, 189, 184, 0.55);
    color: #79dad5;
}
.recall-toast-row {
    background: #141416;
    border: 1px solid #2c2c34;
    border-radius: 6px;
    padding: 4px 8px;
}
.recall-undo-btn {
    background: rgba(235, 87, 82, 0.18);
    color: #ff9c98;
    border: 1px solid rgba(235, 87, 82, 0.45);
    border-radius: 5px;
    font: 700 10px sans-serif;
    min-height: 22px;
    padding: 0 8px;
}
.recall-undo-btn:hover {
    background: rgba(235, 87, 82, 0.32);
    color: #ffffff;
}
.practice-hub-btn.active-routine { background: rgba(234, 158, 36, 0.16); border-color: #ea9e24; color: #f6b84a; }
.practice-hub-btn.due { background: #282012; border-color: #f6b84a; color: #f6b84a; }
.top-routine-dock { background: #221c12; border: 1px solid rgba(234, 158, 36, 0.42); border-radius: 8px; min-height: 30px; padding: 2px 8px; }
.top-routine-dock.due { background: #282012; border-color: #f6b84a; }
.top-routine-dock.playlist { background: #1f1b14; border-color: rgba(234, 158, 36, 0.36); }
.dock-center-btn { background: transparent; color: #efefef; padding: 0 4px; min-height: 24px; }
.dock-center-btn:hover { background: rgba(234, 158, 36, 0.10); border-radius: 5px; }
.dock-pos-lbl { font: 700 10px monospace; color: #f6b84a; }
.dock-title-lbl { font: 600 11px sans-serif; color: #efefef; }
.dock-secondary-lbl { font: 10px sans-serif; color: #b0b0b0; }
.dock-timer-lbl { font: 700 10px monospace; color: #f6b84a; padding: 0 4px; }
.dock-icon-btn { background: #2c2c2c; color: #efefef; border-radius: 4px; font: 700 10px sans-serif; min-width: 24px; min-height: 22px; padding: 0 5px; }
.dock-icon-btn:hover { background: #383838; color: #f6b84a; }
.dock-icon-btn.dock-toggle-on { background: rgba(234, 158, 36, 0.22); border: 1px solid #ea9e24; color: #f6b84a; }
.dock-icon-btn.pulse { background: #ea9e24; color: #161006; }
.playlist-queue-popover { background: #1e1e1e; border: 1px solid #444444; border-radius: 8px; padding: 9px 10px; box-shadow: 0 12px 30px rgba(0, 0, 0, 0.78); }
.session-summary-overlay { background: #1e1e1e; border: 1px solid rgba(234, 158, 36, 0.55); border-radius: 10px; padding: 14px 16px; box-shadow: 0 16px 40px rgba(0, 0, 0, 0.85); }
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
.rt-chime-chk { font: 600 10px sans-serif; color: #b0b0b0; }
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
