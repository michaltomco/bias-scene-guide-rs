use super::*;

#[test]
fn test_slugify() {
    assert_eq!(slugify("Tool - Pneuma"), "tool-pneuma");
    assert_eq!(slugify("Forty Six & 2"), "forty-six-and-2");
    assert_eq!(slugify("  My   Medicine!!  "), "my-medicine");
    assert_eq!(slugify("---"), "");
}

#[test]
fn test_validate_slug() {
    assert_eq!(
        validate_slug("forty-six-and-2"),
        Ok("forty-six-and-2".to_string())
    );
    assert!(validate_slug("").is_err());
    assert!(validate_slug("-bad").is_err());
    assert!(validate_slug("bad-").is_err());
    assert!(validate_slug("Bad_Slug").is_err());
    assert!(validate_slug("has space").is_err());
}

#[test]
fn test_parse_progress_line() {
    assert_eq!(
        parse_progress_line("@@PROGRESS 0.440 Stage 2/3 — Bass & Drums"),
        Some((0.44, "Stage 2/3 — Bass & Drums".to_string()))
    );
    assert_eq!(
        parse_progress_line("@@PROGRESS 1.500 Done"),
        Some((1.0, "Done".to_string()))
    );
    assert_eq!(
        parse_progress_line("@@PROGRESS -0.100 Start"),
        Some((0.0, "Start".to_string()))
    );
    assert_eq!(parse_progress_line("regular log line"), None);
    assert_eq!(parse_progress_line("@@PROGRESS notanumber nope"), None);
}

#[test]
fn test_resolve_separator_script_exists() {
    let p = resolve_separator_script().expect("separator script should be found");
    assert!(p.is_file());
}

#[test]
fn test_resolve_separator_script_in_repo_dir_and_missing_error() {
    let tmp = std::env::temp_dir().join(format!("bias_stems_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("stems")).unwrap();

    let err = resolve_separator_script_in(&tmp)
        .expect_err("should fail when stems/separate_song.py is absent");
    assert!(err.contains("separate_song.py"), "unexpected error: {err}");

    let script = tmp.join("stems/separate_song.py");
    std::fs::write(&script, "# test\n").unwrap();
    assert_eq!(resolve_separator_script_in(&tmp), Ok(script));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn test_extract_youtube_video_id_supported_formats() {
    let cases = [
        "https://www.youtube.com/watch?v=dGR65RWwzg8",
        "https://www.youtube.com/watch?v=dGR65RWwzg8&list=RDdGR65RWwzg8&t=42s",
        "http://m.youtube.com/watch?si=abc&v=dGR65RWwzg8",
        "https://music.youtube.com/watch?v=dGR65RWwzg8",
        "https://youtu.be/dGR65RWwzg8?si=xyz",
        "https://www.youtube.com/shorts/dGR65RWwzg8",
        "https://www.youtube.com/embed/dGR65RWwzg8",
        "https://www.youtube.com/live/dGR65RWwzg8",
        "youtube.com/watch?v=dGR65RWwzg8",
        "youtu.be/dGR65RWwzg8",
        "  dGR65RWwzg8  ",
    ];
    for input in cases {
        assert_eq!(
            extract_youtube_video_id(input),
            Some("dGR65RWwzg8".to_string()),
            "failed for input: {input}"
        );
    }
}

#[test]
fn test_extract_youtube_video_id_rejections() {
    let invalid = [
        "",
        "   ",
        "dGR65R",
        "dGR65RWwzg89",
        "dGR65RWwzg$",
        "https://example.com/watch?v=dGR65RWwzg8",
        "https://www.youtube.com/playlist?list=PL1234567890",
    ];
    for input in invalid {
        assert_eq!(
            extract_youtube_video_id(input),
            None,
            "expected None for input: {input}"
        );
    }
}

#[test]
fn test_clean_youtube_title_strips_boilerplate_and_preserves_qualifiers() {
    let cases = [
        (
            "Avril Lavigne - I'm With You (Official Video)",
            "Avril Lavigne - I'm With You",
        ),
        ("Tool - Pneuma (Audio)", "Tool - Pneuma"),
        (
            "Metallica: Master of Puppets (Official Music Video) [HD]",
            "Metallica: Master of Puppets",
        ),
        (
            "Red Hot Chili Peppers - Californication [Official Music Video] | 4K",
            "Red Hot Chili Peppers - Californication",
        ),
        ("Song Title [Official Lyric Video]", "Song Title"),
        ("Song Title | Official Audio", "Song Title"),
        (
            "Daft Punk - Get Lucky (feat. Pharrell Williams) (Official Audio)",
            "Daft Punk - Get Lucky (feat. Pharrell Williams)",
        ),
        (
            "Alice In Chains - Nutshell (MTV Unplugged)",
            "Alice In Chains - Nutshell (MTV Unplugged)",
        ),
        (
            "Tool - Pneuma (Live at Red Rocks) [Official Video]",
            "Tool - Pneuma (Live at Red Rocks)",
        ),
        (
            "Pink Floyd - Time (2011 Remastered Version)",
            "Pink Floyd - Time (2011 Remastered Version)",
        ),
        (
            "Queen - Bohemian Rhapsody (4K Remastered)",
            "Queen - Bohemian Rhapsody (4K Remastered)",
        ),
        (
            "Avril Lavigne - I'm With You (Official 4K Video)",
            "Avril Lavigne - I'm With You",
        ),
        ("(Official Video)", "(Official Video)"),
    ];
    for (raw, expected) in cases {
        assert_eq!(clean_youtube_title(raw), expected, "raw: {raw}");
    }
}

#[test]
fn test_parse_oembed_title_valid_and_errors() {
    let ok_json = r#"{"title":"Avril Lavigne - I\u0027m With You (Official Video)","author_name":"AvrilLavigneVEVO"}"#;
    assert_eq!(
        parse_oembed_title(ok_json),
        Ok("Avril Lavigne - I'm With You (Official Video)".to_string())
    );
    assert!(parse_oembed_title(r#"{"author_name":"Nobody"}"#).is_err());
    assert!(parse_oembed_title(r#"{"title":"   "}"#).is_err());
    assert!(parse_oembed_title("not json").is_err());
}

#[test]
fn test_fetch_youtube_title_with_oembed_success_skips_yt_dlp() {
    let mut yt_dlp_called = false;
    let res = fetch_youtube_title_with(
        "https://youtu.be/dGR65RWwzg8",
        |id| {
            assert_eq!(id, "dGR65RWwzg8");
            Ok("Avril Lavigne - I'm With You (Official Video)".to_string())
        },
        |_| {
            yt_dlp_called = true;
            Ok("Fallback".to_string())
        },
    );
    assert_eq!(res, Ok("Avril Lavigne - I'm With You".to_string()));
    assert!(!yt_dlp_called);
}

#[test]
fn test_fetch_youtube_title_with_oembed_error_falls_back_to_yt_dlp() {
    let res = fetch_youtube_title_with(
        "dGR65RWwzg8",
        |_| Err("oEmbed HTTP 403".to_string()),
        |url| {
            assert_eq!(url, "https://www.youtube.com/watch?v=dGR65RWwzg8");
            Ok("Tool - Pneuma [Official Audio]".to_string())
        },
    );
    assert_eq!(res, Ok("Tool - Pneuma".to_string()));
}

#[test]
fn test_fetch_youtube_title_with_blank_oembed_falls_back_to_yt_dlp() {
    let res = fetch_youtube_title_with(
        "dGR65RWwzg8",
        |_| Ok("   ".to_string()),
        |url| {
            assert_eq!(url, "https://www.youtube.com/watch?v=dGR65RWwzg8");
            Ok("Tool - Lateralus (HD)".to_string())
        },
    );
    assert_eq!(res, Ok("Tool - Lateralus".to_string()));
}

#[test]
fn test_fetch_youtube_title_with_both_fail_reports_both_errors() {
    let err = fetch_youtube_title_with(
        "dGR65RWwzg8",
        |_| Err("oembed down".to_string()),
        |_| Err("yt-dlp missing".to_string()),
    )
    .expect_err("expected failure when both adapters fail");
    assert!(err.contains("oembed down"), "missing oembed error: {err}");
    assert!(
        err.contains("yt-dlp missing"),
        "missing yt-dlp error: {err}"
    );
}

#[test]
fn test_fetch_youtube_title_with_invalid_url_skips_adapters() {
    let called = std::cell::Cell::new(false);
    let err = fetch_youtube_title_with(
        "https://example.com/not-youtube",
        |_| {
            called.set(true);
            Ok("nope".to_string())
        },
        |_| {
            called.set(true);
            Ok("nope".to_string())
        },
    )
    .expect_err("expected error for invalid URL");
    assert!(!called.get());
    assert!(!err.is_empty());
}

fn str_vec(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

#[test]
fn test_parse_separate_cli_args_extracts_and_strips_portable_flags() {
    let songs_dir = std::env::temp_dir().join("maple-stems-songs");
    let songs_dir_str = songs_dir.to_string_lossy().into_owned();
    let parsed = parse_separate_cli_args(&str_vec(&[
        "--reseparate",
        "--slug",
        "pneuma",
        "--out-dir",
        &songs_dir_str,
        "--force-lossy",
        "--quality",
        "fast",
        "--register",
        "--export-portable",
        "--portable-format",
        "opus",
    ]))
    .expect("valid separate args");
    assert!(parsed.register);
    assert!(!parsed.wants_help);
    assert!(parsed.export_portable);
    assert_eq!(parsed.portable_format, BundleFormat::Opus);
    assert_eq!(parsed.slug.as_deref(), Some("pneuma"));
    assert_eq!(parsed.out_dir, Some(songs_dir));
    assert!(!parsed.python_args.iter().any(|a| a == "--export-portable"));
    assert!(!parsed.python_args.iter().any(|a| a == "--portable-format"));
    assert!(parsed.python_args.iter().any(|a| a == "--register"));
    assert!(parsed.python_args.iter().any(|a| a == "--force-lossy"));
    assert!(parsed.python_args.iter().any(|a| a == "--reseparate"));
    assert!(parsed.python_args.iter().any(|a| a == "--slug"));
    assert!(parsed.python_args.iter().any(|a| a == "--out-dir"));

    let out_dir = std::env::temp_dir().join("maple-stems-out");
    let out_dir_arg = format!("--out-dir={}", out_dir.display());
    let eq_parsed = parse_separate_cli_args(&str_vec(&[
        "--slug=schism",
        &out_dir_arg,
        "--export-portable",
        "--portable-format=mp3",
    ]))
    .expect("valid equals form");
    assert_eq!(eq_parsed.portable_format, BundleFormat::Mp3);
    assert_eq!(eq_parsed.slug.as_deref(), Some("schism"));
    assert_eq!(eq_parsed.out_dir, Some(out_dir));

    assert!(
        parse_separate_cli_args(&str_vec(&[
            "--slug",
            "pneuma",
            "--export-portable",
            "--portable-format",
            "wav"
        ]))
        .is_err()
    );
    assert!(parse_separate_cli_args(&str_vec(&["--slug", "pneuma", "--portable-format"])).is_err());
    assert!(parse_separate_cli_args(&str_vec(&["--export-portable"])).is_err());
    assert!(
        parse_separate_cli_args(&str_vec(&["--export-portable", "--slug", "Bad_Slug"])).is_err()
    );
}

#[test]
fn test_build_command_passes_force_lossy_only_for_reseparate_and_never_portable_flags() {
    let base_resep = StemJobSpec {
        source: StemSource::Reseparate,
        slug: "pneuma".to_string(),
        title: "Pneuma".to_string(),
        quality: StemQuality::Fast,
        register: true,
        export_portable: true,
        portable_format: BundleFormat::Opus,
        force_lossy: true,
    };
    let cmd_forced = build_command(&base_resep, true).expect("build forced reseparate");
    let args_forced: Vec<String> = cmd_forced
        .get_args()
        .map(|a| a.to_string_lossy().to_string())
        .collect();
    assert!(args_forced.iter().any(|a| a == "--reseparate"));
    assert!(args_forced.iter().any(|a| a == "--force-lossy"));
    assert!(!args_forced.iter().any(|a| a == "--export-portable"));
    assert!(!args_forced.iter().any(|a| a == "--portable-format"));

    let mut no_force = base_resep.clone();
    no_force.force_lossy = false;
    let args_unforced: Vec<String> = build_command(&no_force, false)
        .expect("build unforced reseparate")
        .get_args()
        .map(|a| a.to_string_lossy().to_string())
        .collect();
    assert!(args_unforced.iter().any(|a| a == "--reseparate"));
    assert!(!args_unforced.iter().any(|a| a == "--force-lossy"));

    let mut url_spec = base_resep;
    url_spec.source = StemSource::Url("https://youtu.be/dGR65RWwzg8".to_string());
    let args_url: Vec<String> = build_command(&url_spec, false)
        .expect("build url spec")
        .get_args()
        .map(|a| a.to_string_lossy().to_string())
        .collect();
    assert!(args_url.iter().any(|a| a == "--url"));
    assert!(!args_url.iter().any(|a| a == "--force-lossy"));
    assert!(!args_url.iter().any(|a| a == "--export-portable"));
}

fn cmd_args(cmd: &Command) -> Vec<String> {
    cmd.get_args()
        .map(|a| a.to_string_lossy().to_string())
        .collect()
}

fn cmd_env_value(cmd: &Command, key: &str) -> Option<String> {
    cmd.get_envs()
        .find(|(k, _)| *k == std::ffi::OsStr::new(key))
        .and_then(|(_, v)| v.map(|val| val.to_string_lossy().to_string()))
}

fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|pair| pair[0] == flag)
        .map(|pair| pair[1].as_str())
}

#[test]
fn test_build_command_url_trims_and_sets_env_and_optional_title() {
    let spec_with_title = StemJobSpec {
        source: StemSource::Url("  https://youtu.be/dGR65RWwzg8  ".to_string()),
        slug: "lateralus".to_string(),
        title: "  Tool - Lateralus  ".to_string(),
        quality: StemQuality::Sota,
        register: true,
        export_portable: false,
        portable_format: BundleFormat::default(),
        force_lossy: false,
    };
    let cmd = build_command(&spec_with_title, true).expect("build url command with title");
    let args = cmd_args(&cmd);
    assert_eq!(
        flag_value(&args, "--url"),
        Some("https://youtu.be/dGR65RWwzg8")
    );
    assert_eq!(flag_value(&args, "--slug"), Some("lateralus"));
    assert_eq!(flag_value(&args, "--title"), Some("Tool - Lateralus"));
    assert_eq!(flag_value(&args, "--quality"), Some("sota"));
    assert!(args.iter().any(|a| a == "--register"));
    assert!(args.iter().any(|a| a == "--progress"));
    assert_eq!(
        cmd_env_value(&cmd, "PYTHONUNBUFFERED").as_deref(),
        Some("1")
    );
    assert_eq!(
        cmd_env_value(&cmd, "PYTORCH_CUDA_ALLOC_CONF").as_deref(),
        Some("expandable_segments:True")
    );

    let spec_blank_title = StemJobSpec {
        title: "   \t  ".to_string(),
        register: false,
        ..spec_with_title
    };
    let cmd_blank = build_command(&spec_blank_title, false).expect("build url without title");
    let args_blank = cmd_args(&cmd_blank);
    assert!(!args_blank.iter().any(|a| a == "--title"));
    assert!(!args_blank.iter().any(|a| a == "--register"));
    assert!(!args_blank.iter().any(|a| a == "--progress"));
}

#[test]
fn test_build_command_local_file_and_reseparate_and_quality_flags() {
    let tmp_path = std::env::temp_dir().join(format!(
        "maple-build-cmd-local-{}-{}.flac",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::write(&tmp_path, b"fake-audio").expect("write temp audio file");

    let local_spec = StemJobSpec {
        source: StemSource::LocalFile(tmp_path.clone()),
        slug: "demo-local".to_string(),
        title: "".to_string(),
        quality: StemQuality::Fast,
        register: true,
        export_portable: false,
        portable_format: BundleFormat::default(),
        force_lossy: false,
    };
    let local_res = build_command(&local_spec, false);
    let _ = std::fs::remove_file(&tmp_path);

    let local_cmd = local_res.expect("build local file command");
    let local_args = cmd_args(&local_cmd);
    assert_eq!(
        flag_value(&local_args, "--input"),
        Some(tmp_path.to_str().unwrap())
    );
    assert_eq!(flag_value(&local_args, "--slug"), Some("demo-local"));
    assert_eq!(flag_value(&local_args, "--quality"), Some("fast"));
    assert!(local_args.iter().any(|a| a == "--register"));
    assert!(!local_args.iter().any(|a| a == "--progress"));
    assert!(!local_args.iter().any(|a| a == "--title"));

    let resep_spec = StemJobSpec {
        source: StemSource::Reseparate,
        slug: "demo-resep".to_string(),
        title: "Demo Resep".to_string(),
        quality: StemQuality::Sota,
        register: false,
        export_portable: false,
        portable_format: BundleFormat::default(),
        force_lossy: false,
    };
    let resep_cmd = build_command(&resep_spec, true).expect("build reseparate command");
    let resep_args = cmd_args(&resep_cmd);
    assert!(resep_args.iter().any(|a| a == "--reseparate"));
    assert_eq!(flag_value(&resep_args, "--slug"), Some("demo-resep"));
    assert_eq!(flag_value(&resep_args, "--title"), Some("Demo Resep"));
    assert_eq!(flag_value(&resep_args, "--quality"), Some("sota"));
    assert!(!resep_args.iter().any(|a| a == "--register"));
    assert!(resep_args.iter().any(|a| a == "--progress"));
}

#[test]
fn test_build_command_validation_errors() {
    let base = StemJobSpec {
        source: StemSource::Url("https://youtu.be/dGR65RWwzg8".to_string()),
        slug: "valid-slug".to_string(),
        title: "Valid".to_string(),
        quality: StemQuality::Sota,
        register: true,
        export_portable: false,
        portable_format: BundleFormat::default(),
        force_lossy: false,
    };

    for empty_url in ["", "   \n\t  "] {
        let spec = StemJobSpec {
            source: StemSource::Url(empty_url.to_string()),
            ..base.clone()
        };
        let err = build_command(&spec, false).expect_err("expected error for blank URL");
        assert!(
            err.contains("YouTube URL"),
            "unexpected error for {empty_url:?}: {err}"
        );
    }

    let missing = std::env::temp_dir().join(format!(
        "maple-does-not-exist-{}-{}.flac",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let missing_spec = StemJobSpec {
        source: StemSource::LocalFile(missing.clone()),
        ..base.clone()
    };
    let err =
        build_command(&missing_spec, false).expect_err("expected error for missing local file");
    assert!(
        err.contains("Input file not found"),
        "unexpected missing-file error: {err}"
    );

    for bad_slug in ["", "-leading", "trailing-", "Bad_Slug", "has space"] {
        let spec = StemJobSpec {
            slug: bad_slug.to_string(),
            ..base.clone()
        };
        assert!(
            build_command(&spec, false).is_err(),
            "expected slug validation error for {bad_slug:?}"
        );
    }
}

#[test]
fn test_scale_separation_progress_and_post_separate_export_success_and_non_fatal_failure() {
    assert!((scale_separation_progress(0.0, true) - 0.0).abs() < 1e-9);
    assert!((scale_separation_progress(1.0, true) - 0.95).abs() < 1e-9);
    assert!((scale_separation_progress(1.5, true) - 0.95).abs() < 1e-9);
    assert!((scale_separation_progress(1.0, false) - 1.0).abs() < 1e-9);

    struct MockTranscoder {
        fail: bool,
    }
    impl BundleAudioTranscoder for MockTranscoder {
        fn transcode(
            &self,
            _input_path: &Path,
            output_path: &Path,
            _format: BundleFormat,
            _bitrate: &song_bundle::BundleBitrate,
            _tags: &song_bundle::AudioMetadataTags,
        ) -> Result<(), String> {
            if self.fail {
                Err("mock encode failure".to_string())
            } else {
                std::fs::write(output_path, b"audio").map_err(|e| e.to_string())
            }
        }
    }

    let dir = std::env::temp_dir().join(format!(
        "maple-post-sep-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let songs_dir = dir.join("songs");
    let song_dir = songs_dir.join("demo");
    let exports_dir = dir.join("exports");
    std::fs::create_dir_all(&song_dir).unwrap();
    let full_flac = song_dir.join("full.flac");
    std::fs::write(&full_flac, b"lossless-flac").unwrap();

    let ok = run_post_separate_export_with(
        "demo",
        BundleFormat::M4a,
        &songs_dir,
        &exports_dir,
        &MockTranscoder { fail: false },
        None,
    )
    .expect("post-separate export should succeed");
    assert_eq!(ok.output_path, exports_dir.join("demo-portable.zip"));
    assert!(ok.output_path.is_file());

    let err = run_post_separate_export_with(
        "demo",
        BundleFormat::M4a,
        &songs_dir,
        &exports_dir,
        &MockTranscoder { fail: true },
        None,
    )
    .expect_err("expected mock export failure");
    assert!(err.contains("mock encode failure"), "got: {err}");
    // Lossless FLAC remains untouched on export failure.
    assert_eq!(std::fs::read(&full_flac).unwrap(), b"lossless-flac");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_run_separate_with_deps_notifies_only_on_registered_success() {
    use std::cell::RefCell;

    let dummy_export = |slug: &str, _fmt: BundleFormat, dir: &Path| {
        Ok(ExportResult {
            slug: slug.to_string(),
            title: slug.to_string(),
            output_path: dir.join(format!("{slug}-portable.zip")),
            exported_mixes: vec!["full".to_string()],
            included_tab: None,
            zipped: true,
        })
    };
    let failing_export =
        |_slug: &str, _fmt: BundleFormat, _dir: &Path| Err("export failed".to_string());

    // 1. --register --slug pneuma exit 0 -> notifies Some("pneuma"), clean stdout/stderr.
    let notified = RefCell::new(Vec::<Option<String>>::new());
    let mut out = Vec::new();
    let mut err = Vec::new();
    let rc = run_separate_with_deps(
        &str_vec(&["--slug", "pneuma", "--register"]),
        &|_| Ok(0),
        &dummy_export,
        &|slug| notified.borrow_mut().push(slug.map(str::to_string)),
        &mut out,
        &mut err,
    );
    assert_eq!(rc, 0);
    assert_eq!(*notified.borrow(), vec![Some("pneuma".to_string())]);
    assert!(out.is_empty());
    assert!(err.is_empty());

    // 2. --register without --slug exit 0 -> notifies None.
    notified.borrow_mut().clear();
    let rc = run_separate_with_deps(
        &str_vec(&["--register"]),
        &|_| Ok(0),
        &dummy_export,
        &|slug| notified.borrow_mut().push(slug.map(str::to_string)),
        &mut out,
        &mut err,
    );
    assert_eq!(rc, 0);
    assert_eq!(*notified.borrow(), vec![None]);
    assert!(out.is_empty());
    assert!(err.is_empty());

    // 3. --register --slug pneuma --export-portable exit 0 -> notifies Some("pneuma") and prints export.
    notified.borrow_mut().clear();
    let rc = run_separate_with_deps(
        &str_vec(&["--slug", "pneuma", "--register", "--export-portable"]),
        &|_| Ok(0),
        &dummy_export,
        &|slug| notified.borrow_mut().push(slug.map(str::to_string)),
        &mut out,
        &mut err,
    );
    assert_eq!(rc, 0);
    assert_eq!(*notified.borrow(), vec![Some("pneuma".to_string())]);
    assert!(
        String::from_utf8(out.clone())
            .unwrap()
            .contains("Exported Song Bundle 'pneuma'")
    );
    assert!(err.is_empty());

    // 4. --register with failing export still notifies because registration succeeded.
    notified.borrow_mut().clear();
    out.clear();
    err.clear();
    let rc = run_separate_with_deps(
        &str_vec(&["--slug", "pneuma", "--register", "--export-portable"]),
        &|_| Ok(0),
        &failing_export,
        &|slug| notified.borrow_mut().push(slug.map(str::to_string)),
        &mut out,
        &mut err,
    );
    assert_eq!(rc, 1);
    assert_eq!(*notified.borrow(), vec![Some("pneuma".to_string())]);

    // 5. --help -> never notifies.
    notified.borrow_mut().clear();
    out.clear();
    err.clear();
    let rc = run_separate_with_deps(
        &str_vec(&["--slug", "pneuma", "--register", "--help"]),
        &|_| Ok(0),
        &dummy_export,
        &|slug| notified.borrow_mut().push(slug.map(str::to_string)),
        &mut out,
        &mut err,
    );
    assert_eq!(rc, 0);
    assert!(notified.borrow().is_empty());

    // 6. Non-zero separator exit -> never notifies.
    notified.borrow_mut().clear();
    let rc = run_separate_with_deps(
        &str_vec(&["--slug", "pneuma", "--register"]),
        &|_| Ok(1),
        &dummy_export,
        &|slug| notified.borrow_mut().push(slug.map(str::to_string)),
        &mut out,
        &mut err,
    );
    assert_eq!(rc, 1);
    assert!(notified.borrow().is_empty());

    // 7. Missing --register -> never notifies.
    notified.borrow_mut().clear();
    let rc = run_separate_with_deps(
        &str_vec(&["--slug", "pneuma"]),
        &|_| Ok(0),
        &dummy_export,
        &|slug| notified.borrow_mut().push(slug.map(str::to_string)),
        &mut out,
        &mut err,
    );
    assert_eq!(rc, 0);
    assert!(notified.borrow().is_empty());

    // 8. Arg parse error -> exit 2, never notifies.
    notified.borrow_mut().clear();
    let rc = run_separate_with_deps(
        &str_vec(&["--export-portable"]),
        &|_| Ok(0),
        &dummy_export,
        &|slug| notified.borrow_mut().push(slug.map(str::to_string)),
        &mut out,
        &mut err,
    );
    assert_eq!(rc, 2);
    assert!(notified.borrow().is_empty());
}
