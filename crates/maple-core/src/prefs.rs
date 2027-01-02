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

/// Core domain preferences owned and round-tripped by `AppState`.
/// Pure UI-chrome fields (`card_width`, `card_height`, `theme_mode`,
/// `hover_help_delay`, `hover_dropdowns`, `repertoire_sort`, `practice_hub_tab`)
/// and shell-only fields stay on `UserPrefs` / the GTK shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CorePrefs {
    pub auto_switch: bool,
    pub last_song: String,
    pub last_preset_uuid: String,
    pub last_preset_set_id: String,
    pub last_preset_bass_uuid: String,
    pub last_preset_guitar_uuid: String,
    pub rec_input_port: String,
    pub bias_output_sink: String,
    pub midi_output_port: String,
    pub metronome_volume: i32,
    pub metronome_sound: MetronomeSound,
    pub metronome_offset_ms: i32,
    pub loop_count_in: bool,
    pub loop_silent_count_in: bool,
    pub routine_cue_chime: bool,
    pub last_routine_id: String,
    pub custom_tunings: Vec<CustomTuning>,
    pub tuner_tuning_midi: Vec<i32>,
    pub tuner_tuning_bass_midi: Vec<i32>,
    pub tuner_tuning_guitar_midi: Vec<i32>,
    pub tuner_fold_octaves: bool,
    pub instrument_detection_enabled: bool,
    pub focusrite_auto_inst_air: bool,
}

impl UserPrefs {
    pub fn core_prefs(&self) -> CorePrefs {
        CorePrefs {
            auto_switch: self.auto_switch,
            last_song: self.last_song.clone(),
            last_preset_uuid: self.last_preset_uuid.clone(),
            last_preset_set_id: self.last_preset_set_id.clone(),
            last_preset_bass_uuid: self.last_preset_bass_uuid.clone(),
            last_preset_guitar_uuid: self.last_preset_guitar_uuid.clone(),
            rec_input_port: self.rec_input_port.clone(),
            bias_output_sink: self.bias_output_sink.clone(),
            midi_output_port: self.midi_output_port.clone(),
            metronome_volume: self.metronome_volume,
            metronome_sound: self.metronome_sound,
            metronome_offset_ms: self.metronome_offset_ms,
            loop_count_in: self.loop_count_in,
            loop_silent_count_in: self.loop_silent_count_in,
            routine_cue_chime: self.routine_cue_chime,
            last_routine_id: self.last_routine_id.clone(),
            custom_tunings: self.custom_tunings.clone(),
            tuner_tuning_midi: self.tuner_tuning_midi.clone(),
            tuner_tuning_bass_midi: self.tuner_tuning_bass_midi.clone(),
            tuner_tuning_guitar_midi: self.tuner_tuning_guitar_midi.clone(),
            tuner_fold_octaves: self.tuner_fold_octaves,
            instrument_detection_enabled: self.instrument_detection_enabled,
            focusrite_auto_inst_air: self.focusrite_auto_inst_air,
        }
    }

    pub fn apply_core_prefs(&mut self, core: &CorePrefs) {
        self.auto_switch = core.auto_switch;
        self.last_song = core.last_song.clone();
        self.last_preset_uuid = core.last_preset_uuid.clone();
        self.last_preset_set_id = core.last_preset_set_id.clone();
        self.last_preset_bass_uuid = core.last_preset_bass_uuid.clone();
        self.last_preset_guitar_uuid = core.last_preset_guitar_uuid.clone();
        self.rec_input_port = core.rec_input_port.clone();
        self.bias_output_sink = core.bias_output_sink.clone();
        self.midi_output_port = core.midi_output_port.clone();
        self.metronome_volume = core.metronome_volume;
        self.metronome_sound = core.metronome_sound;
        self.metronome_offset_ms = core.metronome_offset_ms;
        self.loop_count_in = core.loop_count_in;
        self.loop_silent_count_in = core.loop_silent_count_in;
        self.routine_cue_chime = core.routine_cue_chime;
        self.last_routine_id = core.last_routine_id.clone();
        self.custom_tunings = core.custom_tunings.clone();
        self.tuner_tuning_midi = core.tuner_tuning_midi.clone();
        self.tuner_tuning_bass_midi = core.tuner_tuning_bass_midi.clone();
        self.tuner_tuning_guitar_midi = core.tuner_tuning_guitar_midi.clone();
        self.tuner_fold_octaves = core.tuner_fold_octaves;
        self.instrument_detection_enabled = core.instrument_detection_enabled;
        self.focusrite_auto_inst_air = core.focusrite_auto_inst_air;
    }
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
#[path = "prefs_tests.rs"]
mod tests;
