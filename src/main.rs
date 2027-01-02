mod icons;
mod tab_view;
mod ui;
mod waveform;

pub use maple_core::tab_timing;
use maple_core::{
    app_state, audio_codec, audio_io, audio_settings, bias_audio, bias_library, click_audio,
    count_in, ctl_ipc, ffmpeg_decoder, focusrite_control, gp_parser, hypr, instrument_detection,
    instrument_detector, lick_library, metronome, midi, mpv, playback_coordinator, practice_groove,
    practice_rec, practice_routine, prefs, preset_set_editor, rec_controller, rec_store,
    recall_buffer, repertoire, retune, setup_session, song_bundle, song_catalog, song_picker,
    stems, sync_data, tab_info, tab_sync, tabs_converter, tabs_session, tabs_sourcing, theme,
    toolbar_dropdowns, tuner, tuner_session, util,
};

use std::fs;
#[cfg(unix)]
use std::fs::OpenOptions;
#[cfg(unix)]
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordLaunchRequest {
    pub slug: Option<String>,
    pub explicit_dir: Option<PathBuf>,
}

/// Non-persisting runtime flags used by `./scripts/capture-ui`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaptureOptions {
    pub theme: Option<theme::ThemeMode>,
    pub size: Option<(i32, i32)>,
    pub open_surface: Option<String>,
    pub tabs_collapsed: bool,
}

impl CaptureOptions {
    pub fn is_active(&self) -> bool {
        self.theme.is_some()
            || self.size.is_some()
            || self.open_surface.is_some()
            || self.tabs_collapsed
    }
}

fn parse_capture_size(raw: &str) -> Option<(i32, i32)> {
    let lower = raw.trim().to_ascii_lowercase();
    let (ws, hs) = lower.split_once('x')?;
    let w: i32 = ws.trim().parse().ok()?;
    let h: i32 = hs.trim().parse().ok()?;
    if w >= 200 && h >= 200 {
        Some((w, h))
    } else {
        None
    }
}

#[derive(Debug, PartialEq, Eq)]
enum CliAction {
    Help,
    UsageError(String),
    RunGui {
        record: Option<RecordLaunchRequest>,
        capture: CaptureOptions,
    },
    SyncExport,
    SyncRestore,
    SyncMidi {
        write_live: bool,
        force: bool,
    },
    Separate {
        args: Vec<String>,
    },
    TabInfo {
        args: Vec<String>,
    },
    TabSync {
        args: Vec<String>,
    },
    Audio {
        args: Vec<String>,
    },
    Export {
        args: Vec<String>,
    },
    Import {
        args: Vec<String>,
    },
    Reload {
        args: Vec<String>,
    },
    InstallBundlePresets {
        dir: PathBuf,
    },
}

fn parse_record_target(raw: &str) -> RecordLaunchRequest {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return RecordLaunchRequest {
            slug: None,
            explicit_dir: None,
        };
    }
    let p = PathBuf::from(trimmed);
    if trimmed.contains('/') || p.is_dir() {
        let slug = p
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let abs = fs::canonicalize(&p).unwrap_or(p);
        RecordLaunchRequest {
            slug,
            explicit_dir: Some(abs),
        }
    } else {
        RecordLaunchRequest {
            slug: Some(trimmed.to_string()),
            explicit_dir: None,
        }
    }
}

fn format_top_level_usage() -> String {
    [
        "Usage: maple [COMMAND | OPTIONS]",
        "",
        "Commands:",
        "  separate          Separate Song audio into Stems and Audio Mixes",
        "  tab-info          Inspect Guitar Pro Tabs metadata and Parts",
        "  tab-sync          Align Tabs measures with Song audio",
        "  audio             Manage BIAS FX 2 audio utilities",
        "  export            Export a portable Song Bundle",
        "  import            Import a portable Song Bundle",
        "  reload            Reload Song Catalog and Tabs in a running Maple instance",
        "",
        "Options:",
        "  --record [TARGET] Launch or forward to Recording Session",
        "  --sync-export     Export local data to the sync repository",
        "  --sync-restore    Restore local data from the sync repository",
        "  --sync-midi       Sync MIDI mappings (--live, --force)",
        "  -h, --help        Show this help message and exit",
        "",
        "Run `maple <subcommand> --help` for subcommand options.",
        "",
    ]
    .join("\n")
}

fn parse_args() -> CliAction {
    let args: Vec<String> = std::env::args().skip(1).collect();
    parse_args_from(&args)
}

fn parse_args_from(args: &[String]) -> CliAction {
    if let Some(first) = args.first().map(|s| s.as_str()) {
        match first {
            "-h" | "--help" | "help" => return CliAction::Help,
            "--sync-export" => return CliAction::SyncExport,
            "--sync-restore" => return CliAction::SyncRestore,
            "--sync-midi" => {
                let write_live = args.iter().any(|a| a == "--live");
                let force = args.iter().any(|a| a == "--force");
                return CliAction::SyncMidi { write_live, force };
            }
            "separate" | "--separate" => {
                return CliAction::Separate {
                    args: args[1..].to_vec(),
                };
            }
            "tab-info" | "--tab-info" => {
                return CliAction::TabInfo {
                    args: args[1..].to_vec(),
                };
            }
            "tab-sync" | "--tab-sync" => {
                return CliAction::TabSync {
                    args: args[1..].to_vec(),
                };
            }
            "audio" | "--audio" => {
                return CliAction::Audio {
                    args: args[1..].to_vec(),
                };
            }
            "export" | "--export" => {
                return CliAction::Export {
                    args: args[1..].to_vec(),
                };
            }
            "import" | "--import" => {
                return CliAction::Import {
                    args: args[1..].to_vec(),
                };
            }
            "reload" | "--reload" => {
                return CliAction::Reload {
                    args: args[1..].to_vec(),
                };
            }
            "--install-bundle-presets" => {
                return match args.get(1) {
                    Some(dir) if !dir.trim().is_empty() && !dir.starts_with('-') => {
                        if let Some(extra) = args.get(2) {
                            CliAction::UsageError(format!(
                                "unexpected argument `{extra}` after --install-bundle-presets <dir>"
                            ))
                        } else {
                            CliAction::InstallBundlePresets {
                                dir: PathBuf::from(dir),
                            }
                        }
                    }
                    _ => CliAction::UsageError(
                        "--install-bundle-presets requires a <dir> argument".to_string(),
                    ),
                };
            }
            _ => {}
        }
    }
    parse_gui_args(args)
}

fn parse_gui_args(args: &[String]) -> CliAction {
    let mut record: Option<RecordLaunchRequest> = None;
    let mut capture = CaptureOptions::default();
    let mut i = 0;

    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "--record" => {
                if record.is_some() {
                    return CliAction::UsageError("duplicate `--record` flag".to_string());
                }
                let target = match args.get(i + 1) {
                    Some(next) if !next.starts_with('-') => {
                        i += 1;
                        next.as_str()
                    }
                    _ => "",
                };
                record = Some(parse_record_target(target));
            }
            "--capture-theme" => {
                let Some(val) = args.get(i + 1) else {
                    return CliAction::UsageError(
                        "`--capture-theme` requires one of: dark, light, system".to_string(),
                    );
                };
                let theme_mode = match val.trim().to_ascii_lowercase().as_str() {
                    "dark" => theme::ThemeMode::Dark,
                    "light" => theme::ThemeMode::Light,
                    "system" => theme::ThemeMode::System,
                    _ => {
                        return CliAction::UsageError(format!(
                            "invalid `--capture-theme` value `{val}` (expected dark, light, or system)"
                        ));
                    }
                };
                capture.theme = Some(theme_mode);
                i += 1;
            }
            "--capture-size" => {
                let Some(val) = args.get(i + 1) else {
                    return CliAction::UsageError(
                        "`--capture-size` requires a `<W>x<H>` value (minimum 200x200)".to_string(),
                    );
                };
                let Some((w, h)) = parse_capture_size(val) else {
                    return CliAction::UsageError(format!(
                        "invalid `--capture-size` value `{val}` (expected `<W>x<H>` with both >= 200)"
                    ));
                };
                capture.size = Some((w, h));
                i += 1;
            }
            "--capture-open" => {
                let Some(val) = args.get(i + 1) else {
                    return CliAction::UsageError(
                        "`--capture-open` requires a non-empty surface name".to_string(),
                    );
                };
                let trimmed = val.trim();
                if trimmed.is_empty() || trimmed.starts_with('-') {
                    return CliAction::UsageError(format!(
                        "invalid `--capture-open` value `{val}`"
                    ));
                }
                capture.open_surface = Some(trimmed.to_ascii_lowercase());
                i += 1;
            }
            "--capture-tabs-collapsed" => {
                capture.tabs_collapsed = true;
            }
            _ if arg.starts_with('-') => {
                return CliAction::UsageError(format!("unknown flag `{arg}`"));
            }
            _ => {
                return CliAction::UsageError(format!("unexpected argument `{arg}`"));
            }
        }
        i += 1;
    }

    CliAction::RunGui { record, capture }
}

fn forward_record_request(req: &RecordLaunchRequest) -> bool {
    let line = ctl_ipc::encode_record_line(req.slug.as_deref(), req.explicit_dir.as_deref());
    ctl_ipc::send_ctl_ipc_line(&line).is_ok()
}

fn resolve_repo_or_exit() -> std::path::PathBuf {
    match sync_data::resolve_repo_dir() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}

fn main() {
    let action = parse_args();
    match action {
        CliAction::Help => {
            print!("{}", format_top_level_usage());
        }
        CliAction::UsageError(msg) => {
            eprintln!("error: {msg}");
            eprintln!("Run `maple --help` for usage.");
            std::process::exit(2);
        }
        CliAction::SyncExport => {
            let repo = resolve_repo_or_exit();
            std::process::exit(sync_data::cmd_export(&repo));
        }
        CliAction::SyncRestore => {
            let repo = resolve_repo_or_exit();
            std::process::exit(sync_data::cmd_restore(&repo));
        }
        CliAction::SyncMidi { write_live, force } => {
            let repo = resolve_repo_or_exit();
            std::process::exit(sync_data::cmd_sync_midi(&repo, write_live, force));
        }
        CliAction::Separate { args } => {
            std::process::exit(stems::cmd_separate(&args));
        }
        CliAction::TabInfo { args } => {
            std::process::exit(tab_info::cmd_tab_info(&args));
        }
        CliAction::TabSync { args } => {
            std::process::exit(tab_sync::cmd_tab_sync(&args));
        }
        CliAction::Audio { args } => {
            std::process::exit(bias_audio::cmd_audio(&args));
        }
        CliAction::Export { args } => {
            let songs_dir = util::songs_dir_path();
            let catalog =
                song_catalog::SongCatalog::new(util::songs_file_path(), songs_dir.clone());
            std::process::exit(song_bundle::run_export_cli(
                &args,
                &songs_dir,
                &catalog,
                &util::exports_dir_path(),
                &ffmpeg_decoder::FfmpegBundleTranscoder,
            ));
        }
        CliAction::Import { args } => {
            let songs_dir = util::songs_dir_path();
            let mut catalog =
                song_catalog::SongCatalog::new(util::songs_file_path(), songs_dir.clone());
            std::process::exit(song_bundle::run_import_cli(&args, &songs_dir, &mut catalog));
        }
        CliAction::Reload { args } => {
            std::process::exit(ctl_ipc::cmd_reload(&args));
        }
        CliAction::InstallBundlePresets { dir } => {
            std::process::exit(sync_data::cmd_install_bundle_presets(&dir));
        }
        CliAction::RunGui { record, capture } => {
            #[cfg(unix)]
            let lock_guard = {
                let lock_path = util::runtime_dir().join("maple.lock");
                let lock_file = OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(false)
                    .open(&lock_path)
                    .expect("open lockfile");
                let rc =
                    unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
                if rc != 0 {
                    if let Some(req) = record
                        && forward_record_request(&req)
                    {
                        return;
                    }
                    eprintln!(
                        "maple is already running (lock held: {})",
                        lock_path.display()
                    );
                    return;
                }
                lock_file
            };
            #[cfg(windows)]
            let lock_guard = {
                use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
                use windows::Win32::System::Threading::CreateMutexW;
                use windows::core::w;
                let handle = unsafe { CreateMutexW(None, false, w!("Local\\MapleSingleInstance")) }
                    .expect("create single-instance mutex");
                if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
                    if let Some(req) = record
                        && forward_record_request(&req)
                    {
                        return;
                    }
                    eprintln!("maple is already running");
                    return;
                }
                handle
            };

            let _ = practice_rec::sweep_stale_temp_files(&practice_rec::practice_temp_dir());
            let player = mpv::MpvPlayer::new();
            let main_loop = ui::run(player.clone(), record, capture);
            main_loop.run();
            player.stop_and_close();
            #[cfg(unix)]
            let _ = fs::remove_file(util::ctl_sock_path());
            #[cfg(windows)]
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(lock_guard);
            }
            #[cfg(unix)]
            drop(lock_guard);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::path::Path;

    #[cfg(unix)]
    #[test]
    fn test_real_pneuma_gp5_and_gp() {
        let gp5 = Path::new("/home/mito/Downloads/Tool - Pneuma.gp5");
        if gp5.is_file() {
            let sc = gp_parser::parse_tab_file(gp5).expect("parse Pneuma.gp5");
            assert_eq!(sc.bar_count, 298);
            assert_eq!(sc.parts.len(), 5);
            let bass = sc
                .parts
                .iter()
                .find(|p| p.name.to_ascii_lowercase().contains("bass"))
                .unwrap();
            assert_eq!(bass.tuning_midi, vec![43, 38, 33, 26]);
            let timing = tab_timing::TabTimingMap::raw(&sc);
            assert!(timing.slots().len() > 200);
        }
        let gp = Path::new("/home/mito/Documents/BIAS-FX2/songs/pneuma/tab.gp");
        if gp.is_file() {
            let sc = gp_parser::parse_tab_file(gp).expect("parse Pneuma tab.gp");
            assert!(sc.bar_count > 100);
            assert!(!sc.parts.is_empty());
        }
        let mm = Path::new("/home/mito/Documents/BIAS-FX2/songs/my-medicine/tab.gp5");
        if mm.is_file() {
            let sc = gp_parser::parse_tab_file(mm).expect("parse My Medicine tab.gp5");
            assert_eq!(sc.bar_count, 61);
            assert_eq!(sc.parts.len(), 5);
            assert_eq!(sc.parts[3].name, "Mark Damon");
            assert_eq!(sc.parts[3].string_count, 4);
        }
    }

    #[test]
    fn test_util_time_and_offset() {
        assert_eq!(util::fmt_time(198.0), "3:18");
        assert_eq!(util::fmt_time_cs(198.25), "3:18.25");
        assert_eq!(util::parse_time("3:18.25", 500.0), Some(198.25));
        assert_eq!(util::fmt_offset(0.78), "+0.78s");
        assert_eq!(util::parse_offset("-1.25s"), Some(-1.25));
    }

    fn strs(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn test_top_level_usage_lists_user_commands_and_omits_internal_flags() {
        let usage = format_top_level_usage();
        for expected in [
            "separate",
            "tab-info",
            "tab-sync",
            "audio",
            "export",
            "import",
            "reload",
            "--record",
            "--sync-export",
            "--sync-restore",
            "--sync-midi",
            "-h",
            "--help",
            "maple <subcommand> --help",
        ] {
            assert!(
                usage.contains(expected),
                "expected top-level usage to contain `{expected}`, got:\n{usage}"
            );
        }
        assert!(
            !usage.contains("--capture-"),
            "top-level usage must omit internal --capture-* flags"
        );
        assert!(
            !usage.contains("--install-bundle-presets"),
            "top-level usage must omit internal --install-bundle-presets flag"
        );
    }

    #[test]
    fn test_parse_args_from_help_flags() {
        assert_eq!(parse_args_from(&strs(&["-h"])), CliAction::Help);
        assert_eq!(parse_args_from(&strs(&["--help"])), CliAction::Help);
        assert_eq!(parse_args_from(&strs(&["help"])), CliAction::Help);
    }

    #[test]
    fn test_parse_args_from_subcommands_and_aliases() {
        assert_eq!(
            parse_args_from(&strs(&["--sync-export"])),
            CliAction::SyncExport
        );
        assert_eq!(
            parse_args_from(&strs(&["--sync-restore"])),
            CliAction::SyncRestore
        );
        assert_eq!(
            parse_args_from(&strs(&["--sync-midi"])),
            CliAction::SyncMidi {
                write_live: false,
                force: false,
            }
        );
        assert_eq!(
            parse_args_from(&strs(&["--sync-midi", "--live", "--force"])),
            CliAction::SyncMidi {
                write_live: true,
                force: true,
            }
        );
        assert_eq!(
            parse_args_from(&strs(&["separate", "--help"])),
            CliAction::Separate {
                args: strs(&["--help"]),
            }
        );
        assert_eq!(
            parse_args_from(&strs(&["--separate", "song"])),
            CliAction::Separate {
                args: strs(&["song"]),
            }
        );
        assert_eq!(
            parse_args_from(&strs(&["tab-info", "--tab", "a.gp5"])),
            CliAction::TabInfo {
                args: strs(&["--tab", "a.gp5"]),
            }
        );
        assert_eq!(
            parse_args_from(&strs(&["--tab-info", "song"])),
            CliAction::TabInfo {
                args: strs(&["song"]),
            }
        );
        assert_eq!(
            parse_args_from(&strs(&["tab-sync", "a"])),
            CliAction::TabSync { args: strs(&["a"]) }
        );
        assert_eq!(
            parse_args_from(&strs(&["--tab-sync", "a"])),
            CliAction::TabSync { args: strs(&["a"]) }
        );
        assert_eq!(
            parse_args_from(&strs(&["audio", "status"])),
            CliAction::Audio {
                args: strs(&["status"]),
            }
        );
        assert_eq!(
            parse_args_from(&strs(&["--audio", "status"])),
            CliAction::Audio {
                args: strs(&["status"]),
            }
        );
        assert_eq!(
            parse_args_from(&strs(&["export", "song"])),
            CliAction::Export {
                args: strs(&["song"]),
            }
        );
        assert_eq!(
            parse_args_from(&strs(&["--export", "song"])),
            CliAction::Export {
                args: strs(&["song"]),
            }
        );
        assert_eq!(
            parse_args_from(&strs(&["import", "bundle.zip"])),
            CliAction::Import {
                args: strs(&["bundle.zip"]),
            }
        );
        assert_eq!(
            parse_args_from(&strs(&["--import", "bundle.zip"])),
            CliAction::Import {
                args: strs(&["bundle.zip"]),
            }
        );
        assert_eq!(
            parse_args_from(&strs(&["reload"])),
            CliAction::Reload { args: vec![] }
        );
        assert_eq!(
            parse_args_from(&strs(&["--reload", "kin", "--if-running"])),
            CliAction::Reload {
                args: strs(&["kin", "--if-running"]),
            }
        );
        assert_eq!(
            parse_args_from(&strs(&["--install-bundle-presets", "presets_dir"])),
            CliAction::InstallBundlePresets {
                dir: PathBuf::from("presets_dir"),
            }
        );
    }

    #[test]
    fn test_parse_args_from_gui_record_and_capture_combinations() {
        assert_eq!(
            parse_args_from(&[]),
            CliAction::RunGui {
                record: None,
                capture: CaptureOptions::default(),
            }
        );
        assert_eq!(
            parse_args_from(&strs(&["--record"])),
            CliAction::RunGui {
                record: Some(RecordLaunchRequest {
                    slug: None,
                    explicit_dir: None,
                }),
                capture: CaptureOptions::default(),
            }
        );
        assert_eq!(
            parse_args_from(&strs(&["--record", "my-song"])),
            CliAction::RunGui {
                record: Some(RecordLaunchRequest {
                    slug: Some("my-song".to_string()),
                    explicit_dir: None,
                }),
                capture: CaptureOptions::default(),
            }
        );
        let combined_record_first = parse_args_from(&strs(&[
            "--record",
            "my-song",
            "--capture-theme",
            "LIGHT",
            "--capture-size",
            "560x720",
            "--capture-open",
            "Songs",
            "--capture-tabs-collapsed",
        ]));
        let combined_capture_first = parse_args_from(&strs(&[
            "--capture-theme",
            "light",
            "--capture-size",
            "560x720",
            "--capture-open",
            "songs",
            "--capture-tabs-collapsed",
            "--record",
            "my-song",
        ]));
        let expected_combined = CliAction::RunGui {
            record: Some(RecordLaunchRequest {
                slug: Some("my-song".to_string()),
                explicit_dir: None,
            }),
            capture: CaptureOptions {
                theme: Some(theme::ThemeMode::Light),
                size: Some((560, 720)),
                open_surface: Some("songs".to_string()),
                tabs_collapsed: true,
            },
        };
        assert_eq!(combined_record_first, expected_combined);
        assert_eq!(combined_capture_first, expected_combined);

        assert_eq!(
            parse_args_from(&strs(&["--record", "--capture-tabs-collapsed"])),
            CliAction::RunGui {
                record: Some(RecordLaunchRequest {
                    slug: None,
                    explicit_dir: None,
                }),
                capture: CaptureOptions {
                    tabs_collapsed: true,
                    ..CaptureOptions::default()
                },
            }
        );
    }

    #[test]
    fn test_parse_args_from_rejects_unknown_and_malformed_args() {
        let invalid_cases: &[&[&str]] = &[
            &["--unknown"],
            &["bogus"],
            &["--install-bundle-presets"],
            &["--install-bundle-presets", ""],
            &["--install-bundle-presets", "--other"],
            &["--install-bundle-presets", "dir", "extra"],
            &["--capture-theme"],
            &["--capture-theme", "sepia"],
            &["--capture-size"],
            &["--capture-size", "bad"],
            &["--capture-size", "100x720"],
            &["--capture-size", "720x100"],
            &["--capture-open"],
            &["--capture-open", "   "],
            &["--capture-open", "--oops"],
            &["--record", "a", "--record", "b"],
            &["--record", "a", "unexpected"],
        ];
        for case in invalid_cases {
            let action = parse_args_from(&strs(case));
            assert!(
                matches!(action, CliAction::UsageError(_)),
                "expected UsageError for {case:?}, got {action:?}"
            );
        }
    }

    #[test]
    fn test_capture_options_is_active() {
        let empty = CaptureOptions::default();
        assert!(!empty.is_active());

        let CliAction::RunGui { capture, .. } = parse_args_from(&strs(&[
            "--capture-theme",
            "system",
            "--capture-size",
            "560x720",
            "--capture-open",
            "Songs",
            "--capture-tabs-collapsed",
        ])) else {
            panic!("expected RunGui");
        };
        assert!(capture.is_active());
        assert_eq!(capture.theme, Some(theme::ThemeMode::System));
        assert_eq!(capture.size, Some((560, 720)));
        assert_eq!(capture.open_surface.as_deref(), Some("songs"));
        assert!(capture.tabs_collapsed);
    }
}
