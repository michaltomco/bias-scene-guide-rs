mod app_state;
mod audio_codec;
mod audio_io;
mod audio_settings;
mod bias_audio;
mod bias_library;
mod click_audio;
mod ffmpeg_decoder;
mod focusrite_control;
mod gp_parser;
mod hypr;
mod icons;
mod instrument_detection;
mod instrument_detector;
mod lick_library;
mod metronome;
mod midi;
mod mpv;
mod playback_coordinator;
mod practice_groove;
mod practice_rec;
mod practice_routine;
mod prefs;
mod preset_set_editor;
mod rec_controller;
mod rec_store;
mod recall_buffer;
mod repertoire;
mod retune;
mod setup_session;
mod song_bundle;
mod song_catalog;
mod song_picker;
mod stems;
mod sync_data;
mod tab_info;
mod tab_sync;
mod tab_view;
mod tabs_converter;
mod tabs_session;
mod tabs_sourcing;
mod theme;
mod toolbar_dropdowns;
mod tuner;
mod tuner_session;
mod ui;
mod util;
mod waveform;

use serde_json::json;
use std::fs;
#[cfg(unix)]
use std::fs::OpenOptions;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::io::AsRawFd;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

#[derive(Clone, Debug)]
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

    pub fn parse_from_args(args: &[String]) -> Self {
        let mut opts = Self::default();
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--capture-theme" => {
                    if let Some(val) = args.get(i + 1) {
                        opts.theme = Some(theme::ThemeMode::from_str_lossy(val));
                        i += 1;
                    }
                }
                "--capture-size" => {
                    if let Some(val) = args.get(i + 1)
                        && let Some((w, h)) = parse_capture_size(val)
                    {
                        opts.size = Some((w, h));
                        i += 1;
                    }
                }
                "--capture-open" => {
                    if let Some(val) = args.get(i + 1) {
                        opts.open_surface = Some(val.trim().to_ascii_lowercase());
                        i += 1;
                    }
                }
                "--capture-tabs-collapsed" => {
                    opts.tabs_collapsed = true;
                }
                _ => {}
            }
            i += 1;
        }
        opts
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

enum CliAction {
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

fn parse_args() -> CliAction {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(first) = args.first().map(|s| s.as_str()) {
        match first {
            "--sync-export" => return CliAction::SyncExport,
            "--sync-restore" => return CliAction::SyncRestore,
            "--sync-midi" => {
                let write_live = args.iter().any(|a| a == "--live");
                let force = args.iter().any(|a| a == "--force");
                return CliAction::SyncMidi { write_live, force };
            }
            "--record" => {
                let target = args.get(1).map(|s| s.as_str()).unwrap_or("");
                return CliAction::RunGui {
                    record: Some(parse_record_target(target)),
                    capture: CaptureOptions::parse_from_args(&args),
                };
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
            "--install-bundle-presets" => {
                if let Some(dir) = args.get(1) {
                    return CliAction::InstallBundlePresets {
                        dir: PathBuf::from(dir),
                    };
                }
            }
            _ => {}
        }
    }
    CliAction::RunGui {
        record: None,
        capture: CaptureOptions::parse_from_args(&args),
    }
}

fn forward_record_request(req: &RecordLaunchRequest) -> bool {
    let payload = json!({
        "cmd": "record",
        "slug": req.slug,
        "dir": req.explicit_dir.as_ref().map(|p| p.to_string_lossy().to_string()),
    });
    let line = format!("{}\n", payload);
    #[cfg(unix)]
    {
        let sock_path = util::ctl_sock_path();
        let Ok(mut stream) = UnixStream::connect(&sock_path) else {
            return false;
        };
        stream.write_all(line.as_bytes()).is_ok()
    }
    #[cfg(windows)]
    {
        let Ok(mut pipe) = std::fs::OpenOptions::new()
            .write(true)
            .open(r"\\.\pipe\maple-ctl")
        else {
            return false;
        };
        pipe.write_all(line.as_bytes()).is_ok()
    }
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
            let slots = gp_parser::build_playback_slots(&sc);
            assert!(slots.len() > 200);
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

    #[test]
    fn test_capture_options_parse_and_active() {
        let empty = CaptureOptions::parse_from_args(&[]);
        assert!(!empty.is_active());

        let args = vec![
            "--capture-theme".to_string(),
            "light".to_string(),
            "--capture-size".to_string(),
            "560x720".to_string(),
            "--capture-open".to_string(),
            "Songs".to_string(),
            "--capture-tabs-collapsed".to_string(),
        ];
        let parsed = CaptureOptions::parse_from_args(&args);
        assert!(parsed.is_active());
        assert_eq!(parsed.theme, Some(theme::ThemeMode::Light));
        assert_eq!(parsed.size, Some((560, 720)));
        assert_eq!(parsed.open_surface.as_deref(), Some("songs"));
        assert!(parsed.tabs_collapsed);
    }
}
