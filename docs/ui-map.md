# `src/ui.rs` Section Map

Symbol-anchored index of `src/ui.rs` (~13.9k LOC). Search by symbol name rather than trusting line numbers verbatim.

| Section | Anchor symbols | Approx. lines |
|---|---|---|
| Constants, 16-Scene palette, pure UI/hotkey/MIDI/edit/Preset-Set helpers | `SCENE_COLORS`, `scene_color`, `edit_scene_picker_mode`, `edit_grid_coords`, `hotkey_to_scene`, `dispatch_scene_midi`, `will_auto_switch_for_markers`, `song_for_rec_seeding`, `reorder_preset_set_members` | L1–270 |
| Embedded GTK stylesheet | `APP_CSS` | L271–627 |
| Floating toolbar dropdown positioning & hover/pin state | `DropdownAlign`, `ToolbarDropdown`, `HoverDropdownState`, `compute_floating_dropdown_pos`, `position_toolbar_dropdown` | L628–1150 |
| `App` state struct & dialog caches | `SongsCache`, `pub struct App`, `StemDialogWidgets` | L1151–1494 |
| General UI helpers, `impl App`, semaphore/scene switching, prefs & geometry, timeline drawing | `is_descendant`, `refresh_scene_btns`, `impl App`, `rebuild_scene_semaphore`, `select_scene_manual`, `maybe_auto_switch`, `draw_timeline` | L1495–2565 |
| Song picker & manual Preset Set editor | `set_songs_open`, `rebuild_songs_rows`, `sync_app_after_preset_set_change`, `open_preset_set_dialog` | L2566–3828 |
| Stem separation dialog & events | `ensure_stem_dialog`, `open_stem_dialog`, `handle_stem_event` | L3829–4401 |
| Edit (Scene Change Timestamps) drawer | `set_edit_open`, `refresh_edit_set_bar`, `reset_active_set_timeline`, `promote_active_set_timeline`, `apply_markers`, `rebuild_edit_rows` | L4402–5004 |
| Looper drawer, saved Loops, Loop Count-In, Tabs beat picking | `update_loop_controls`, `start_loop_count_in`, `rebuild_loop_rows` | L5005–6028 |
| Tabs drawer & sync offset | `load_song_tabs_state`, `refresh_tabs_widgets`, `set_tabs_open` | L6029–6509 |
| Transport, volume, Transpose, Sound/BiasSound, playback timer, Metronome, Tuner | `toggle_play`, `set_transpose`, `ensure_timer`, `set_metronome_open`, `set_tuner_open`, `draw_tuner_gauge` | L6510–7896 |
| Recording Mode drawer & drag-to-group | `build_rec_pill_meta`, `mutate_rec_slot_group`, `rebuild_rec_slot_pills`, `load_rec_slots_for_song`, `select_rec_slot`, `rebuild_rec_takes`, `handle_rec_event`, `set_rec_open` | L7897–9371 |
| Widget tree builder | `build_player` | L9372–11780 |
| Song loader & renderer | `render_song_info` | L11781–12343 |
| Entry point, shortcuts, startup restore, BIAS watcher | `run`, `BiasWatchMsg` | L12344–13288 |
| Unit tests | `mod tests` | L13289–end |
