use super::*;

#[test]
fn format_songs_add_label_shows_live_progress_when_running() {
    assert_eq!(format_songs_add_label(None, 0.0), "Add Song");
    assert_eq!(
        format_songs_add_label(Some("lateralus"), 0.424),
        "Separating lateralus… 42%"
    );
    assert_eq!(
        format_songs_add_label(Some("schism"), 1.2),
        "Separating schism… 100%"
    );
}

#[test]
fn format_preset_set_count_label_reflects_min_threshold() {
    assert_eq!(format_preset_set_count_label(1), "1 / 4 · need 2");
    assert_eq!(format_preset_set_count_label(2), "2 / 4 · 8 Scenes");
    assert_eq!(format_preset_set_count_label(4), "4 / 4 · 16 Scenes");
}

#[test]
fn available_bundle_instruments_detects_isolated_and_backing_tracks() {
    let base = std::env::temp_dir().join("maple_bundle_tracks");
    let mut tracks = std::collections::BTreeMap::new();
    tracks.insert("full".to_string(), base.join("full.flac"));
    tracks.insert("bass".to_string(), base.join("bass.flac"));
    tracks.insert("no_drums".to_string(), base.join("no_drums.flac"));
    assert_eq!(available_bundle_instruments(&tracks), vec!["bass", "drums"]);
}

#[test]
fn import_conflict_banner_escalates_tone_for_lossless_overwrite() {
    let base = crate::song_bundle::ImportPreview {
        slug: "demo-song".to_string(),
        title: "Demo Song".to_string(),
        format: Some("m4a".to_string()),
        bitrate: Some("192k".to_string()),
        audio_mixes: vec![
            ("full".to_string(), "full.m4a".to_string()),
            ("bass".to_string(), "bass.m4a".to_string()),
        ],
        has_tabs: true,
        tab_file: Some("tab.gp".to_string()),
        loop_count: 2,
        has_song_json: true,
        existing_song: true,
        existing_has_lossless: false,
    };
    assert_eq!(
        format_import_preview_summary(&base),
        "2 Audio Mixes · M4A 192k · Tabs included · 2 Loops"
    );
    let (warn_tone, warn_msg) = import_conflict_banner(&base);
    assert_eq!(warn_tone, kit::Tone::Warn);
    assert!(warn_msg.contains("Presets, Preset Sets, and Mastery State"));

    let lossless = crate::song_bundle::ImportPreview {
        existing_has_lossless: true,
        ..base
    };
    let (danger_tone, danger_msg) = import_conflict_banner(&lossless);
    assert_eq!(danger_tone, kit::Tone::Danger);
    assert!(danger_msg.contains("lossless .flac Audio Mixes"));
}
