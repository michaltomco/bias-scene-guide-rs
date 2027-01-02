//! One metric bar (or a configured number of beats) leading into a playback target.
//! Availability and seek positions use Song time. Only PCM offsets and wall
//! duration account for speed, since the Play clock already advances at speed.

use crate::click_audio::SAMPLE_RATE;
use crate::tab_timing::{BeatEvent, TabTimingMap, normalize_tempo};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CountInMode {
    PreRoll,
    Silent,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CountInPlan {
    pub mode: CountInMode,
    pub auto_fallback_silent: bool,
    pub target_s: f64,
    /// Initial Song position. Silent cues pause directly at the target.
    pub pre_roll_start_s: f64,
    pub duration_song_s: f64,
    pub duration_wall_s: f64,
    pub total_frames: usize,
    /// PCM offsets from cue start, rounded independently to avoid drift.
    pub beat_frames: Vec<usize>,
    /// Absolute Song timestamps in PreRoll and zero-based Song time in Silent.
    pub beats: Vec<BeatEvent>,
}

impl CountInPlan {
    /// Accept a complete matching set of drum onsets without moving the bar
    /// boundaries. A different meter or tempo before the target cannot replace it.
    pub fn with_onsets(mut self, onsets: &[BeatEvent]) -> Self {
        if self.mode == CountInMode::Silent {
            return self;
        }
        let tolerance = (self.duration_song_s / self.beats.len() as f64 * 0.25).min(0.04);
        let start = onsets.partition_point(|beat| beat.time_s < self.pre_roll_start_s);
        let end = onsets.partition_point(|beat| beat.time_s < self.target_s - tolerance);
        let Some(candidates) = onsets.get(start..end) else {
            return self;
        };
        if candidates.len() == self.beats.len()
            && candidates
                .iter()
                .zip(&self.beats)
                .all(|(a, b)| (a.time_s - b.time_s).abs() <= tolerance)
        {
            for (beat, candidate) in self.beats.iter_mut().zip(candidates) {
                beat.time_s = candidate.time_s;
            }
            self.beat_frames = self
                .beats
                .iter()
                .map(|beat| {
                    ((beat.time_s - self.pre_roll_start_s) * self.duration_wall_s
                        / self.duration_song_s
                        * SAMPLE_RATE as f64)
                        .round() as usize
                })
                .collect();
        }
        self
    }

    pub fn beat_number_at(&self, elapsed_song_s: f64) -> Option<usize> {
        if !(0.0..self.duration_song_s).contains(&elapsed_song_s) {
            return None;
        }
        let origin = if self.mode == CountInMode::PreRoll {
            self.pre_roll_start_s
        } else {
            0.0
        };
        Some(
            self.beats
                .partition_point(|b| b.time_s <= origin + elapsed_song_s)
                .max(1),
        )
    }
}

#[derive(Clone, Debug)]
pub enum BeatSource {
    Tabs(TabTimingMap),
    Constant {
        bpm: f64,
        numerator: usize,
        denominator: usize,
    },
}

impl BeatSource {
    pub fn from_timing(timing: &TabTimingMap, fallback_bpm: f64) -> Self {
        if timing.slots().is_empty() {
            Self::common_time(fallback_bpm)
        } else {
            Self::Tabs(timing.clone())
        }
    }

    pub fn common_time(bpm: f64) -> Self {
        Self::Constant {
            bpm,
            numerator: 4,
            denominator: 4,
        }
    }

    pub fn plan(
        &self,
        target_s: f64,
        available_song_s: f64,
        silent: bool,
        speed: f64,
        beat_override: Option<usize>,
    ) -> CountInPlan {
        let (count, interval) = match *self {
            Self::Tabs(ref map) => map
                .metric_beat_at(target_s)
                .unwrap_or((4, 60.0 / crate::tab_timing::DEFAULT_TEMPO)),
            Self::Constant {
                bpm,
                numerator,
                denominator,
            } => (
                numerator.max(1),
                60.0 / normalize_tempo(bpm) * 4.0 / denominator.max(1) as f64,
            ),
        };
        let count = beat_override.unwrap_or(count).max(1);
        let speed = if speed.is_finite() && speed > 0.0 {
            speed
        } else {
            1.0
        };
        let frames = |offset: f64| (offset / speed * SAMPLE_RATE as f64).round() as usize;
        let duration_song_s = count as f64 * interval;
        let target_s = target_s.max(0.0);
        let auto_fallback_silent =
            !silent && available_song_s.max(0.0).min(target_s) + 1e-9 < duration_song_s;
        let (mode, pre_roll_start_s, origin) = if silent || auto_fallback_silent {
            (CountInMode::Silent, target_s, 0.0)
        } else {
            let seek = (target_s - duration_song_s).max(0.0);
            (CountInMode::PreRoll, seek, seek)
        };
        CountInPlan {
            mode,
            target_s,
            auto_fallback_silent,
            pre_roll_start_s,
            duration_song_s,
            duration_wall_s: duration_song_s / speed,
            total_frames: frames(duration_song_s),
            beat_frames: (0..count).map(|i| frames(i as f64 * interval)).collect(),
            beats: (0..count)
                .map(|i| BeatEvent {
                    time_s: origin + i as f64 * interval,
                    accent: i == 0,
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn song_without_tabs_counts_four_beats_at_fallback_tempo() {
        let plan = BeatSource::common_time(0.0).plan(2.0, 2.0, false, 1.0, None);
        assert_eq!(plan.mode, CountInMode::PreRoll);
        assert_eq!(plan.duration_song_s, 2.0);
        assert_eq!(plan.pre_roll_start_s, 0.0);
        assert_eq!(
            plan.beats.iter().map(|b| b.time_s).collect::<Vec<_>>(),
            [0.0, 0.5, 1.0, 1.5]
        );
    }

    #[test]
    fn target_bar_controls_meter_and_tempo_even_near_its_end() {
        let timing =
            crate::tab_timing::test_timing(0.0, &[(1, 4, 4), (2, 3, 4), (3, 6, 8), (4, 4, 4)])
                .synced(
                    &[
                        crate::tab_timing::SyncAnchor {
                            bar: 3,
                            pass: 1,
                            time: 3.5,
                        },
                        crate::tab_timing::SyncAnchor {
                            bar: 4,
                            pass: 1,
                            time: 6.5,
                        },
                    ],
                    0.0,
                );
        let source = BeatSource::from_timing(&timing, 90.0);
        let waltz = source.plan(3.49, 3.49, false, 1.0, None);
        assert_eq!(waltz.beats.len(), 3);
        assert_eq!(waltz.duration_song_s, 1.5);
        let six = source.plan(3.5, 3.5, false, 1.0, None);
        assert_eq!(six.beats.len(), 6);
        assert_eq!(six.duration_song_s, 3.0);
        assert_eq!(six.beats[1].time_s, 1.0);
    }

    #[test]
    fn recording_override_counts_eighths_at_playback_speed() {
        let source = BeatSource::Constant {
            bpm: 120.0,
            numerator: 6,
            denominator: 8,
        };
        let plan = source.plan(8.0, 1.0, false, 1.5, Some(4));
        assert_eq!(plan.mode, CountInMode::PreRoll);
        assert_eq!(plan.duration_song_s, 1.0);
        assert_eq!(plan.duration_wall_s, 2.0 / 3.0);
        assert_eq!(plan.total_frames, 32000);
        assert_eq!(plan.beat_frames, [0, 8000, 16000, 24000]);
        let slow = source.plan(8.0, 1.5, false, 0.5, None);
        assert_eq!(slow.mode, CountInMode::PreRoll);
        assert_eq!(slow.total_frames, 144000);
        assert_eq!(slow.beat_frames, [0, 24000, 48000, 72000, 96000, 120000]);
    }

    #[test]
    fn silent_preference_and_short_local_audio_share_a_zero_based_clock() {
        let source = BeatSource::common_time(150.0);
        for (target, available, silent) in [(8.0, 8.0, true), (8.0, 1.59, false), (0.0, 0.0, false)]
        {
            let plan = source.plan(target, available, silent, 1.5, None);
            assert_eq!(plan.mode, CountInMode::Silent);
            assert_eq!(plan.auto_fallback_silent, !silent);
            assert_eq!(plan.pre_roll_start_s, target);
            assert_eq!(
                plan.beats[0],
                BeatEvent {
                    time_s: 0.0,
                    accent: true
                }
            );
            assert_eq!(
                plan.beats[1],
                BeatEvent {
                    time_s: 0.4,
                    accent: false
                }
            );
            assert_eq!(plan.beat_number_at(0.39), Some(1));
            assert_eq!(plan.beat_number_at(0.4), Some(2));
            assert_eq!(plan.beat_number_at(1.6), None);
        }
    }

    #[test]
    fn pre_roll_accepts_only_refinements_close_to_target_metric_beats() {
        let source = BeatSource::common_time(120.0);
        let beats = [0.05, 0.52, 1.01, 1.49, 2.02].map(|time_s| BeatEvent {
            time_s,
            accent: time_s == 0.05,
        });
        let plan = source
            .plan(2.02, 2.02, false, 1.0, None)
            .with_onsets(&beats);
        assert_eq!(plan.beats, beats[..4]);
        assert_eq!(plan.beat_frames, [1440, 24000, 47520, 70560]);
        assert_eq!(plan.total_frames, 96000);
        assert_eq!(plan.beat_number_at(0.47), Some(1));
        let fast = BeatSource::common_time(240.0).plan(2.02, 2.02, false, 1.0, None);
        assert_eq!(fast.clone().with_onsets(&beats), fast);
    }
}
