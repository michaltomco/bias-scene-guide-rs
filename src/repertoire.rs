use crate::song_catalog::{MasteryState, RepertoireSongSource};
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(dead_code)]
pub enum RepertoireStatus {
    NotStarted,
    InProgress,
    Learned,
    NoLoops,
}

#[allow(dead_code)]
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
#[allow(dead_code)]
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
#[allow(dead_code)]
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
#[allow(dead_code)]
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
#[allow(dead_code)]
pub enum RepertoireQueueSeed {
    Song { song_slug: String },
    Loop { song_slug: String, loop_id: String },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub struct RepertoireViewState {
    pub filter: RepertoireFilter,
    pub sort: RepertoireSort,
    pub expanded_slug: Option<String>,
    pub pinned_expanded_slug: Option<String>,
}

#[allow(dead_code)]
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

#[allow(dead_code)]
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

#[allow(dead_code)]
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

#[allow(dead_code)]
pub fn seed_for_song(slug: &str) -> RepertoireQueueSeed {
    RepertoireQueueSeed::Song {
        song_slug: slug.to_string(),
    }
}

#[allow(dead_code)]
pub fn seed_for_loop(slug: &str, loop_id: &str) -> RepertoireQueueSeed {
    RepertoireQueueSeed::Loop {
        song_slug: slug.to_string(),
        loop_id: loop_id.to_string(),
    }
}

#[allow(dead_code)]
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
mod tests {
    use super::*;
    use crate::song_catalog::SavedLoop;

    fn mk_loop(
        id: &str,
        start_s: f64,
        mastery: MasteryState,
        speed: Option<u16>,
        practice_time_s: u64,
        last_practiced_at: Option<&str>,
    ) -> SavedLoop {
        SavedLoop {
            id: id.to_string(),
            label: format!("Loop {id}"),
            start_s,
            end_s: start_s + 4.0,
            start_coord: None,
            end_coord: None,
            mastery,
            best_clean_speed_pct: speed,
            practice_time_s,
            last_practiced_at: last_practiced_at.map(|s| s.to_string()),
        }
    }

    fn mk_song(slug: &str, title: &str, loops: Vec<SavedLoop>) -> RepertoireSongSource {
        RepertoireSongSource {
            slug: slug.to_string(),
            title: title.to_string(),
            duration: 180.0,
            loops,
        }
    }

    #[test]
    fn test_rollup_status_matrix_and_labels() {
        assert_eq!(RepertoireStatus::NotStarted.label(), "Not Started");
        assert_eq!(RepertoireStatus::InProgress.label(), "In Progress");
        assert_eq!(RepertoireStatus::Learned.label(), "Learned");
        assert_eq!(RepertoireStatus::NoLoops.label(), "No loops");

        // 0 loops -> NoLoops
        let no_loops = rollup_song(&mk_song("empty", "Empty", vec![]));
        assert_eq!(no_loops.status, RepertoireStatus::NoLoops);
        assert_eq!(no_loops.learned_count, 0);
        assert_eq!(no_loops.total_loops, 0);
        assert_eq!(no_loops.min_best_clean_speed_pct, None);
        assert_eq!(no_loops.total_practice_s, 0);
        assert_eq!(no_loops.last_practiced_at, None);
        assert_eq!(no_loops.weakest_unlearned_loop_id, None);

        // All NotStarted with 0s -> NotStarted
        let untouched = rollup_song(&mk_song(
            "untouched",
            "Untouched",
            vec![
                mk_loop("a", 0.0, MasteryState::NotStarted, None, 0, None),
                mk_loop("b", 10.0, MasteryState::NotStarted, None, 0, None),
            ],
        ));
        assert_eq!(untouched.status, RepertoireStatus::NotStarted);
        assert_eq!(untouched.weakest_unlearned_loop_id.as_deref(), Some("a"));

        // All NotStarted with practice_time_s > 0 -> InProgress
        let practiced = rollup_song(&mk_song(
            "practiced",
            "Practiced",
            vec![
                mk_loop("a", 0.0, MasteryState::NotStarted, None, 15, None),
                mk_loop("b", 10.0, MasteryState::NotStarted, None, 0, None),
            ],
        ));
        assert_eq!(practiced.status, RepertoireStatus::InProgress);
        assert_eq!(practiced.total_practice_s, 15);

        // Mixed NotStarted + Learned -> InProgress
        let mixed = rollup_song(&mk_song(
            "mixed",
            "Mixed",
            vec![
                mk_loop("a", 0.0, MasteryState::Learned, Some(100), 60, None),
                mk_loop("b", 10.0, MasteryState::NotStarted, None, 0, None),
            ],
        ));
        assert_eq!(mixed.status, RepertoireStatus::InProgress);
        assert_eq!(mixed.learned_count, 1);
        assert_eq!(mixed.total_loops, 2);
        assert_eq!(mixed.min_best_clean_speed_pct, None);
        assert_eq!(mixed.weakest_unlearned_loop_id.as_deref(), Some("b"));

        // Any InProgress -> InProgress
        let any_prog = rollup_song(&mk_song(
            "prog",
            "Prog",
            vec![
                mk_loop(
                    "a",
                    0.0,
                    MasteryState::Learned,
                    Some(105),
                    30,
                    Some("2026-01-01T10:00:00Z"),
                ),
                mk_loop(
                    "b",
                    10.0,
                    MasteryState::InProgress,
                    Some(80),
                    45,
                    Some("2026-01-05T12:00:00Z"),
                ),
            ],
        ));
        assert_eq!(any_prog.status, RepertoireStatus::InProgress);
        assert_eq!(any_prog.min_best_clean_speed_pct, Some(80));
        assert_eq!(any_prog.total_practice_s, 75);
        assert_eq!(
            any_prog.last_practiced_at.as_deref(),
            Some("2026-01-05T12:00:00Z")
        );
        assert_eq!(any_prog.weakest_unlearned_loop_id.as_deref(), Some("b"));

        // All Learned -> Learned
        let done = rollup_song(&mk_song(
            "done",
            "Done",
            vec![
                mk_loop(
                    "a",
                    0.0,
                    MasteryState::Learned,
                    Some(100),
                    30,
                    Some("2026-02-01T00:00:00Z"),
                ),
                mk_loop(
                    "b",
                    10.0,
                    MasteryState::Learned,
                    Some(110),
                    20,
                    Some("2026-02-02T00:00:00Z"),
                ),
            ],
        ));
        assert_eq!(done.status, RepertoireStatus::Learned);
        assert_eq!(done.learned_count, 2);
        assert_eq!(done.min_best_clean_speed_pct, Some(100));
        assert_eq!(done.weakest_unlearned_loop_id, None);
        assert_eq!(
            done.last_practiced_at.as_deref(),
            Some("2026-02-02T00:00:00Z")
        );
    }

    #[test]
    fn test_rollup_weakest_unlearned_tie_breaking() {
        // NotStarted beats InProgress even if InProgress has slower speed / earlier start
        let s1 = rollup_song(&mk_song(
            "s1",
            "S1",
            vec![
                mk_loop("ip", 0.0, MasteryState::InProgress, Some(50), 10, None),
                mk_loop("ns", 20.0, MasteryState::NotStarted, Some(90), 0, None),
            ],
        ));
        assert_eq!(s1.weakest_unlearned_loop_id.as_deref(), Some("ns"));

        // Same mastery: None speed beats Some(pct)
        let s2 = rollup_song(&mk_song(
            "s2",
            "S2",
            vec![
                mk_loop("pct", 0.0, MasteryState::InProgress, Some(55), 10, None),
                mk_loop("none", 30.0, MasteryState::InProgress, None, 10, None),
            ],
        ));
        assert_eq!(s2.weakest_unlearned_loop_id.as_deref(), Some("none"));

        // Same mastery and speed: lower speed wins; then earlier start_s; then index
        let s3 = rollup_song(&mk_song(
            "s3",
            "S3",
            vec![
                mk_loop("fast", 0.0, MasteryState::InProgress, Some(90), 10, None),
                mk_loop(
                    "slow-late",
                    20.0,
                    MasteryState::InProgress,
                    Some(70),
                    10,
                    None,
                ),
                mk_loop(
                    "slow-early",
                    5.0,
                    MasteryState::InProgress,
                    Some(70),
                    10,
                    None,
                ),
            ],
        ));
        assert_eq!(s3.weakest_unlearned_loop_id.as_deref(), Some("slow-early"));

        // Exact same start_s falls back to catalog index
        let s4 = rollup_song(&mk_song(
            "s4",
            "S4",
            vec![
                mk_loop("first", 5.0, MasteryState::InProgress, Some(70), 10, None),
                mk_loop("second", 5.0, MasteryState::InProgress, Some(70), 10, None),
            ],
        ));
        assert_eq!(s4.weakest_unlearned_loop_id.as_deref(), Some("first"));
    }

    #[test]
    fn test_filter_and_pinned_expansion_lifecycle() {
        let mut sources = vec![
            mk_song(
                "prog",
                "In Prog",
                vec![mk_loop(
                    "l1",
                    0.0,
                    MasteryState::InProgress,
                    Some(80),
                    10,
                    None,
                )],
            ),
            mk_song(
                "learned",
                "Learned Song",
                vec![mk_loop(
                    "l1",
                    0.0,
                    MasteryState::Learned,
                    Some(100),
                    10,
                    None,
                )],
            ),
            mk_song(
                "untouched",
                "Untouched",
                vec![mk_loop("l1", 0.0, MasteryState::NotStarted, None, 0, None)],
            ),
            mk_song("empty", "No Loops Song", vec![]),
        ];

        let mut state = RepertoireViewState::default();
        assert_eq!(project_repertoire(&sources, &state).len(), 4);

        state.set_filter(RepertoireFilter::InProgress);
        assert_eq!(
            project_repertoire(&sources, &state)
                .iter()
                .map(|r| r.slug.as_str())
                .collect::<Vec<_>>(),
            vec!["prog"]
        );

        state.set_filter(RepertoireFilter::Learned);
        assert_eq!(
            project_repertoire(&sources, &state)
                .iter()
                .map(|r| r.slug.as_str())
                .collect::<Vec<_>>(),
            vec!["learned"]
        );

        state.set_filter(RepertoireFilter::NotStarted);
        assert_eq!(
            project_repertoire(&sources, &state)
                .iter()
                .map(|r| r.slug.as_str())
                .collect::<Vec<_>>(),
            vec!["untouched", "empty"]
        );

        // Pin expanded song after inline mastery cycle so it stays visible in InProgress filter
        state.set_filter(RepertoireFilter::InProgress);
        state.toggle_expand("prog");
        state.on_inline_mastery_cycled("prog");
        sources[0].loops[0].mastery = MasteryState::Learned;

        let pinned_rows = project_repertoire(&sources, &state);
        assert_eq!(pinned_rows.len(), 1);
        assert_eq!(pinned_rows[0].slug, "prog");
        assert!(pinned_rows[0].pinned_by_expansion);

        // Collapsing clears pin
        state.toggle_expand("prog");
        assert!(project_repertoire(&sources, &state).is_empty());

        // Overlay close clears pin while preserving filter and sort
        state.toggle_expand("prog");
        state.on_inline_mastery_cycled("prog");
        state.sort = RepertoireSort::Weakest;
        state.on_overlay_closed();
        assert_eq!(state.filter, RepertoireFilter::InProgress);
        assert_eq!(state.sort, RepertoireSort::Weakest);
        assert!(state.pinned_expanded_slug.is_none());
        assert!(project_repertoire(&sources, &state).is_empty());

        // Filter change clears pin
        state.toggle_expand("prog");
        state.on_inline_mastery_cycled("prog");
        state.set_filter(RepertoireFilter::NotStarted);
        assert!(state.pinned_expanded_slug.is_none());

        // Sort change clears pin
        state.set_filter(RepertoireFilter::InProgress);
        state.toggle_expand("prog");
        state.on_inline_mastery_cycled("prog");
        state.set_sort(RepertoireSort::Title);
        assert!(state.pinned_expanded_slug.is_none());
    }

    #[test]
    fn test_sort_matrix_and_zero_cross_tier_staleness_promotion() {
        let sources = vec![
            mk_song(
                "learned-old",
                "Learned Old",
                vec![mk_loop(
                    "l",
                    0.0,
                    MasteryState::Learned,
                    Some(100),
                    10,
                    Some("2020-01-01T00:00:00Z"),
                )],
            ),
            mk_song(
                "learned-new",
                "learned New",
                vec![mk_loop(
                    "l",
                    0.0,
                    MasteryState::Learned,
                    Some(100),
                    10,
                    Some("2026-01-01T00:00:00Z"),
                )],
            ),
            mk_song(
                "learned-none",
                "Learned None",
                vec![mk_loop(
                    "l",
                    0.0,
                    MasteryState::Learned,
                    Some(100),
                    10,
                    None,
                )],
            ),
            mk_song("noloops-b", "Beta Empty", vec![]),
            mk_song("noloops-a", "alpha Empty", vec![]),
            mk_song(
                "ns-b",
                "Zeta New",
                vec![mk_loop("l", 0.0, MasteryState::NotStarted, None, 0, None)],
            ),
            mk_song(
                "ns-a",
                "gamma New",
                vec![mk_loop(
                    "l",
                    0.0,
                    MasteryState::NotStarted,
                    Some(85),
                    0,
                    None,
                )],
            ),
            mk_song(
                "ip-none",
                "IP Unmeasured",
                vec![mk_loop(
                    "l",
                    0.0,
                    MasteryState::InProgress,
                    None,
                    10,
                    Some("2026-02-01T00:00:00Z"),
                )],
            ),
            mk_song(
                "ip-slow-old",
                "IP Slow Old",
                vec![mk_loop(
                    "l",
                    0.0,
                    MasteryState::InProgress,
                    Some(70),
                    10,
                    Some("2025-01-01T00:00:00Z"),
                )],
            ),
            mk_song(
                "ip-slow-new",
                "IP Slow New",
                vec![mk_loop(
                    "l",
                    0.0,
                    MasteryState::InProgress,
                    Some(70),
                    10,
                    Some("2026-01-01T00:00:00Z"),
                )],
            ),
            mk_song(
                "ip-fast",
                "IP Fast",
                vec![mk_loop(
                    "l",
                    0.0,
                    MasteryState::InProgress,
                    Some(95),
                    10,
                    Some("2020-01-01T00:00:00Z"),
                )],
            ),
        ];

        // Suggested: InProgress -> NotStarted -> NoLoops -> Learned
        // Very stale Learned song stays in Learned tier (no cross-tier promotion).
        let suggested = project_repertoire(
            &sources,
            &RepertoireViewState {
                filter: RepertoireFilter::All,
                sort: RepertoireSort::Suggested,
                ..Default::default()
            },
        );
        let suggested_slugs: Vec<&str> = suggested.iter().map(|r| r.slug.as_str()).collect();
        assert_eq!(
            suggested_slugs,
            vec![
                "ip-none",
                "ip-slow-old",
                "ip-slow-new",
                "ip-fast",
                "ns-a",
                "ns-b",
                "noloops-a",
                "noloops-b",
                "learned-none",
                "learned-old",
                "learned-new",
            ]
        );

        // Weakest: NotStarted -> InProgress -> Learned -> NoLoops
        let weakest = project_repertoire(
            &sources,
            &RepertoireViewState {
                filter: RepertoireFilter::All,
                sort: RepertoireSort::Weakest,
                ..Default::default()
            },
        );
        let weakest_slugs: Vec<&str> = weakest.iter().map(|r| r.slug.as_str()).collect();
        assert_eq!(
            weakest_slugs,
            vec![
                "ns-b",
                "ns-a",
                "ip-none",
                "ip-slow-new",
                "ip-slow-old",
                "ip-fast",
                "learned-new",
                "learned-none",
                "learned-old",
                "noloops-a",
                "noloops-b",
            ]
        );

        // Title: case-insensitive A-Z
        let title_sorted = project_repertoire(
            &sources,
            &RepertoireViewState {
                filter: RepertoireFilter::All,
                sort: RepertoireSort::Title,
                ..Default::default()
            },
        );
        let title_slugs: Vec<&str> = title_sorted.iter().map(|r| r.slug.as_str()).collect();
        assert_eq!(
            title_slugs,
            vec![
                "noloops-a",
                "noloops-b",
                "ns-a",
                "ip-fast",
                "ip-slow-new",
                "ip-slow-old",
                "ip-none",
                "learned-new",
                "learned-none",
                "learned-old",
                "ns-b",
            ]
        );
    }

    #[test]
    fn test_quick_queue_seeds_mapping_and_skips_pinned_rows() {
        let mut sources = vec![
            mk_song(
                "prog",
                "Prog",
                vec![
                    mk_loop("done", 0.0, MasteryState::Learned, Some(100), 10, None),
                    mk_loop("weak", 10.0, MasteryState::NotStarted, None, 0, None),
                ],
            ),
            mk_song(
                "learned",
                "Learned",
                vec![mk_loop(
                    "done",
                    0.0,
                    MasteryState::Learned,
                    Some(100),
                    10,
                    None,
                )],
            ),
            mk_song("empty", "Empty", vec![]),
            mk_song(
                "pinned",
                "Pinned",
                vec![mk_loop(
                    "l1",
                    0.0,
                    MasteryState::InProgress,
                    Some(80),
                    10,
                    None,
                )],
            ),
        ];

        let mut state = RepertoireViewState {
            filter: RepertoireFilter::All,
            sort: RepertoireSort::Title,
            ..Default::default()
        };
        let all_rows = project_repertoire(&sources, &state);
        assert_eq!(
            build_quick_queue_seeds(&all_rows),
            vec![
                seed_for_song("empty"),
                seed_for_song("learned"),
                seed_for_loop("pinned", "l1"),
                seed_for_loop("prog", "weak"),
            ]
        );

        // Pin `pinned` out of InProgress filter and verify quick-queue skips it
        state.set_filter(RepertoireFilter::InProgress);
        state.toggle_expand("pinned");
        state.on_inline_mastery_cycled("pinned");
        sources[3].loops[0].mastery = MasteryState::Learned;
        let filtered = project_repertoire(&sources, &state);
        assert_eq!(filtered.len(), 2);
        assert_eq!(
            build_quick_queue_seeds(&filtered),
            vec![seed_for_loop("prog", "weak")]
        );
    }

    #[test]
    fn test_repertoire_sort_string_roundtrip_and_fallback() {
        assert_eq!(RepertoireSort::default(), RepertoireSort::Suggested);
        assert_eq!(RepertoireSort::Suggested.as_str(), "suggested");
        assert_eq!(RepertoireSort::Weakest.as_str(), "weakest");
        assert_eq!(RepertoireSort::Title.as_str(), "title");

        assert_eq!(
            RepertoireSort::from_str_lossy("suggested"),
            RepertoireSort::Suggested
        );
        assert_eq!(
            RepertoireSort::from_str_lossy("WEAKEST"),
            RepertoireSort::Weakest
        );
        assert_eq!(
            RepertoireSort::from_str_lossy("  title "),
            RepertoireSort::Title
        );
        assert_eq!(
            RepertoireSort::from_str_lossy("unknown"),
            RepertoireSort::Suggested
        );
    }
}
