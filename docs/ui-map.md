# `src/ui.rs` Section Map

Symbol-anchored index of `src/ui.rs` (~14.0k LOC). Search by symbol name rather than trusting line numbers verbatim.

| Section | Anchor symbols | Approx. lines |
|---|---|---|
| Constants, 16-Scene palette, pure UI/hotkey/MIDI/edit/Preset-Set helpers | `SCENE_COLORS`, `scene_color`, `edit_scene_picker_mode`, `edit_grid_coords`, `hotkey_to_scene`, `dispatch_scene_midi`, `will_auto_switch_for_markers`, `song_for_rec_seeding`, `reorder_preset_set_members` | L1–262 |
| Embedded GTK stylesheet | `APP_CSS` | L263–618 |
| Floating toolbar dropdown adapter & positioning | `dropdown_context`, `execute_dropdown_plan`, `wire_toolbar_dropdown_motion`, `connect_dropdown_entry_focus_leave`, `position_toolbar_dropdown` | L620–1279 |
| `App` state struct & dialog caches | `pub struct App`, `StemDialogWidgets` | L1280–1600 |
| General UI helpers, `impl App`, semaphore/scene switching, prefs & geometry, timeline drawing | `is_descendant`, `refresh_scene_btns`, `impl App`, `rebuild_scene_semaphore`, `select_scene_manual`, `maybe_auto_switch`, `draw_timeline` | L1601–2666 |
| Song picker & manual Preset Set editor | `set_songs_open`, `rebuild_songs_rows`, `sync_app_after_preset_set_change`, `open_preset_set_dialog` | L2667–4290 |
| Stem separation dialog & events | `ensure_stem_dialog`, `open_stem_dialog`, `handle_stem_event` | L4291–4849 |
| Edit (Scene Change Timestamps) drawer | `refresh_edit_btn`, `refresh_edit_set_bar`, `reset_active_set_timeline`, `promote_active_set_timeline`, `apply_markers`, `rebuild_edit_rows` | L4850–5352 |
| Looper drawer, saved Loops, Loop Count-In, Tabs beat picking | `current_tab_beat_grid`, `update_loop_controls`, `start_loop_count_in`, `rebuild_loop_rows` | L5353–6367 |
| Tabs drawer & sync offset | `load_song_tabs_state`, `refresh_tabs_widgets`, `set_tabs_open` | L6368–6890 |
| Transport, volume, Transpose, Sound/BiasSound, playback timer, Metronome, Tuner | `toggle_play`, `set_transpose`, `ensure_timer`, `refresh_metro_dropdown_widgets`, `refresh_tuner_btn`, `draw_tuner_gauge` | L6891–7915 |
| Recording Mode drawer & drag-to-group | `build_rec_pill_meta`, `mutate_rec_slot_group`, `rebuild_rec_slot_pills`, `load_rec_slots_for_song`, `select_rec_slot`, `rebuild_rec_takes`, `handle_rec_event`, `set_rec_open` | L7916–9253 |
| Widget tree builder | `build_player` | L9254–11534 |
| Song loader & renderer | `render_song_info` | L11535–12043 |
| Entry point, shortcuts, startup restore, BIAS watcher | `run`, `BiasWatchMsg` | L12044–12966 |
| Unit tests | `mod tests` | L12967–end |
