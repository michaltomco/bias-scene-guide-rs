use crate::song_catalog::{MasteryState, RepertoireSongSource};
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RepertoireStatus {
    NotStarted,
    InProgress,
    Learned,
    NoLoops,
}

impl RepertoireStatus {
    pub fn label(self) -> &'static str {
        match self {
            RepertoireStatus::NotStarted => "Not Started",
            RepertoireStatus::InProgress => "In Progress",
            RepertoireStatus::Learned => "Learned",
            RepertoireStatus::NoLoops => "No loops",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RepertoireFilter {
    #[default]
    All,
    InProgress,
    Learned,
    NotStarted,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RepertoireSort {
    #[default]
    Suggested,
    Weakest,
    Title,
}

impl RepertoireSort {
    pub fn as_str(self) -> &'static str {
        match self {
            RepertoireSort::Suggested => "suggested",
            RepertoireSort::Weakest => "weakest",
            RepertoireSort::Title => "title",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "weakest" => RepertoireSort::Weakest,
            "title" => RepertoireSort::Title,
            "suggested" => RepertoireSort::Suggested,
            _ => RepertoireSort::Suggested,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RepertoireLoopRow {
    pub id: String,
    pub label: String,
    pub start_s: f64,
    pub end_s: f64,
    pub mastery: MasteryState,
    pub best_clean_speed_pct: Option<u16>,
    pub practice_time_s: u64,
    pub last_practiced_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RepertoireSongRow {
    pub slug: String,
    pub title: String,
    pub duration: f64,
    pub status: RepertoireStatus,
    pub learned_count: usize,
    pub total_loops: usize,
    pub min_best_clean_speed_pct: Option<u16>,
    pub total_practice_s: u64,
    pub last_practiced_at: Option<String>,
    pub weakest_unlearned_loop_id: Option<String>,
    pub loops: Vec<RepertoireLoopRow>,
    pub pinned_by_expansion: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepertoireQueueSeed {
    Song { song_slug: String },
    Loop { song_slug: String, loop_id: String },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepertoireViewState {
    pub filter: RepertoireFilter,
    pub sort: RepertoireSort,
    pub expanded_slug: Option<String>,
    pub pinned_expanded_slug: Option<String>,
}

impl RepertoireViewState {
    pub fn toggle_expand(&mut self, slug: &str) {
        self.pinned_expanded_slug = None;
        if self.expanded_slug.as_deref() == Some(slug) {
            self.expanded_slug = None;
        } else {
            self.expanded_slug = Some(slug.to_string());
        }
    }

    pub fn on_inline_mastery_cycled(&mut self, slug: &str) {
        if self.expanded_slug.as_deref() == Some(slug) {
            self.pinned_expanded_slug = Some(slug.to_string());
        }
    }

    pub fn set_filter(&mut self, filter: RepertoireFilter) {
        self.filter = filter;
        self.pinned_expanded_slug = None;
    }

    pub fn set_sort(&mut self, sort: RepertoireSort) {
        self.sort = sort;
        self.pinned_expanded_slug = None;
    }

    pub fn on_overlay_closed(&mut self) {
        self.pinned_expanded_slug = None;
    }
}

fn mastery_rank(m: MasteryState) -> u8 {
    match m {
        MasteryState::NotStarted => 0,
        MasteryState::InProgress => 1,
        MasteryState::Learned => 2,
    }
}

fn matches_filter(status: RepertoireStatus, filter: RepertoireFilter) -> bool {
    match filter {
        RepertoireFilter::All => true,
        RepertoireFilter::InProgress => status == RepertoireStatus::InProgress,
        RepertoireFilter::Learned => status == RepertoireStatus::Learned,
        RepertoireFilter::NotStarted => {
            status == RepertoireStatus::NotStarted || status == RepertoireStatus::NoLoops
        }
    }
}

fn cmp_title_then_slug(a: &RepertoireSongRow, b: &RepertoireSongRow) -> Ordering {
    a.title
        .to_lowercase()
        .cmp(&b.title.to_lowercase())
        .then_with(|| a.slug.cmp(&b.slug))
}

fn cmp_speed_asc_none_first(a: Option<u16>, b: Option<u16>) -> Ordering {
    a.cmp(&b)
}

fn cmp_last_practiced_oldest_first(a: Option<&str>, b: Option<&str>) -> Ordering {
    a.cmp(&b)
}

fn suggested_tier(status: RepertoireStatus) -> u8 {
    match status {
        RepertoireStatus::InProgress => 0,
        RepertoireStatus::NotStarted => 1,
        RepertoireStatus::NoLoops => 2,
        RepertoireStatus::Learned => 3,
    }
}

fn weakest_tier(status: RepertoireStatus) -> u8 {
    match status {
        RepertoireStatus::NotStarted => 0,
        RepertoireStatus::InProgress => 1,
        RepertoireStatus::Learned => 2,
        RepertoireStatus::NoLoops => 3,
    }
}

fn cmp_rows(a: &RepertoireSongRow, b: &RepertoireSongRow, sort: RepertoireSort) -> Ordering {
    match sort {
        RepertoireSort::Suggested => suggested_tier(a.status)
            .cmp(&suggested_tier(b.status))
            .then_with(|| match a.status {
                RepertoireStatus::InProgress => {
                    cmp_speed_asc_none_first(a.min_best_clean_speed_pct, b.min_best_clean_speed_pct)
                        .then_with(|| {
                            cmp_last_practiced_oldest_first(
                                a.last_practiced_at.as_deref(),
                                b.last_practiced_at.as_deref(),
                            )
                        })
                        .then_with(|| cmp_title_then_slug(a, b))
                }
                RepertoireStatus::NotStarted | RepertoireStatus::NoLoops => {
                    cmp_title_then_slug(a, b)
                }
                RepertoireStatus::Learned => cmp_last_practiced_oldest_first(
                    a.last_practiced_at.as_deref(),
                    b.last_practiced_at.as_deref(),
                )
                .then_with(|| cmp_title_then_slug(a, b)),
            }),
        RepertoireSort::Weakest => weakest_tier(a.status)
            .cmp(&weakest_tier(b.status))
            .then_with(|| {
                cmp_speed_asc_none_first(a.min_best_clean_speed_pct, b.min_best_clean_speed_pct)
            })
            .then_with(|| cmp_title_then_slug(a, b)),
        RepertoireSort::Title => cmp_title_then_slug(a, b),
    }
}

pub fn rollup_song(source: &RepertoireSongSource) -> RepertoireSongRow {
    if source.loops.is_empty() {
        return RepertoireSongRow {
            slug: source.slug.clone(),
            title: source.title.clone(),
            duration: source.duration,
            status: RepertoireStatus::NoLoops,
            learned_count: 0,
            total_loops: 0,
            min_best_clean_speed_pct: None,
            total_practice_s: 0,
            last_practiced_at: None,
            weakest_unlearned_loop_id: None,
            loops: Vec::new(),
            pinned_by_expansion: false,
        };
    }

    let mut learned_count = 0usize;
    let mut all_not_started = true;
    let mut total_practice_s = 0u64;
    let mut last_practiced_at: Option<&str> = None;
    let mut all_have_speed = true;
    let mut min_speed: Option<u16> = None;
    let mut weakest_candidate: Option<(u8, Option<u16>, f64, usize, &str)> = None;
    let mut loop_rows = Vec::with_capacity(source.loops.len());

    for (idx, lp) in source.loops.iter().enumerate() {
        match lp.mastery {
            MasteryState::Learned => {
                learned_count += 1;
                all_not_started = false;
            }
            MasteryState::InProgress => {
                all_not_started = false;
            }
            MasteryState::NotStarted => {}
        }

        total_practice_s = total_practice_s.saturating_add(lp.practice_time_s);

        if let Some(ts) = lp.last_practiced_at.as_deref().filter(|s| !s.is_empty())
            && last_practiced_at.is_none_or(|cur| ts > cur)
        {
            last_practiced_at = Some(ts);
        }

        match lp.best_clean_speed_pct {
            Some(pct) => {
                min_speed = Some(min_speed.map_or(pct, |cur| cur.min(pct)));
            }
            None => {
                all_have_speed = false;
            }
        }

        if lp.mastery != MasteryState::Learned {
            let key = (
                mastery_rank(lp.mastery),
                lp.best_clean_speed_pct,
                lp.start_s,
                idx,
                lp.id.as_str(),
            );
            let is_weaker = match weakest_candidate {
                None => true,
                Some((cur_rank, cur_speed, cur_start, cur_idx, _)) => key
                    .0
                    .cmp(&cur_rank)
                    .then_with(|| key.1.cmp(&cur_speed))
                    .then_with(|| key.2.total_cmp(&cur_start))
                    .then_with(|| key.3.cmp(&cur_idx))
                    .is_lt(),
            };
            if is_weaker {
                weakest_candidate = Some(key);
            }
        }

        loop_rows.push(RepertoireLoopRow {
            id: lp.id.clone(),
            label: lp.label.clone(),
            start_s: lp.start_s,
            end_s: lp.end_s,
            mastery: lp.mastery,
            best_clean_speed_pct: lp.best_clean_speed_pct,
            practice_time_s: lp.practice_time_s,
            last_practiced_at: lp.last_practiced_at.clone(),
        });
    }

    let total_loops = source.loops.len();
    let status = if learned_count == total_loops {
        RepertoireStatus::Learned
    } else if all_not_started && total_practice_s == 0 {
        RepertoireStatus::NotStarted
    } else {
        RepertoireStatus::InProgress
    };

    RepertoireSongRow {
        slug: source.slug.clone(),
        title: source.title.clone(),
        duration: source.duration,
        status,
        learned_count,
        total_loops,
        min_best_clean_speed_pct: if all_have_speed { min_speed } else { None },
        total_practice_s,
        last_practiced_at: last_practiced_at.map(|s| s.to_string()),
        weakest_unlearned_loop_id: weakest_candidate.map(|(_, _, _, _, id)| id.to_string()),
        loops: loop_rows,
        pinned_by_expansion: false,
    }
}

pub fn project_repertoire(
    sources: &[RepertoireSongSource],
    view_state: &RepertoireViewState,
) -> Vec<RepertoireSongRow> {
    let mut rows: Vec<RepertoireSongRow> = sources
        .iter()
        .filter_map(|source| {
            let mut row = rollup_song(source);
            if matches_filter(row.status, view_state.filter) {
                Some(row)
            } else if view_state.pinned_expanded_slug.as_deref() == Some(row.slug.as_str()) {
                row.pinned_by_expansion = true;
                Some(row)
            } else {
                None
            }
        })
        .collect();
    rows.sort_by(|a, b| cmp_rows(a, b, view_state.sort));
    rows
}

pub fn seed_for_song(slug: &str) -> RepertoireQueueSeed {
    RepertoireQueueSeed::Song {
        song_slug: slug.to_string(),
    }
}

pub fn seed_for_loop(slug: &str, loop_id: &str) -> RepertoireQueueSeed {
    RepertoireQueueSeed::Loop {
        song_slug: slug.to_string(),
        loop_id: loop_id.to_string(),
    }
}

pub fn build_quick_queue_seeds(rows: &[RepertoireSongRow]) -> Vec<RepertoireQueueSeed> {
    rows.iter()
        .filter(|row| !row.pinned_by_expansion)
        .map(|row| match row.weakest_unlearned_loop_id.as_deref() {
            Some(loop_id) => seed_for_loop(&row.slug, loop_id),
            None => seed_for_song(&row.slug),
        })
        .collect()
}

#[cfg(test)]
#[path = "repertoire_tests.rs"]
mod tests;
