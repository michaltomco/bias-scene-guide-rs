use super::*;
use crate::util::atomic_write_json;
use serde_json::{Value, json};
use std::sync::Mutex;

#[derive(Clone, Debug)]
struct RecordedTranscode {
    input: PathBuf,
    output: PathBuf,
    format: BundleFormat,
    bitrate: BundleBitrate,
    tags: AudioMetadataTags,
}

#[derive(Default)]
struct FakeTranscoder {
    calls: Mutex<Vec<RecordedTranscode>>,
}

impl FakeTranscoder {
    fn calls(&self) -> Vec<RecordedTranscode> {
        self.calls.lock().unwrap().clone()
    }
}

impl BundleAudioTranscoder for FakeTranscoder {
    fn transcode(
        &self,
        input_path: &Path,
        output_path: &Path,
        format: BundleFormat,
        bitrate: &BundleBitrate,
        tags: &AudioMetadataTags,
    ) -> Result<(), String> {
        self.calls.lock().unwrap().push(RecordedTranscode {
            input: input_path.to_path_buf(),
            output: output_path.to_path_buf(),
            format,
            bitrate: bitrate.clone(),
            tags: tags.clone(),
        });
        fs::write(
            output_path,
            format!("fake-{}-{}", format.as_str(), tags.title),
        )
        .map_err(|e| e.to_string())
    }
}

fn mk_tmp(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let d = std::env::temp_dir().join(format!(
        "maple-bundle-test-{}-{nanos}-{label}",
        std::process::id()
    ));
    fs::create_dir_all(&d).unwrap();
    d
}

fn s(items: &[&str]) -> Vec<String> {
    items.iter().map(|v| (*v).to_string()).collect()
}

fn seed_song(dir: &Path, slug: &str, tab_ext: Option<&str>) -> (PathBuf, PathBuf, SongCatalog) {
    let songs_dir = dir.join("songs");
    let song_dir = songs_dir.join(slug);
    fs::create_dir_all(&song_dir).unwrap();
    for mode in ["full", "no_bass", "bass", "drums"] {
        fs::write(song_dir.join(format!("{mode}.flac")), b"fLaC-audio").unwrap();
    }
    let mut tabs_json = Value::Null;
    if let Some(ext) = tab_ext {
        fs::write(song_dir.join(format!("tab.{ext}")), b"GP-TAB-DATA").unwrap();
        tabs_json = json!({
            "file": format!("{slug}/tab.{ext}"),
            "default_part": 3,
            "offset": -0.45,
            "unroll_repeats": true,
            "songsterr_url": "https://www.songsterr.com/a/wsa/tool-pneuma",
            "sync_anchors": [{ "bar": 4, "pass": 2, "time": 12.34 }]
        });
    }
    let songs_file = songs_dir.join("songs.json");
    let mut song_obj = json!({
        "slug": slug,
        "title": "Pneuma",
        "match": ["tool pneuma"],
        "duration": 713.5,
        "preset_sets": [{ "id": "set-1", "label": "Rig", "instrument": "bass", "members": ["u1", "u2"] }],
        "timelines": {
            "bass": [{ "time": 10.5, "scene": 2, "label": "Verse" }],
            "guitar": [{ "time": 20.0, "scene": 3, "label": "Chorus" }]
        },
        "loops": [{
            "id": "loop-1",
            "label": "Intro",
            "start_s": 0.0,
            "end_s": 16.0,
            "start_coord": { "bar": 1, "pass": 1, "beat": 1 },
            "end_coord": { "bar": 5, "pass": 1, "beat": 1 },
            "mastery": "learned",
            "best_clean_speed_pct": 105,
            "practice_time_s": 420,
            "last_practiced_at": "2026-12-01T12:00:00Z"
        }]
    });
    if !tabs_json.is_null() {
        song_obj["tabs"] = tabs_json;
    }
    let catalog_json = json!({
        "preset_links": { "uuid-1": [slug] },
        "preset_tab_parts": { "uuid-1": { slug: 3 } },
        "songs": [song_obj]
    });
    atomic_write_json(&songs_file, &catalog_json).unwrap();
    let catalog = SongCatalog::new(songs_file, songs_dir.clone());
    let exports_dir = dir.join("exports");
    (songs_dir, exports_dir, catalog)
}

#[test]
fn bitrate_format_and_cli_flag_parsing() {
    assert_eq!(BundleFormat::parse("m4a").unwrap(), BundleFormat::M4a);
    assert_eq!(BundleFormat::parse("OPUS").unwrap(), BundleFormat::Opus);
    assert_eq!(BundleFormat::parse("mp3").unwrap(), BundleFormat::Mp3);
    assert!(BundleFormat::parse("wav").is_err());

    assert_eq!(
        BundleBitrate::parse("192k", BundleFormat::M4a).unwrap(),
        BundleBitrate::Kbps(192)
    );
    assert_eq!(
        BundleBitrate::parse("128", BundleFormat::Opus).unwrap(),
        BundleBitrate::Kbps(128)
    );
    assert_eq!(
        BundleBitrate::parse("v2", BundleFormat::Mp3).unwrap(),
        BundleBitrate::Mp3Vbr(2)
    );
    assert!(BundleBitrate::parse("v2", BundleFormat::M4a).is_err());
    assert!(BundleBitrate::parse("v10", BundleFormat::Mp3).is_err());
    assert!(BundleBitrate::parse("32k", BundleFormat::Opus).is_err());
    assert!(BundleBitrate::parse("512k", BundleFormat::M4a).is_err());

    assert_eq!(
        validate_instruments("Drums, bass, bass").unwrap(),
        vec!["bass", "drums"]
    );
    assert!(validate_instruments("").is_err());
    assert!(validate_instruments("sax").is_err());

    let CliParse::Help = parse_export_cli_args(&s(&["--help"])).unwrap() else {
        panic!("expected help");
    };
    let custom_out = std::env::temp_dir().join("maple-custom-out");
    let custom_out_str = custom_out.to_string_lossy().into_owned();
    let CliParse::Run(opts) = parse_export_cli_args(&s(&[
        "pneuma",
        "--bitrate",
        "v4",
        "--format",
        "mp3",
        "--instruments",
        "bass,drums",
        "--no-tabs",
        "--no-zip",
        "--out",
        &custom_out_str,
    ]))
    .unwrap() else {
        panic!("expected parsed options");
    };
    assert_eq!(opts.slug, "pneuma");
    assert_eq!(opts.format, BundleFormat::Mp3);
    assert_eq!(opts.bitrate, BundleBitrate::Mp3Vbr(4));
    assert_eq!(opts.instruments, Some(s(&["bass", "drums"])));
    assert!(!opts.include_tabs);
    assert!(!opts.zip);
    assert_eq!(opts.out, Some(custom_out));

    assert!(parse_export_cli_args(&s(&[])).is_err());
    assert!(parse_export_cli_args(&s(&["Bad_Slug"])).is_err());
    assert!(parse_export_cli_args(&s(&["pneuma", "--bogus"])).is_err());
    assert!(parse_export_cli_args(&s(&["pneuma", "--instruments", ""])).is_err());
    assert!(parse_export_cli_args(&s(&["pneuma", "--instruments="])).is_err());

    let zip_path = std::env::temp_dir().join("maple-pneuma.zip");
    let zip_path_str = zip_path.to_string_lossy().into_owned();
    let CliParse::Run(imp) = parse_import_cli_args(&s(&[&zip_path_str, "--force"])).unwrap() else {
        panic!("expected import opts");
    };
    assert_eq!(imp.source, zip_path);
    assert!(imp.force);
    assert!(parse_import_cli_args(&s(&[])).is_err());
}

#[test]
fn export_bundle_zip_stored_strips_personal_state_and_preserves_tabs() {
    let dir = mk_tmp("export_zip");
    for ext in ["gp", "gp5"] {
        let sub = dir.join(ext);
        fs::create_dir_all(&sub).unwrap();
        let (songs_dir, exports_dir, catalog) = seed_song(&sub, "pneuma", Some(ext));
        let transcoder = FakeTranscoder::default();
        let progress_log = Mutex::new(Vec::new());
        let opts = ExportOptions {
            slug: "pneuma".to_string(),
            format: BundleFormat::M4a,
            bitrate: BundleBitrate::Kbps(192),
            instruments: Some(s(&["bass"])),
            include_tabs: true,
            zip: true,
            out: None,
        };
        let cb = |step: usize, total: usize, msg: &str| {
            progress_log
                .lock()
                .unwrap()
                .push((step, total, msg.to_string()));
        };
        let res = export_bundle(
            &opts,
            &songs_dir,
            &catalog,
            &exports_dir,
            &transcoder,
            Some(&cb),
        )
        .expect("export bundle");

        assert_eq!(res.output_path, exports_dir.join("pneuma-portable.zip"));
        assert_eq!(res.exported_mixes, vec!["full", "no_bass", "bass"]);
        assert_eq!(
            res.included_tab.as_deref(),
            Some(format!("tab.{ext}").as_str())
        );

        let calls = transcoder.calls();
        assert_eq!(calls.len(), 3);
        assert!(calls[0].input.ends_with("pneuma/full.flac"));
        assert!(calls[0].output.ends_with("full.m4a"));
        assert_eq!(calls[0].format, BundleFormat::M4a);
        assert_eq!(calls[0].bitrate, BundleBitrate::Kbps(192));
        assert_eq!(calls[0].tags.title, "Pneuma (Full)");
        assert_eq!(calls[0].tags.album, "Pneuma");
        assert_eq!(calls[0].tags.track, "1/3");
        assert_eq!(calls[1].tags.title, "Pneuma (No Bass)");
        assert_eq!(calls[2].tags.track, "3/3");
        assert!(!progress_log.lock().unwrap().is_empty());

        let mut archive = ZipArchive::new(File::open(&res.output_path).unwrap()).unwrap();
        let mut names = Vec::new();
        let mut song_json_raw = String::new();
        for i in 0..archive.len() {
            let mut e = archive.by_index(i).unwrap();
            assert_eq!(
                e.compression(),
                CompressionMethod::Stored,
                "entry {} must be ZIP_STORED",
                e.name()
            );
            assert!(e.name().starts_with("pneuma/"), "entry {}", e.name());
            names.push(e.name().to_string());
            if e.name() == "pneuma/song.json" {
                e.read_to_string(&mut song_json_raw).unwrap();
            }
        }
        assert!(names.contains(&format!("pneuma/tab.{ext}")));
        assert!(names.contains(&"pneuma/full.m4a".to_string()));
        assert!(names.contains(&"pneuma/no_bass.m4a".to_string()));
        assert!(names.contains(&"pneuma/bass.m4a".to_string()));
        assert!(!names.contains(&"pneuma/drums.m4a".to_string()));

        let parsed: Value = serde_json::from_str(&song_json_raw).unwrap();
        assert_eq!(parsed["schema_version"], 1);
        assert_eq!(parsed["slug"], "pneuma");
        assert_eq!(parsed["tabs"]["file"], format!("tab.{ext}"));
        assert_eq!(
            parsed["tabs"]["sync_anchors"],
            json!([{"bar": 4, "pass": 2, "time": 12.34}])
        );
        assert_eq!(
            parsed["tabs"]["songsterr_url"],
            "https://www.songsterr.com/a/wsa/tool-pneuma"
        );
        assert_eq!(parsed["export"]["format"], "m4a");
        assert_eq!(parsed["export"]["bitrate"], "192k");
        assert_eq!(parsed["export"]["instruments"], json!(["bass"]));
        assert!(parsed.get("preset_links").is_none());
        assert!(parsed.get("preset_sets").is_none());
        assert!(parsed.get("preset_tab_parts").is_none());
        let l0 = &parsed["loops"][0];
        assert_eq!(l0["id"], "loop-1");
        assert!(l0.get("mastery").is_none());
        assert!(l0.get("best_clean_speed_pct").is_none());
        assert!(l0.get("practice_time_s").is_none());
        assert!(l0.get("last_practiced_at").is_none());
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn export_bundle_empty_instrument_list_exports_full_only() {
    let dir = mk_tmp("export_full_only");
    let (songs_dir, exports_dir, catalog) = seed_song(&dir, "pneuma", Some("gp5"));
    let transcoder = FakeTranscoder::default();
    let opts = ExportOptions {
        slug: "pneuma".to_string(),
        format: BundleFormat::M4a,
        bitrate: BundleBitrate::Kbps(192),
        instruments: Some(Vec::new()),
        include_tabs: false,
        zip: false,
        out: None,
    };
    let res = export_bundle(&opts, &songs_dir, &catalog, &exports_dir, &transcoder, None)
        .expect("full-only export");

    assert_eq!(res.exported_mixes, vec!["full"]);
    assert!(res.included_tab.is_none());
    let calls = transcoder.calls();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].output.ends_with("full.m4a"));

    let raw = fs::read_to_string(res.output_path.join("song.json")).unwrap();
    let parsed: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(parsed["export"]["instruments"], json!([]));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn export_and_import_plain_folder_roundtrip() {
    let dir = mk_tmp("folder_roundtrip");
    let (songs_dir, exports_dir, catalog) = seed_song(&dir, "pneuma", Some("gp5"));
    let transcoder = FakeTranscoder::default();
    let opts = ExportOptions {
        slug: "pneuma".to_string(),
        format: BundleFormat::Opus,
        bitrate: BundleBitrate::Kbps(128),
        instruments: None,
        include_tabs: true,
        zip: false,
        out: None,
    };
    let exp = export_bundle(&opts, &songs_dir, &catalog, &exports_dir, &transcoder, None)
        .expect("plain folder export");
    assert_eq!(exp.output_path, exports_dir.join("pneuma"));
    assert!(exp.output_path.join("song.json").is_file());
    assert!(exp.output_path.join("full.opus").is_file());

    let dst_songs = dir.join("dest/songs");
    fs::create_dir_all(&dst_songs).unwrap();
    let mut dst_catalog = SongCatalog::new(dst_songs.join("songs.json"), dst_songs.clone());
    let preview = inspect_bundle(&exp.output_path, &dst_songs).expect("inspect folder");
    assert_eq!(preview.slug, "pneuma");
    assert_eq!(preview.format.as_deref(), Some("opus"));
    assert_eq!(preview.bitrate.as_deref(), Some("128k"));
    assert!(!preview.existing_song);
    assert!(preview.has_tabs);

    let imp = import_bundle(&exp.output_path, &dst_songs, &mut dst_catalog, false)
        .expect("import folder");
    assert_eq!(imp.slug, "pneuma");
    assert!(dst_songs.join("pneuma/full.opus").is_file());
    assert!(dst_songs.join("pneuma/tab.gp5").is_file());
    assert_eq!(dst_catalog.song_loops("pneuma").len(), 1);
    assert_eq!(
        dst_catalog.song_tabs_cfg("pneuma").sync_anchors,
        [SyncAnchor {
            bar: 4,
            pass: 2,
            time: 12.34
        }]
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn import_bundle_saves_one_sync_anchor_per_bar_and_pass() {
    let dir = mk_tmp("import_anchors");
    let source = dir.join("pneuma");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("full.opus"), b"audio").unwrap();
    fs::write(source.join("tab.gp5"), b"GP-TAB-DATA").unwrap();
    let metadata = json!({
        "schema_version": 1,
        "slug": "pneuma",
        "tabs": {"file": "tab.gp5", "sync_anchors": [
            {"bar": 4, "pass": 2, "time": 12.344},
            {"bar": 4, "time": 6.0},
            {"bar": 4, "pass": -1, "time": 6.127}
        ]}
    });
    atomic_write_json(&source.join("song.json"), &metadata).unwrap();

    let songs = dir.join("songs");
    fs::create_dir_all(&songs).unwrap();
    let file = songs.join("songs.json");
    let mut catalog = SongCatalog::new(file.clone(), songs.clone());
    import_bundle(&source, &songs, &mut catalog, false).unwrap();
    let saved: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    assert_eq!(
        saved["songs"][0]["tabs"]["sync_anchors"],
        json!([
            {"bar": 4, "pass": 1, "time": 6.13},
            {"bar": 4, "pass": 2, "time": 12.34}
        ])
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn import_rejects_traversal_absolute_symlink_missing_full_and_bad_slug() {
    let dir = mk_tmp("security");
    let songs_dir = dir.join("songs");
    fs::create_dir_all(&songs_dir).unwrap();

    let write_zip = |name: &str, entries: &[(&str, &[u8])]| -> PathBuf {
        let p = dir.join(name);
        let mut zw = ZipWriter::new(File::create(&p).unwrap());
        for (path, data) in entries {
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            zw.start_file(*path, opts).unwrap();
            zw.write_all(data).unwrap();
        }
        zw.finish().unwrap();
        p
    };

    let traversal = write_zip(
        "traversal.zip",
        &[("pneuma/full.m4a", b"ok"), ("../evil.txt", b"boom")],
    );
    assert!(
        inspect_bundle(&traversal, &songs_dir)
            .unwrap_err()
            .contains("traversal")
    );

    let absolute = write_zip(
        "abs.zip",
        &[("pneuma/full.m4a", b"ok"), ("/etc/passwd", b"root")],
    );
    assert!(
        inspect_bundle(&absolute, &songs_dir)
            .unwrap_err()
            .contains("absolute")
    );

    let backslash = write_zip(
        "backslash.zip",
        &[
            ("pneuma/full.m4a", b"ok"),
            ("pneuma\\..\\evil.txt", b"boom"),
        ],
    );
    assert!(
        inspect_bundle(&backslash, &songs_dir)
            .unwrap_err()
            .contains("backslash")
    );

    let symlink = dir.join("symlink.zip");
    {
        let mut zw = ZipWriter::new(File::create(&symlink).unwrap());
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zw.start_file("pneuma/full.m4a", opts).unwrap();
        zw.write_all(b"ok").unwrap();
        zw.add_symlink("pneuma/link.m4a", "/etc/passwd", opts)
            .unwrap();
        zw.finish().unwrap();
    }
    assert!(
        inspect_bundle(&symlink, &songs_dir)
            .unwrap_err()
            .contains("symlink")
    );

    let missing_full = write_zip("no-full.zip", &[("pneuma/bass.m4a", b"ok")]);
    assert!(
        inspect_bundle(&missing_full, &songs_dir)
            .unwrap_err()
            .contains("full")
    );

    let bad_slug = write_zip("bad-slug.zip", &[("Bad_Slug/full.m4a", b"ok")]);
    assert!(inspect_bundle(&bad_slug, &songs_dir).is_err());

    let bad_schema = write_zip(
        "bad-schema.zip",
        &[
            ("pneuma/full.m4a", b"ok"),
            (
                "pneuma/song.json",
                br#"{"schema_version":99,"slug":"pneuma"}"#,
            ),
        ],
    );
    assert!(
        inspect_bundle(&bad_schema, &songs_dir)
            .unwrap_err()
            .contains("schema_version")
    );

    let dup_mix = write_zip(
        "dup-mix.zip",
        &[("pneuma/full.m4a", b"ok"), ("pneuma/full.opus", b"dup")],
    );
    assert!(
        inspect_bundle(&dup_mix, &songs_dir)
            .unwrap_err()
            .contains("duplicate Audio Mix")
    );

    let dup_tab = write_zip(
        "dup-tab.zip",
        &[
            ("pneuma/full.m4a", b"ok"),
            ("pneuma/tab.gp", b"a"),
            ("pneuma/tab.gp5", b"b"),
        ],
    );
    assert!(
        inspect_bundle(&dup_tab, &songs_dir)
            .unwrap_err()
            .contains("duplicate Tabs")
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn import_conflict_refuses_lossless_and_force_merges_and_cleans_stale_files() {
    let dir = mk_tmp("conflict_force");
    let (src_songs, exports_dir, src_catalog) = seed_song(&dir, "pneuma", Some("gp"));
    let transcoder = FakeTranscoder::default();
    let exp = export_bundle(
        &ExportOptions {
            slug: "pneuma".to_string(),
            format: BundleFormat::M4a,
            bitrate: BundleBitrate::Kbps(192),
            instruments: Some(s(&["bass"])),
            include_tabs: true,
            zip: true,
            out: None,
        },
        &src_songs,
        &src_catalog,
        &exports_dir,
        &transcoder,
        None,
    )
    .unwrap();

    // Prepare destination with lossless .flac mixes, a stale tab.gp5, local presets, and mastery.
    let dst_dir = dir.join("dst");
    let (dst_songs, _, mut dst_catalog) = seed_song(&dst_dir, "pneuma", Some("gp5"));
    assert!(dst_catalog.song_has_lossless_full("pneuma"));

    // Default import must refuse and call out lossless .flac.
    let err = import_bundle(&exp.output_path, &dst_songs, &mut dst_catalog, false)
        .expect_err("expected refusal without --force");
    assert!(
        err.contains("lossless") && err.contains(".flac"),
        "got: {err}"
    );
    assert!(dst_songs.join("pneuma/full.flac").is_file());

    // Force import replaces covered modes, removes stale .flac and tab.gp5, preserves unreplaced drums.flac.
    let res =
        import_bundle(&exp.output_path, &dst_songs, &mut dst_catalog, true).expect("force import");
    assert!(res.overwritten_existing);
    assert!(res.replaced_lossless);

    let target_song = dst_songs.join("pneuma");
    assert!(target_song.join("full.m4a").is_file());
    assert!(!target_song.join("full.flac").exists());
    assert!(target_song.join("no_bass.m4a").is_file());
    assert!(!target_song.join("no_bass.flac").exists());
    assert!(target_song.join("bass.m4a").is_file());
    assert!(!target_song.join("bass.flac").exists());
    // drums was not in the bundle so it remains untouched.
    assert!(target_song.join("drums.flac").is_file());
    // stale tab.gp5 removed in favor of tab.gp.
    assert!(target_song.join("tab.gp").is_file());
    assert!(!target_song.join("tab.gp5").exists());

    // Local preset links, preset sets, preset_tab_parts, match prefixes, and loop mastery survive.
    let saved: Value =
        serde_json::from_str(&fs::read_to_string(dst_songs.join("songs.json")).unwrap()).unwrap();
    assert_eq!(saved["preset_links"]["uuid-1"], json!(["pneuma"]));
    assert_eq!(saved["preset_tab_parts"]["uuid-1"]["pneuma"], 3);
    assert_eq!(saved["songs"][0]["match"], json!(["tool pneuma"]));
    assert_eq!(saved["songs"][0]["preset_sets"][0]["id"], "set-1");
    let loops = dst_catalog.song_loops("pneuma");
    assert_eq!(loops[0].mastery, MasteryState::Learned);
    assert_eq!(loops[0].best_clean_speed_pct, Some(105));
    assert_eq!(loops[0].practice_time_s, 420);
    // Active full mix discovery now resolves to imported .m4a (not shadowed by old .flac).
    assert!(!dst_catalog.song_has_lossless_full("pneuma"));
    assert_eq!(
        dst_catalog
            .song_track_paths("pneuma")
            .get("full")
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str()),
        Some("full.m4a")
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_runners_export_and_import_return_expected_exit_codes() {
    let dir = mk_tmp("cli_runners");
    let (songs_dir, exports_dir, catalog) = seed_song(&dir, "pneuma", Some("gp5"));
    let transcoder = FakeTranscoder::default();

    assert_eq!(
        run_export_cli(
            &s(&["--help"]),
            &songs_dir,
            &catalog,
            &exports_dir,
            &transcoder
        ),
        0
    );
    assert_eq!(
        run_export_cli(
            &s(&["pneuma", "--format", "opus"]),
            &songs_dir,
            &catalog,
            &exports_dir,
            &transcoder
        ),
        0
    );
    assert!(exports_dir.join("pneuma-portable.zip").is_file());

    let dst_songs = dir.join("cli_dst/songs");
    fs::create_dir_all(&dst_songs).unwrap();
    let mut dst_catalog = SongCatalog::new(dst_songs.join("songs.json"), dst_songs.clone());
    let zip_arg = exports_dir
        .join("pneuma-portable.zip")
        .to_string_lossy()
        .to_string();
    let notified = std::cell::RefCell::new(Vec::<Option<String>>::new());
    let record = |slug: Option<&str>| notified.borrow_mut().push(slug.map(str::to_string));

    assert_eq!(
        run_import_cli_with_notifier(&s(&["--help"]), &dst_songs, &mut dst_catalog, &record),
        0
    );
    assert!(notified.borrow().is_empty());

    assert_eq!(
        run_import_cli_with_notifier(&s(&[]), &dst_songs, &mut dst_catalog, &record),
        2
    );
    assert!(notified.borrow().is_empty());

    assert_eq!(
        run_import_cli_with_notifier(&s(&[&zip_arg]), &dst_songs, &mut dst_catalog, &record),
        0
    );
    assert_eq!(*notified.borrow(), vec![Some("pneuma".to_string())]);

    // Second import without --force fails with exit code 1 and does not notify.
    notified.borrow_mut().clear();
    assert_eq!(
        run_import_cli_with_notifier(&s(&[&zip_arg]), &dst_songs, &mut dst_catalog, &record),
        1
    );
    assert!(notified.borrow().is_empty());

    // With --force succeeds and notifies with imported slug.
    assert_eq!(
        run_import_cli_with_notifier(
            &s(&[&zip_arg, "--force"]),
            &dst_songs,
            &mut dst_catalog,
            &record
        ),
        0
    );
    assert_eq!(*notified.borrow(), vec![Some("pneuma".to_string())]);

    let _ = fs::remove_dir_all(&dir);
}
