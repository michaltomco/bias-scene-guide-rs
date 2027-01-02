use crate::click_audio::MetronomeSound;
use crate::recall_buffer::{
    DEFAULT_DURATION_MINS as DEFAULT_RECALL_DURATION_MINS, RecallExportFormat,
    normalize_recall_duration_mins,
};
use crate::repertoire::RepertoireSort;
use crate::retune::{
    CustomTuning, default_bass_tuning_midi, default_guitar_tuning_midi, default_tuning_midi,
    is_valid_tuning, tuning_instrument_class,
};
use crate::theme::ThemeMode;
use crate::util::atomic_write_json;
use serde_json::{Value, json};
use std::fs;
use std::io;
use std::path::Path;

pub const MIN_CARD_W: i32 = 520;
pub const DEFAULT_CARD_W: i32 = 1040;
pub const MAX_CARD_W: i32 = 1600;
pub const MIN_CARD_H: i32 = 420;
pub const DEFAULT_CARD_H: i32 = 600;
pub const MAX_CARD_H: i32 = 1000;
pub const DEFAULT_METRO_VOL: i32 = 60;
pub const MIN_PRACTICE_LATENCY_MS: i32 = -100;
pub const DEFAULT_PRACTICE_LATENCY_MS: i32 = 0;
pub const MAX_PRACTICE_LATENCY_MS: i32 = 100;
pub const DEFAULT_HOVER_HELP_DELAY_MS: u32 = 5000;

/// Passive delayed-help dwell preset (`5s | 2s | Off`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HoverHelpDelay {
    #[default]
    FiveSeconds,
    TwoSeconds,
    Off,
}

impl HoverHelpDelay {
    pub const fn as_ms(self) -> u32 {
        match self {
            Self::FiveSeconds => DEFAULT_HOVER_HELP_DELAY_MS,
            Self::TwoSeconds => 2000,
            Self::Off => 0,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FiveSeconds => "5s",
            Self::TwoSeconds => "2s",
            Self::Off => "off",
        }
    }

    pub fn from_json_value(v: &Value) -> Self {
        if let Some(ms) = v.as_u64() {
            return match ms {
                0 => Self::Off,
                1..=2500 => Self::TwoSeconds,
                _ => Self::FiveSeconds,
            };
        }
        match v
            .as_str()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "off" | "0" => Self::Off,
            "2s" | "2000" => Self::TwoSeconds,
            _ => Self::FiveSeconds,
        }
    }
}

/// Active tab inside the unified **Practice Hub**.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PracticeHubTab {
    #[default]
    Routines,
    Licks,
}

impl PracticeHubTab {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Routines => "routines",
            Self::Licks => "licks",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "licks" => Self::Licks,
            _ => Self::Routines,
        }
    }
}

pub fn clamp_practice_latency_ms(ms: i32) -> i32 {
    ms.clamp(MIN_PRACTICE_LATENCY_MS, MAX_PRACTICE_LATENCY_MS)
}

/// Returns `Some(clamped_detected)` when `current == 0`, otherwise `None`.
pub fn auto_apply_practice_latency(current: i32, detected: i32) -> Option<i32> {
    if current == 0 {
        Some(clamp_practice_latency_ms(detected))
    } else {
        None
    }
}

pub fn default_theme_mode() -> ThemeMode {
    #[cfg(windows)]
    {
        ThemeMode::Dark
    }
    #[cfg(not(windows))]
    {
        ThemeMode::System
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserPrefs {
    pub auto_switch: bool,
    pub card_width: i32,
    pub card_height: i32,
    pub last_song: String,
    pub last_preset_uuid: String,
    pub last_preset_set_id: String,
    pub rec_input_port: String,
    pub rec_dry_monitor: bool,
    pub bias_output_sink: String,
    pub midi_output_port: String,
    pub metronome_volume: i32,
    pub launch_bias_on_start: bool,
    pub metronome_sound: MetronomeSound,
    pub metronome_offset_ms: i32,
    pub loop_count_in: bool,
    pub loop_silent_count_in: bool,
    pub practice_latency_ms: i32,
    pub routine_cue_chime: bool,
    pub last_routine_id: String,
    pub repertoire_sort: RepertoireSort,
    pub recall_enabled: bool,
    pub recall_duration_mins: u16,
    pub recall_export_format: RecallExportFormat,
    pub recall_export_dir: String,
    pub tab_archive_dir: String,
    pub theme_mode: ThemeMode,
    pub hover_help_delay: HoverHelpDelay,
    pub practice_hub_tab: PracticeHubTab,
    pub custom_tunings: Vec<CustomTuning>,
    pub tuner_tuning_midi: Vec<i32>,
    pub tuner_tuning_bass_midi: Vec<i32>,
    pub tuner_tuning_guitar_midi: Vec<i32>,
    pub tuner_fold_octaves: bool,
    pub hover_dropdowns: bool,
    pub instrument_detection_enabled: bool,
    pub focusrite_auto_inst_air: bool,
    pub last_preset_bass_uuid: String,
    pub last_preset_guitar_uuid: String,
}

pub fn upsert_custom_tuning_in(list: &mut Vec<CustomTuning>, tuning: CustomTuning) -> bool {
    let name = tuning.name.trim().to_string();
    if name.is_empty() || !is_valid_tuning(&tuning.tuning_midi) {
        return false;
    }
    let low = name.to_ascii_lowercase();
    if let Some(existing) = list.iter_mut().find(|c| c.name.to_ascii_lowercase() == low) {
        existing.tuning_midi = tuning.tuning_midi;
    } else {
        list.push(CustomTuning {
            name,
            tuning_midi: tuning.tuning_midi,
        });
    }
    true
}

pub fn remove_custom_tuning_in(list: &mut Vec<CustomTuning>, name: &str) -> bool {
    let low = name.trim().to_ascii_lowercase();
    let before = list.len();
    list.retain(|c| c.name.to_ascii_lowercase() != low);
    list.len() != before
}

/// Normalizes custom tunings: trims names, drops empty names or out-of-bounds
/// tunings (`4..=7` strings, MIDI `21..=72`), and deduplicates case-insensitively.
pub fn normalize_custom_tunings(items: Vec<CustomTuning>) -> Vec<CustomTuning> {
    let mut out: Vec<CustomTuning> = Vec::new();
    for item in items {
        let _ = upsert_custom_tuning_in(&mut out, item);
    }
    out
}

impl UserPrefs {
    /// Manual latency stepper: updates the persisted default (clamped to `-100..=+100 ms`)
    /// and returns the clamped value to apply to the active pass.
    #[allow(dead_code)]
    pub fn apply_manual_practice_latency(&mut self, ms: i32) -> i32 {
        let clamped = clamp_practice_latency_ms(ms);
        self.practice_latency_ms = clamped;
        clamped
    }

    /// `Auto` latency calibration: updates the persisted default only when it is still `0`.
    /// Returns `true` if `practice_latency_ms` was updated.
    #[allow(dead_code)]
    pub fn apply_auto_practice_latency(&mut self, detected_ms: i32) -> bool {
        if let Some(next) = auto_apply_practice_latency(self.practice_latency_ms, detected_ms) {
            self.practice_latency_ms = next;
            true
        } else {
            false
        }
    }
}

impl Default for UserPrefs {
    fn default() -> Self {
        Self {
            auto_switch: false,
            card_width: DEFAULT_CARD_W,
            card_height: DEFAULT_CARD_H,
            last_song: String::new(),
            last_preset_uuid: String::new(),
            last_preset_set_id: String::new(),
            rec_input_port: String::new(),
            rec_dry_monitor: true,
            bias_output_sink: String::new(),
            midi_output_port: String::new(),
            metronome_volume: DEFAULT_METRO_VOL,
            launch_bias_on_start: true,
            metronome_sound: MetronomeSound::Woodblock,
            metronome_offset_ms: 0,
            loop_count_in: false,
            loop_silent_count_in: false,
            practice_latency_ms: DEFAULT_PRACTICE_LATENCY_MS,
            routine_cue_chime: true,
            last_routine_id: String::new(),
            repertoire_sort: RepertoireSort::Suggested,
            recall_enabled: true,
            recall_duration_mins: DEFAULT_RECALL_DURATION_MINS,
            recall_export_format: RecallExportFormat::Flac,
            recall_export_dir: String::new(),
            tab_archive_dir: String::new(),
            theme_mode: default_theme_mode(),
            hover_help_delay: HoverHelpDelay::default(),
            practice_hub_tab: PracticeHubTab::default(),
            custom_tunings: Vec::new(),
            tuner_tuning_midi: default_tuning_midi(),
            tuner_tuning_bass_midi: default_bass_tuning_midi(),
            tuner_tuning_guitar_midi: default_guitar_tuning_midi(),
            tuner_fold_octaves: false,
            hover_dropdowns: true,
            instrument_detection_enabled: false,
            focusrite_auto_inst_air: true,
            last_preset_bass_uuid: String::new(),
            last_preset_guitar_uuid: String::new(),
        }
    }
}

pub fn load_prefs(state_file: &Path) -> UserPrefs {
    let Ok(text) = fs::read_to_string(state_file) else {
        return UserPrefs::default();
    };
    let Ok(raw) = serde_json::from_str::<Value>(&text) else {
        return UserPrefs::default();
    };
    let auto_switch = raw
        .get("auto_switch")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let card_width = raw
        .get("card_width")
        .and_then(|v| v.as_i64())
        .map(|w| (w as i32).clamp(MIN_CARD_W, MAX_CARD_W))
        .unwrap_or(DEFAULT_CARD_W);
    let card_height = raw
        .get("card_height")
        .and_then(|v| v.as_i64())
        .map(|h| (h as i32).clamp(MIN_CARD_H, MAX_CARD_H))
        .unwrap_or(DEFAULT_CARD_H);
    let last_song = raw
        .get("last_song")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let last_preset_uuid = raw
        .get("last_preset_uuid")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let last_preset_set_id = raw
        .get("last_preset_set_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let rec_input_port = raw
        .get("rec_input_port")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let bias_output_sink = raw
        .get("bias_output_sink")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let midi_output_port = raw
        .get("midi_output_port")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let metronome_volume = raw
        .get("metronome_volume")
        .and_then(|v| v.as_i64())
        .map(|v| (v as i32).clamp(0, 100))
        .unwrap_or(DEFAULT_METRO_VOL);
    let launch_bias_on_start = raw
        .get("launch_bias_on_start")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let metronome_sound = raw
        .get("metronome_sound")
        .and_then(|v| v.as_str())
        .map(MetronomeSound::from_id)
        .unwrap_or(MetronomeSound::Woodblock);
    let metronome_offset_ms = raw
        .get("metronome_offset_ms")
        .and_then(|v| v.as_i64())
        .map(|v| crate::audio_settings::clamp_metronome_offset_ms(v as i32))
        .unwrap_or(0);
    let loop_count_in = raw
        .get("loop_count_in")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let loop_silent_count_in = raw
        .get("loop_silent_count_in")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let practice_latency_ms = raw
        .get("practice_latency_ms")
        .and_then(|v| v.as_i64())
        .map(|v| clamp_practice_latency_ms(v as i32))
        .unwrap_or(DEFAULT_PRACTICE_LATENCY_MS);
    let routine_cue_chime = raw
        .get("routine_cue_chime")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let last_routine_id = raw
        .get("last_routine_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let repertoire_sort = raw
        .get("repertoire_sort")
        .and_then(|v| v.as_str())
        .map(RepertoireSort::from_str_lossy)
        .unwrap_or(RepertoireSort::Suggested);
    let recall_enabled = raw
        .get("recall_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let recall_duration_mins = raw
        .get("recall_duration_mins")
        .and_then(|v| v.as_u64())
        .map(|v| normalize_recall_duration_mins(v as u16))
        .unwrap_or(DEFAULT_RECALL_DURATION_MINS);
    let recall_export_format = raw
        .get("recall_export_format")
        .and_then(|v| v.as_str())
        .map(RecallExportFormat::from_str_lossy)
        .unwrap_or(RecallExportFormat::Flac);
    let recall_export_dir = raw
        .get("recall_export_dir")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let tab_archive_dir = raw
        .get("tab_archive_dir")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let theme_mode = raw
        .get("theme_mode")
        .and_then(|v| v.as_str())
        .map(ThemeMode::from_str_lossy)
        .unwrap_or_else(default_theme_mode);
    let hover_help_delay = raw
        .get("hover_help_delay")
        .map(HoverHelpDelay::from_json_value)
        .unwrap_or_default();
    let practice_hub_tab = raw
        .get("practice_hub_tab")
        .and_then(|v| v.as_str())
        .map(PracticeHubTab::from_str_lossy)
        .unwrap_or_default();
    let mut raw_custom_tunings = Vec::new();
    if let Some(arr) = raw.get("custom_tunings").and_then(|v| v.as_array()) {
        for item in arr {
            let Some(name) = item.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(tuning_arr) = item.get("tuning_midi").and_then(|v| v.as_array()) else {
                continue;
            };
            let Some(tuning_midi): Option<Vec<i32>> = tuning_arr
                .iter()
                .map(|v| v.as_i64().and_then(|n| i32::try_from(n).ok()))
                .collect()
            else {
                continue;
            };
            raw_custom_tunings.push(CustomTuning {
                name: name.to_string(),
                tuning_midi,
            });
        }
    }
    let custom_tunings = normalize_custom_tunings(raw_custom_tunings);
    let parse_tuning_arr = |key: &str| -> Option<Vec<i32>> {
        raw.get(key)
            .and_then(|v| v.as_array())
            .and_then(|arr| {
                arr.iter()
                    .map(|v| v.as_i64().and_then(|n| i32::try_from(n).ok()))
                    .collect::<Option<Vec<i32>>>()
            })
            .filter(|t| is_valid_tuning(t))
    };
    let tuner_tuning_midi =
        parse_tuning_arr("tuner_tuning_midi").unwrap_or_else(default_tuning_midi);
    let legacy_class = tuning_instrument_class(&tuner_tuning_midi);
    let tuner_tuning_bass_midi = parse_tuning_arr("tuner_tuning_bass_midi").unwrap_or_else(|| {
        if legacy_class == "bass" {
            tuner_tuning_midi.clone()
        } else {
            default_bass_tuning_midi()
        }
    });
    let tuner_tuning_guitar_midi =
        parse_tuning_arr("tuner_tuning_guitar_midi").unwrap_or_else(|| {
            if legacy_class == "guitar" {
                tuner_tuning_midi.clone()
            } else {
                default_guitar_tuning_midi()
            }
        });
    let tuner_fold_octaves = raw
        .get("tuner_fold_octaves")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let hover_dropdowns = raw
        .get("hover_dropdowns")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let instrument_detection_enabled = raw
        .get("instrument_detection_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let focusrite_auto_inst_air = raw
        .get("focusrite_auto_inst_air")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let rec_dry_monitor = raw
        .get("rec_dry_monitor")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let last_preset_by_inst = raw.get("last_preset_by_instrument");
    let last_preset_bass_uuid = last_preset_by_inst
        .and_then(|m| m.get("bass"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let last_preset_guitar_uuid = last_preset_by_inst
        .and_then(|m| m.get("guitar"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    UserPrefs {
        auto_switch,
        card_width,
        card_height,
        last_song,
        last_preset_uuid,
        last_preset_set_id,
        rec_input_port,
        rec_dry_monitor,
        bias_output_sink,
        midi_output_port,
        metronome_volume,
        launch_bias_on_start,
        metronome_sound,
        metronome_offset_ms,
        loop_count_in,
        loop_silent_count_in,
        practice_latency_ms,
        routine_cue_chime,
        last_routine_id,
        repertoire_sort,
        recall_enabled,
        recall_duration_mins,
        recall_export_format,
        recall_export_dir,
        tab_archive_dir,
        theme_mode,
        hover_help_delay,
        practice_hub_tab,
        custom_tunings,
        tuner_tuning_midi,
        tuner_tuning_bass_midi,
        tuner_tuning_guitar_midi,
        tuner_fold_octaves,
        hover_dropdowns,
        instrument_detection_enabled,
        focusrite_auto_inst_air,
        last_preset_bass_uuid,
        last_preset_guitar_uuid,
    }
}

pub fn save_prefs(state_file: &Path, prefs: &UserPrefs) -> io::Result<()> {
    let w = prefs.card_width.clamp(MIN_CARD_W, MAX_CARD_W);
    let h = prefs.card_height.clamp(MIN_CARD_H, MAX_CARD_H);
    let mv = prefs.metronome_volume.clamp(0, 100);
    let pl = clamp_practice_latency_ms(prefs.practice_latency_ms);
    atomic_write_json(
        state_file,
        &json!({
            "auto_switch": prefs.auto_switch,
            "card_width": w,
            "card_height": h,
            "last_song": prefs.last_song,
            "last_preset_uuid": prefs.last_preset_uuid,
            "last_preset_set_id": prefs.last_preset_set_id,
            "rec_input_port": prefs.rec_input_port,
            "rec_dry_monitor": prefs.rec_dry_monitor,
            "bias_output_sink": prefs.bias_output_sink,
            "midi_output_port": prefs.midi_output_port,
            "metronome_volume": mv,
            "launch_bias_on_start": prefs.launch_bias_on_start,
            "metronome_sound": prefs.metronome_sound.id(),
            "metronome_offset_ms": crate::audio_settings::clamp_metronome_offset_ms(prefs.metronome_offset_ms),
            "loop_count_in": prefs.loop_count_in,
            "loop_silent_count_in": prefs.loop_silent_count_in,
            "practice_latency_ms": pl,
            "routine_cue_chime": prefs.routine_cue_chime,
            "last_routine_id": prefs.last_routine_id,
            "repertoire_sort": prefs.repertoire_sort.as_str(),
            "recall_enabled": prefs.recall_enabled,
            "recall_duration_mins": normalize_recall_duration_mins(prefs.recall_duration_mins),
            "recall_export_format": prefs.recall_export_format.as_str(),
            "recall_export_dir": prefs.recall_export_dir,
            "tab_archive_dir": prefs.tab_archive_dir,
            "theme_mode": prefs.theme_mode.as_str(),
            "hover_help_delay": prefs.hover_help_delay.as_str(),
            "practice_hub_tab": prefs.practice_hub_tab.as_str(),
            "custom_tunings": normalize_custom_tunings(prefs.custom_tunings.clone())
                .into_iter()
                .map(|c| json!({ "name": c.name, "tuning_midi": c.tuning_midi }))
                .collect::<Vec<_>>(),
            "tuner_tuning_midi": if is_valid_tuning(&prefs.tuner_tuning_midi) {
                prefs.tuner_tuning_midi.clone()
            } else {
                default_tuning_midi()
            },
            "tuner_tuning_bass_midi": if is_valid_tuning(&prefs.tuner_tuning_bass_midi) {
                prefs.tuner_tuning_bass_midi.clone()
            } else {
                default_bass_tuning_midi()
            },
            "tuner_tuning_guitar_midi": if is_valid_tuning(&prefs.tuner_tuning_guitar_midi) {
                prefs.tuner_tuning_guitar_midi.clone()
            } else {
                default_guitar_tuning_midi()
            },
            "tuner_fold_octaves": prefs.tuner_fold_octaves,
            "hover_dropdowns": prefs.hover_dropdowns,
            "instrument_detection_enabled": prefs.instrument_detection_enabled,
            "focusrite_auto_inst_air": prefs.focusrite_auto_inst_air,
            "last_preset_by_instrument": {
                "bass": prefs.last_preset_bass_uuid,
                "guitar": prefs.last_preset_guitar_uuid,
            },
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn mk_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "bias_prefs_{}_{}_{}",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn test_launch_bias_on_start_pref_default_and_roundtrip() {
        assert!(UserPrefs::default().launch_bias_on_start);

        let dir = mk_temp_dir("launch_bias_on_start");
        let state_file = dir.join("state.json");

        // Missing key in existing state.json defaults to true
        fs::write(&state_file, r#"{"auto_switch":true,"card_width":1040}"#).unwrap();
        let loaded = load_prefs(&state_file);
        assert!(loaded.launch_bias_on_start);
        assert!(loaded.auto_switch);

        // Explicit false round-trips
        let mut p = loaded;
        p.launch_bias_on_start = false;
        save_prefs(&state_file, &p).unwrap();
        assert!(!load_prefs(&state_file).launch_bias_on_start);

        // Explicit true round-trips
        p.launch_bias_on_start = true;
        save_prefs(&state_file, &p).unwrap();
        assert!(load_prefs(&state_file).launch_bias_on_start);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_design_system_prefs_defaults_and_roundtrip() {
        let expected_theme = if cfg!(windows) {
            ThemeMode::Dark
        } else {
            ThemeMode::System
        };
        let defaults = UserPrefs::default();
        assert_eq!(defaults.theme_mode, expected_theme);
        assert_eq!(defaults.hover_help_delay, HoverHelpDelay::FiveSeconds);
        assert_eq!(defaults.hover_help_delay.as_ms(), 5000);
        assert_eq!(defaults.practice_hub_tab, PracticeHubTab::Routines);

        let dir = mk_temp_dir("design_system_prefs");
        let state_file = dir.join("state.json");

        // Legacy file without new keys gets defaults
        fs::write(&state_file, r#"{"auto_switch":true}"#).unwrap();
        let legacy = load_prefs(&state_file);
        assert_eq!(legacy.theme_mode, expected_theme);
        assert_eq!(legacy.hover_help_delay, HoverHelpDelay::FiveSeconds);
        assert_eq!(legacy.practice_hub_tab, PracticeHubTab::Routines);

        // Numeric ms values are also accepted
        fs::write(&state_file, r#"{"hover_help_delay":2000}"#).unwrap();
        assert_eq!(
            load_prefs(&state_file).hover_help_delay,
            HoverHelpDelay::TwoSeconds
        );
        fs::write(&state_file, r#"{"hover_help_delay":0}"#).unwrap();
        assert_eq!(
            load_prefs(&state_file).hover_help_delay,
            HoverHelpDelay::Off
        );

        // Explicit round-trip
        let mut p = legacy;
        p.theme_mode = ThemeMode::Light;
        p.hover_help_delay = HoverHelpDelay::TwoSeconds;
        p.practice_hub_tab = PracticeHubTab::Licks;
        save_prefs(&state_file, &p).unwrap();
        let loaded = load_prefs(&state_file);
        assert_eq!(loaded.theme_mode, ThemeMode::Light);
        assert_eq!(loaded.hover_help_delay, HoverHelpDelay::TwoSeconds);
        assert_eq!(loaded.practice_hub_tab, PracticeHubTab::Licks);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_user_prefs_metronome_roundtrip_legacy_and_clamping() {
        let dir = mk_temp_dir("metronome");
        let state_file = dir.join("state.json");

        // Defaults when missing
        let missing = load_prefs(&state_file);
        assert_eq!(missing.metronome_volume, DEFAULT_METRO_VOL);
        assert_eq!(missing.metronome_sound, MetronomeSound::Woodblock);

        // Round-trip every preset with volume
        for (idx, &sound) in MetronomeSound::ALL.iter().enumerate() {
            let prefs = UserPrefs {
                metronome_volume: 20 + idx as i32 * 15,
                metronome_sound: sound,
                ..UserPrefs::default()
            };
            save_prefs(&state_file, &prefs).unwrap();
            let loaded = load_prefs(&state_file);
            assert_eq!(loaded.metronome_sound, sound);
            assert_eq!(loaded.metronome_volume, prefs.metronome_volume);
        }

        // Clamping on save and load
        save_prefs(
            &state_file,
            &UserPrefs {
                metronome_volume: 145,
                metronome_sound: MetronomeSound::Cowbell,
                ..UserPrefs::default()
            },
        )
        .unwrap();
        assert_eq!(load_prefs(&state_file).metronome_volume, 100);
        assert_eq!(
            load_prefs(&state_file).metronome_sound,
            MetronomeSound::Cowbell
        );

        save_prefs(
            &state_file,
            &UserPrefs {
                metronome_volume: -12,
                metronome_sound: MetronomeSound::Rimshot,
                ..UserPrefs::default()
            },
        )
        .unwrap();
        assert_eq!(load_prefs(&state_file).metronome_volume, 0);
        assert_eq!(
            load_prefs(&state_file).metronome_sound,
            MetronomeSound::Rimshot
        );

        // Legacy state.json missing metronome_sound defaults safely to Woodblock
        fs::write(
            &state_file,
            r#"{"auto_switch":true,"card_width":900,"card_height":600,"metronome_volume":150}"#,
        )
        .unwrap();
        let legacy = load_prefs(&state_file);
        assert!(legacy.auto_switch);
        assert_eq!(legacy.card_width, 900);
        assert_eq!(legacy.metronome_volume, 100);
        assert_eq!(legacy.metronome_sound, MetronomeSound::Woodblock);

        // Unknown metronome_sound falls back to Woodblock
        fs::write(
            &state_file,
            r#"{"metronome_volume":-5,"metronome_sound":"laser_cat"}"#,
        )
        .unwrap();
        let unknown = load_prefs(&state_file);
        assert_eq!(unknown.metronome_volume, 0);
        assert_eq!(unknown.metronome_sound, MetronomeSound::Woodblock);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_user_prefs_loop_count_in_roundtrip_and_legacy_default() {
        let dir = mk_temp_dir("loop_count_in");
        let state_file = dir.join("state.json");

        // Missing file defaults both flags to false
        let missing = load_prefs(&state_file);
        assert!(!missing.loop_count_in);
        assert!(!missing.loop_silent_count_in);

        // Legacy state.json missing both keys defaults safely to false
        fs::write(
            &state_file,
            r#"{"auto_switch":true,"card_width":920,"card_height":600,"metronome_volume":75,"metronome_sound":"cowbell"}"#,
        )
        .unwrap();
        let legacy = load_prefs(&state_file);
        assert!(legacy.auto_switch);
        assert_eq!(legacy.metronome_sound, MetronomeSound::Cowbell);
        assert!(!legacy.loop_count_in);
        assert!(!legacy.loop_silent_count_in);

        // Round-trip all combinations
        for &(ci, sci) in &[(true, false), (true, true), (false, true), (false, false)] {
            let prefs = UserPrefs {
                loop_count_in: ci,
                loop_silent_count_in: sci,
                ..UserPrefs::default()
            };
            save_prefs(&state_file, &prefs).unwrap();
            let loaded = load_prefs(&state_file);
            assert_eq!(loaded.loop_count_in, ci);
            assert_eq!(loaded.loop_silent_count_in, sci);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_user_prefs_last_preset_set_id_roundtrip_and_legacy_default() {
        let dir = mk_temp_dir("last_preset_set_id");
        let state_file = dir.join("state.json");

        assert_eq!(UserPrefs::default().last_preset_set_id, "");
        fs::write(
            &state_file,
            r#"{"last_song":"pneuma","last_preset_uuid":"u1"}"#,
        )
        .unwrap();
        let legacy = load_prefs(&state_file);
        assert_eq!(legacy.last_song, "pneuma");
        assert_eq!(legacy.last_preset_uuid, "u1");
        assert_eq!(legacy.last_preset_set_id, "");

        let prefs = UserPrefs {
            last_song: "pneuma".to_string(),
            last_preset_uuid: String::new(),
            last_preset_set_id: "auto:u1,u2".to_string(),
            ..UserPrefs::default()
        };
        save_prefs(&state_file, &prefs).unwrap();
        let reloaded = load_prefs(&state_file);
        assert_eq!(reloaded.last_preset_set_id, "auto:u1,u2");
        assert_eq!(reloaded.last_preset_uuid, "");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_save_prefs_reports_write_failure() {
        let dir = mk_temp_dir("write_failure");
        // Point state_file at an existing directory so atomic rename always fails with EISDIR.
        let dir_as_file = dir.join("state.json");
        fs::create_dir_all(&dir_as_file).unwrap();

        let err = save_prefs(&dir_as_file, &UserPrefs::default())
            .expect_err("saving prefs over a directory must return Err");
        assert!(
            !err.to_string().is_empty(),
            "error message should be descriptive"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_practice_latency_ms_default_legacy_roundtrip_clamping_and_auto_policy() {
        let dir = mk_temp_dir("practice_latency");
        let state_file = dir.join("state.json");

        assert_eq!(
            UserPrefs::default().practice_latency_ms,
            DEFAULT_PRACTICE_LATENCY_MS
        );
        assert_eq!(DEFAULT_PRACTICE_LATENCY_MS, 0);

        // Missing file defaults to 0
        assert_eq!(load_prefs(&state_file).practice_latency_ms, 0);

        // Legacy state.json missing practice_latency_ms defaults to 0
        fs::write(&state_file, r#"{"auto_switch":true,"card_width":920}"#).unwrap();
        let legacy = load_prefs(&state_file);
        assert!(legacy.auto_switch);
        assert_eq!(legacy.practice_latency_ms, 0);

        // Round-trip negative, zero, and positive values
        for ms in [-100, -37, 0, 14, 100] {
            let prefs = UserPrefs {
                practice_latency_ms: ms,
                ..UserPrefs::default()
            };
            save_prefs(&state_file, &prefs).unwrap();
            assert_eq!(load_prefs(&state_file).practice_latency_ms, ms);
        }

        // Clamping on save
        save_prefs(
            &state_file,
            &UserPrefs {
                practice_latency_ms: 250,
                ..UserPrefs::default()
            },
        )
        .unwrap();
        assert_eq!(load_prefs(&state_file).practice_latency_ms, 100);

        save_prefs(
            &state_file,
            &UserPrefs {
                practice_latency_ms: -250,
                ..UserPrefs::default()
            },
        )
        .unwrap();
        assert_eq!(load_prefs(&state_file).practice_latency_ms, -100);

        // Clamping on load
        fs::write(&state_file, r#"{"practice_latency_ms":180}"#).unwrap();
        assert_eq!(load_prefs(&state_file).practice_latency_ms, 100);
        fs::write(&state_file, r#"{"practice_latency_ms":-180}"#).unwrap();
        assert_eq!(load_prefs(&state_file).practice_latency_ms, -100);

        // Standalone auto_apply_practice_latency policy helper
        assert_eq!(auto_apply_practice_latency(0, 32), Some(32));
        assert_eq!(auto_apply_practice_latency(0, 150), Some(100));
        assert_eq!(auto_apply_practice_latency(0, -150), Some(-100));
        assert_eq!(auto_apply_practice_latency(12, 32), None);

        // Auto calibration updates default ONLY when practice_latency_ms == 0
        let mut p = UserPrefs::default();
        assert!(p.apply_auto_practice_latency(32));
        assert_eq!(p.practice_latency_ms, 32);

        // Subsequent Auto does NOT overwrite non-zero default
        assert!(!p.apply_auto_practice_latency(-15));
        assert_eq!(p.practice_latency_ms, 32);

        // Manual stepper always updates and clamps
        assert_eq!(p.apply_manual_practice_latency(-140), -100);
        assert_eq!(p.practice_latency_ms, -100);
        assert_eq!(p.apply_manual_practice_latency(0), 0);
        assert_eq!(p.practice_latency_ms, 0);

        // Once manually reset to 0, Auto may update it again (with clamping)
        assert!(p.apply_auto_practice_latency(150));
        assert_eq!(p.practice_latency_ms, 100);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_metronome_offset_ms_roundtrip_legacy_and_clamp() {
        let dir = mk_temp_dir("metro_offset");
        let state_file = dir.join("state.json");
        assert_eq!(UserPrefs::default().metronome_offset_ms, 0);
        assert_eq!(load_prefs(&state_file).metronome_offset_ms, 0);

        fs::write(&state_file, r#"{"metronome_volume":50}"#).unwrap();
        assert_eq!(load_prefs(&state_file).metronome_offset_ms, 0);

        for ms in [-2000, -120, 0, 80, 2000] {
            save_prefs(
                &state_file,
                &UserPrefs {
                    metronome_offset_ms: ms,
                    ..UserPrefs::default()
                },
            )
            .unwrap();
            assert_eq!(load_prefs(&state_file).metronome_offset_ms, ms);
        }

        save_prefs(
            &state_file,
            &UserPrefs {
                metronome_offset_ms: 5000,
                ..UserPrefs::default()
            },
        )
        .unwrap();
        assert_eq!(load_prefs(&state_file).metronome_offset_ms, 2000);

        fs::write(&state_file, r#"{"metronome_offset_ms":-5000}"#).unwrap();
        assert_eq!(load_prefs(&state_file).metronome_offset_ms, -2000);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_routine_prefs_defaults_legacy_and_roundtrip() {
        let dir = mk_temp_dir("routine_prefs");
        let state_file = dir.join("state.json");

        assert!(UserPrefs::default().routine_cue_chime);
        assert_eq!(UserPrefs::default().last_routine_id, "");

        // Missing file defaults cleanly
        let missing = load_prefs(&state_file);
        assert!(missing.routine_cue_chime);
        assert_eq!(missing.last_routine_id, "");

        // Legacy state.json missing both keys preserves backward compatibility
        fs::write(&state_file, r#"{"auto_switch":true,"last_song":"pneuma"}"#).unwrap();
        let legacy = load_prefs(&state_file);
        assert!(legacy.auto_switch);
        assert_eq!(legacy.last_song, "pneuma");
        assert!(legacy.routine_cue_chime);
        assert_eq!(legacy.last_routine_id, "");

        // Explicit values round-trip
        let prefs = UserPrefs {
            routine_cue_chime: false,
            last_routine_id: "routine-42".to_string(),
            ..UserPrefs::default()
        };
        save_prefs(&state_file, &prefs).unwrap();
        let reloaded = load_prefs(&state_file);
        assert!(!reloaded.routine_cue_chime);
        assert_eq!(reloaded.last_routine_id, "routine-42");

        // JSON keys match exact spec
        let raw_json: Value =
            serde_json::from_str(&fs::read_to_string(&state_file).unwrap()).unwrap();
        assert_eq!(raw_json["routine_cue_chime"], false);
        assert_eq!(raw_json["last_routine_id"], "routine-42");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_repertoire_sort_pref_roundtrip_default_and_unknown_fallback() {
        let dir = mk_temp_dir("repertoire_sort");
        let state_file = dir.join("state.json");

        assert_eq!(
            UserPrefs::default().repertoire_sort,
            RepertoireSort::Suggested
        );

        // Missing file defaults to Suggested
        assert_eq!(
            load_prefs(&state_file).repertoire_sort,
            RepertoireSort::Suggested
        );

        // Missing key in existing state.json defaults to Suggested
        fs::write(&state_file, r#"{"auto_switch":true,"card_width":920}"#).unwrap();
        let legacy = load_prefs(&state_file);
        assert!(legacy.auto_switch);
        assert_eq!(legacy.repertoire_sort, RepertoireSort::Suggested);

        // Round-trip all variants
        for sort in [
            RepertoireSort::Suggested,
            RepertoireSort::Weakest,
            RepertoireSort::Title,
        ] {
            let prefs = UserPrefs {
                repertoire_sort: sort,
                ..UserPrefs::default()
            };
            save_prefs(&state_file, &prefs).unwrap();
            assert_eq!(load_prefs(&state_file).repertoire_sort, sort);
        }

        // Unknown string falls back to Suggested
        fs::write(&state_file, r#"{"repertoire_sort":"mystery_mode"}"#).unwrap();
        assert_eq!(
            load_prefs(&state_file).repertoire_sort,
            RepertoireSort::Suggested
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_recall_prefs_defaults_legacy_roundtrip_and_fallbacks() {
        let dir = mk_temp_dir("recall_prefs");
        let state_file = dir.join("state.json");

        let def = UserPrefs::default();
        assert!(def.recall_enabled);
        assert_eq!(def.recall_duration_mins, 5);
        assert_eq!(def.recall_export_format, RecallExportFormat::Flac);
        assert_eq!(def.recall_export_dir, "");

        // Legacy state.json missing all recall keys defaults cleanly.
        fs::write(&state_file, r#"{"auto_switch":true,"last_song":"pneuma"}"#).unwrap();
        let legacy = load_prefs(&state_file);
        assert!(legacy.auto_switch);
        assert!(legacy.recall_enabled);
        assert_eq!(legacy.recall_duration_mins, 5);
        assert_eq!(legacy.recall_export_format, RecallExportFormat::Flac);
        assert_eq!(legacy.recall_export_dir, "");

        // Round-trip explicit values.
        let prefs = UserPrefs {
            recall_enabled: false,
            recall_duration_mins: 10,
            recall_export_format: RecallExportFormat::Wav,
            recall_export_dir: "~/Music/recalls".to_string(),
            ..UserPrefs::default()
        };
        save_prefs(&state_file, &prefs).unwrap();
        let loaded = load_prefs(&state_file);
        assert!(!loaded.recall_enabled);
        assert_eq!(loaded.recall_duration_mins, 10);
        assert_eq!(loaded.recall_export_format, RecallExportFormat::Wav);
        assert_eq!(loaded.recall_export_dir, "~/Music/recalls");

        // Invalid duration & unknown format fall back safely.
        fs::write(
            &state_file,
            r#"{"recall_duration_mins":7,"recall_export_format":"ogg"}"#,
        )
        .unwrap();
        let fallback = load_prefs(&state_file);
        assert_eq!(fallback.recall_duration_mins, 5);
        assert_eq!(fallback.recall_export_format, RecallExportFormat::Flac);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_bias_output_sink_defaults_and_roundtrips() {
        let dir = mk_temp_dir("bias_output_sink");
        let state_file = dir.join("state.json");

        assert_eq!(UserPrefs::default().bias_output_sink, "");

        fs::write(&state_file, r#"{"auto_switch":true,"last_song":"schism"}"#).unwrap();
        assert_eq!(load_prefs(&state_file).bias_output_sink, "");

        let prefs = UserPrefs {
            bias_output_sink: "alsa_output.pci-0000_06_00.1.hdmi-stereo".to_string(),
            ..UserPrefs::default()
        };
        save_prefs(&state_file, &prefs).unwrap();
        assert_eq!(
            load_prefs(&state_file).bias_output_sink,
            "alsa_output.pci-0000_06_00.1.hdmi-stereo"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_tab_archive_dir_defaults_roundtrips_and_clears() {
        let dir = mk_temp_dir("tab_archive_dir");
        let state_file = dir.join("state.json");

        assert_eq!(UserPrefs::default().tab_archive_dir, "");

        fs::write(&state_file, r#"{"auto_switch":true,"last_song":"schism"}"#).unwrap();
        assert_eq!(load_prefs(&state_file).tab_archive_dir, "");

        let prefs = UserPrefs {
            tab_archive_dir: "/home/user/Documents/Tabs".to_string(),
            ..UserPrefs::default()
        };
        save_prefs(&state_file, &prefs).unwrap();
        assert_eq!(
            load_prefs(&state_file).tab_archive_dir,
            "/home/user/Documents/Tabs"
        );

        let cleared = UserPrefs {
            tab_archive_dir: String::new(),
            ..prefs
        };
        save_prefs(&state_file, &cleared).unwrap();
        assert_eq!(load_prefs(&state_file).tab_archive_dir, "");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_custom_tunings_roundtrip_dedup_and_malformed_entries() {
        let dir = mk_temp_dir("custom_tunings");
        let state_file = dir.join("state.json");

        fs::write(
            &state_file,
            r#"{
                "custom_tunings": [
                    { "name": "  Tool Drop D  ", "tuning_midi": [43, 38, 33, 26] },
                    { "name": "tool drop d", "tuning_midi": [43, 38, 33, 25] },
                    { "name": "   ", "tuning_midi": [43, 38, 33, 28] },
                    { "name": "Too Few", "tuning_midi": [43, 38] },
                    { "name": "Too High", "tuning_midi": [73, 59, 55, 50] },
                    { "name": 123, "tuning_midi": [43, 38, 33, 28] },
                    { "name": "Baritone B", "tuning_midi": [59, 54, 50, 45, 40, 35] }
                ]
            }"#,
        )
        .unwrap();

        let mut loaded = load_prefs(&state_file);
        assert_eq!(loaded.custom_tunings.len(), 2);
        assert_eq!(loaded.custom_tunings[0].name, "Tool Drop D");
        assert_eq!(loaded.custom_tunings[0].tuning_midi, vec![43, 38, 33, 25]);
        assert_eq!(loaded.custom_tunings[1].name, "Baritone B");

        assert!(upsert_custom_tuning_in(
            &mut loaded.custom_tunings,
            CustomTuning {
                name: " Open C ".to_string(),
                tuning_midi: vec![64, 60, 55, 48, 43, 36],
            }
        ));
        assert!(!upsert_custom_tuning_in(
            &mut loaded.custom_tunings,
            CustomTuning {
                name: "Bad".to_string(),
                tuning_midi: vec![10, 20, 30, 40],
            }
        ));
        save_prefs(&state_file, &loaded).unwrap();
        let reloaded = load_prefs(&state_file);
        assert_eq!(reloaded.custom_tunings.len(), 3);

        let mut removed = reloaded;
        assert!(remove_custom_tuning_in(
            &mut removed.custom_tunings,
            "open c"
        ));
        assert!(!remove_custom_tuning_in(
            &mut removed.custom_tunings,
            "missing"
        ));
        assert_eq!(removed.custom_tunings.len(), 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_tuner_tuning_and_hover_dropdowns_defaults_validation_roundtrip() {
        let defaults = UserPrefs::default();
        assert_eq!(defaults.tuner_tuning_midi, vec![43, 38, 33, 28]);
        assert!(!defaults.tuner_fold_octaves);
        assert!(defaults.hover_dropdowns);

        let dir = mk_temp_dir("tuner_tuning_and_hover");
        let state_file = dir.join("state.json");

        // Missing keys default cleanly.
        fs::write(&state_file, r#"{}"#).unwrap();
        let legacy = load_prefs(&state_file);
        assert_eq!(legacy.tuner_tuning_midi, vec![43, 38, 33, 28]);
        assert!(!legacy.tuner_fold_octaves);
        assert!(legacy.hover_dropdowns);

        // Invalid tuner_tuning_midi falls back to default.
        fs::write(
            &state_file,
            r#"{"tuner_tuning_midi":[43,38],"tuner_fold_octaves":true,"hover_dropdowns":false}"#,
        )
        .unwrap();
        let bad_len = load_prefs(&state_file);
        assert_eq!(bad_len.tuner_tuning_midi, vec![43, 38, 33, 28]);
        assert!(bad_len.tuner_fold_octaves);
        assert!(!bad_len.hover_dropdowns);

        fs::write(&state_file, r#"{"tuner_tuning_midi":[73,59,55,50]}"#).unwrap();
        assert_eq!(
            load_prefs(&state_file).tuner_tuning_midi,
            vec![43, 38, 33, 28]
        );

        // Valid values roundtrip.
        let prefs = UserPrefs {
            tuner_tuning_midi: vec![64, 59, 55, 50, 45, 38],
            tuner_fold_octaves: true,
            hover_dropdowns: false,
            ..Default::default()
        };
        save_prefs(&state_file, &prefs).unwrap();
        let reloaded = load_prefs(&state_file);
        assert_eq!(reloaded.tuner_tuning_midi, vec![64, 59, 55, 50, 45, 38]);
        assert!(reloaded.tuner_fold_octaves);
        assert!(!reloaded.hover_dropdowns);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn instrument_detection_prefs_migrate_legacy_tuning_and_roundtrip() {
        let dir = mk_temp_dir("inst_detect");
        let state_file = dir.join("state.json");

        // Legacy 6-string tuner_tuning_midi migrates into guitar slot, bass gets default.
        fs::write(&state_file, r#"{"tuner_tuning_midi":[62,57,53,48,43,36]}"#).unwrap();
        let migrated = load_prefs(&state_file);
        assert!(!migrated.instrument_detection_enabled);
        assert!(migrated.focusrite_auto_inst_air);
        assert_eq!(
            migrated.tuner_tuning_guitar_midi,
            vec![62, 57, 53, 48, 43, 36]
        );
        assert_eq!(migrated.tuner_tuning_bass_midi, vec![43, 38, 33, 28]);

        // Full round-trip including per-instrument last presets.
        let prefs = UserPrefs {
            instrument_detection_enabled: true,
            focusrite_auto_inst_air: false,
            tuner_tuning_bass_midi: vec![43, 38, 33, 26],
            tuner_tuning_guitar_midi: vec![64, 59, 55, 50, 45, 38],
            last_preset_bass_uuid: "uuid-bass".into(),
            last_preset_guitar_uuid: "uuid-gtr".into(),
            ..Default::default()
        };
        save_prefs(&state_file, &prefs).unwrap();
        let reloaded = load_prefs(&state_file);
        assert!(reloaded.instrument_detection_enabled);
        assert!(!reloaded.focusrite_auto_inst_air);
        assert_eq!(reloaded.tuner_tuning_bass_midi, vec![43, 38, 33, 26]);
        assert_eq!(
            reloaded.tuner_tuning_guitar_midi,
            vec![64, 59, 55, 50, 45, 38]
        );
        assert_eq!(reloaded.last_preset_bass_uuid, "uuid-bass");
        assert_eq!(reloaded.last_preset_guitar_uuid, "uuid-gtr");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_rec_dry_monitor_pref_default_and_roundtrip() {
        let dir = mk_temp_dir("rec_dry_monitor");
        let state_file = dir.join("state.json");
        assert!(UserPrefs::default().rec_dry_monitor);

        fs::write(&state_file, "{}").unwrap();
        assert!(load_prefs(&state_file).rec_dry_monitor);

        let prefs_off = UserPrefs {
            rec_dry_monitor: false,
            ..Default::default()
        };
        save_prefs(&state_file, &prefs_off).unwrap();
        assert!(!load_prefs(&state_file).rec_dry_monitor);

        let prefs_on = UserPrefs {
            rec_dry_monitor: true,
            ..Default::default()
        };
        save_prefs(&state_file, &prefs_on).unwrap();
        assert!(load_prefs(&state_file).rec_dry_monitor);

        let _ = fs::remove_dir_all(&dir);
    }
}
