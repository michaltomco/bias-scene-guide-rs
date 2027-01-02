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
