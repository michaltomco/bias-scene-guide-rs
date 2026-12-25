mod gp_parser;
mod hypr;
mod icons;
mod midi;
mod mpv;
mod song_store;
mod tab_store;
mod tab_view;
mod ui;
mod util;

use std::fs::OpenOptions;
use std::os::unix::io::AsRawFd;

fn main() {
    let lock_path = util::runtime_dir().join("bias-guide.lock");
    let lock_file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .expect("open lockfile");
    let rc = unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        eprintln!("bias-scene-guide is already running (lock held: {})", lock_path.display());
        return;
    }

    let player = mpv::MpvPlayer::new();
    let main_loop = ui::run(player.clone());
    main_loop.run();
    player.stop_and_close();
    drop(lock_file);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn test_real_pneuma_gp5_and_gp() {
        let gp5 = Path::new("/home/mito/Downloads/Tool - Pneuma.gp5");
        if gp5.is_file() {
            let sc = gp_parser::parse_tab_file(gp5).expect("parse Pneuma.gp5");
            assert_eq!(sc.bar_count, 298);
            assert_eq!(sc.parts.len(), 5);
            let bass = sc.parts.iter().find(|p| p.name.to_ascii_lowercase().contains("bass")).unwrap();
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
    }

    #[test]
    fn test_util_time_and_offset() {
        assert_eq!(util::fmt_time(198.0), "3:18");
        assert_eq!(util::fmt_time_cs(198.25), "3:18.25");
        assert_eq!(util::parse_time("3:18.25", 500.0), Some(198.25));
        assert_eq!(util::fmt_offset(0.78), "+0.78s");
        assert_eq!(util::parse_offset("-1.25s"), Some(-1.25));
    }
}
