use super::*;

// ---------------------------------------------------------------------------
// Bounded pass storage (<= 60 s RAM i16 stereo; > 60 s RAII temp PCM file)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassStorageKind {
    Ram,
    TempFile,
}

pub fn practice_temp_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

/// Remove stale practice pass temp files left behind by crashed sessions.
pub fn sweep_stale_temp_files(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with(TEMP_FILE_PREFIX)
            && (name_str.ends_with(".pcm") || name_str.ends_with(".wav"))
            && fs::remove_file(entry.path()).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

pub struct TempPassFile {
    path: PathBuf,
}

impl TempPassFile {
    fn create_in_dir(dir: &Path) -> Result<(Self, File), String> {
        fs::create_dir_all(dir)
            .map_err(|e| format!("create practice temp dir {}: {e}", dir.display()))?;
        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(
            "{}{}-{}.pcm",
            TEMP_FILE_PREFIX,
            std::process::id(),
            seq
        ));
        let file = File::create(&path)
            .map_err(|e| format!("create practice temp file {}: {e}", path.display()))?;
        Ok((Self { path }, file))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempPassFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub enum PassAudio {
    Ram(Vec<i16>),
    TempFile { file: TempPassFile, frames: usize },
}

impl PassAudio {
    #[allow(dead_code)]
    pub fn from_stereo_f32(samples: &[f32]) -> Result<Self, String> {
        Self::from_stereo_f32_in_dir(samples, &practice_temp_dir())
    }

    pub fn from_stereo_f32_in_dir(samples: &[f32], dir: &Path) -> Result<Self, String> {
        let frames = samples.len() / CHANNELS;
        let usable = frames * CHANNELS;
        if frames <= RAM_STORAGE_MAX_FRAMES {
            let mut pcm = Vec::with_capacity(usable);
            for &s in &samples[..usable] {
                pcm.push(f32_to_i16(s));
            }
            Ok(PassAudio::Ram(pcm))
        } else {
            let (temp, mut file) = TempPassFile::create_in_dir(dir)?;
            let mut bytes = Vec::with_capacity(16384);
            for chunk in samples[..usable].chunks(4096) {
                bytes.clear();
                for &s in chunk {
                    bytes.extend_from_slice(&f32_to_i16(s).to_le_bytes());
                }
                file.write_all(&bytes)
                    .map_err(|e| format!("write practice temp file: {e}"))?;
            }
            file.flush()
                .map_err(|e| format!("flush practice temp file: {e}"))?;
            Ok(PassAudio::TempFile { file: temp, frames })
        }
    }

    pub fn frames(&self) -> usize {
        match self {
            PassAudio::Ram(v) => v.len() / CHANNELS,
            PassAudio::TempFile { frames, .. } => *frames,
        }
    }

    pub fn duration_s(&self) -> f64 {
        self.frames() as f64 / SAMPLE_RATE as f64
    }

    pub fn storage_kind(&self) -> PassStorageKind {
        match self {
            PassAudio::Ram(_) => PassStorageKind::Ram,
            PassAudio::TempFile { .. } => PassStorageKind::TempFile,
        }
    }

    #[allow(dead_code)]
    pub fn temp_path(&self) -> Option<&Path> {
        match self {
            PassAudio::Ram(_) => None,
            PassAudio::TempFile { file, .. } => Some(file.path()),
        }
    }

    /// Reads up to `max_frames` interleaved stereo frames starting at `start_frame`.
    pub fn read_frames_f32(
        &self,
        start_frame: usize,
        max_frames: usize,
        out: &mut Vec<f32>,
    ) -> Result<usize, String> {
        out.clear();
        let total = self.frames();
        if start_frame >= total || max_frames == 0 {
            return Ok(0);
        }
        let count = (total - start_frame).min(max_frames);
        match self {
            PassAudio::Ram(pcm) => {
                let s0 = start_frame * CHANNELS;
                let s1 = s0 + count * CHANNELS;
                out.reserve(count * CHANNELS);
                for &s in &pcm[s0..s1] {
                    out.push(i16_to_f32(s));
                }
                Ok(count)
            }
            PassAudio::TempFile { file, .. } => {
                let mut f =
                    File::open(file.path()).map_err(|e| format!("open practice temp file: {e}"))?;
                let byte_offset = (start_frame * CHANNELS * 2) as u64;
                f.seek(SeekFrom::Start(byte_offset))
                    .map_err(|e| format!("seek practice temp file: {e}"))?;
                let byte_len = count * CHANNELS * 2;
                let mut buf = vec![0u8; byte_len];
                f.read_exact(&mut buf)
                    .map_err(|e| format!("read practice temp file: {e}"))?;
                out.reserve(count * CHANNELS);
                for pair in buf.as_chunks::<2>().0 {
                    let sample = i16::from_le_bytes([pair[0], pair[1]]);
                    out.push(i16_to_f32(sample));
                }
                Ok(count)
            }
        }
    }

    pub fn to_stereo_f32(&self) -> Result<Vec<f32>, String> {
        let mut out = Vec::new();
        self.read_frames_f32(0, self.frames(), &mut out)?;
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// Rolling 3-pass store (ephemeral per active Song)
// ---------------------------------------------------------------------------

pub struct PracticePass {
    pub id: u64,
    pub label: String,
    pub scope: PracticeScope,
    #[allow(dead_code)]
    pub locked: LockedPlaybackSettings,
    pub latency_offset_ms: i32,
    #[allow(dead_code)]
    pub duration_s: f64,
    pub frames: usize,
    pub peaks: WaveformPeaks,
    pub groove: GrooveAnalysis,
    pub audio: PassAudio,
}

impl PracticePass {
    #[allow(clippy::too_many_arguments)] // single pass-builder constructor with explicit inputs
    pub fn build(
        id: u64,
        label: String,
        scope: PracticeScope,
        locked: LockedPlaybackSettings,
        latency_offset_ms: i32,
        stereo_f32: &[f32],
        beat_times_song_s: &[f64],
        temp_dir: &Path,
    ) -> Result<Self, String> {
        let clamped_lat = clamp_practice_latency_ms(latency_offset_ms);
        let audio = PassAudio::from_stereo_f32_in_dir(stereo_f32, temp_dir)?;
        let frames = audio.frames();
        let duration_s = audio.duration_s();
        let peaks = compute_waveform_peaks(stereo_f32, DEFAULT_WAVEFORM_BINS);
        let groove = analyze_groove_stereo(
            stereo_f32,
            beat_times_song_s,
            scope.start_s(),
            scope.end_s(),
            locked.speed,
            clamped_lat,
        );
        Ok(Self {
            id,
            label,
            scope,
            locked,
            latency_offset_ms: clamped_lat,
            duration_s,
            frames,
            peaks,
            groove,
            audio,
        })
    }

    pub fn set_latency_offset_ms(
        &mut self,
        offset_ms: i32,
        beat_times_song_s: &[f64],
    ) -> Result<(), String> {
        let clamped = clamp_practice_latency_ms(offset_ms);
        let pcm = self.audio.to_stereo_f32()?;
        self.latency_offset_ms = clamped;
        self.groove = analyze_groove_stereo(
            &pcm,
            beat_times_song_s,
            self.scope.start_s(),
            self.scope.end_s(),
            self.locked.speed,
            clamped,
        );
        Ok(())
    }

    pub fn auto_align_latency(&mut self, beat_times_song_s: &[f64]) -> Result<Option<i32>, String> {
        let Some(auto_ms) = self.groove.auto_latency_ms else {
            return Ok(None);
        };
        self.set_latency_offset_ms(auto_ms, beat_times_song_s)?;
        Ok(Some(auto_ms))
    }
}

pub struct PracticePassStore {
    passes: Vec<PracticePass>,
    next_id: u64,
    active_song: Option<String>,
    selected_id: Option<u64>,
}

impl Default for PracticePassStore {
    fn default() -> Self {
        Self::new()
    }
}

impl PracticePassStore {
    pub fn new() -> Self {
        Self {
            passes: Vec::new(),
            next_id: 1,
            active_song: None,
            selected_id: None,
        }
    }

    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    fn relabel(&mut self) {
        for (i, pass) in self.passes.iter_mut().enumerate() {
            pass.label = format!("Pass {}", i + 1);
        }
    }

    pub fn push(&mut self, pass: PracticePass) -> u64 {
        let id = pass.id;
        self.passes.push(pass);
        while self.passes.len() > MAX_PASSES {
            // Drops oldest pass immediately, cleaning up any temp PCM file.
            self.passes.remove(0);
        }
        self.relabel();
        self.selected_id = Some(id);
        id
    }

    pub fn clear(&mut self) {
        self.passes.clear();
        self.selected_id = None;
    }

    pub fn on_song_switch(&mut self, slug: &str) {
        if self.active_song.as_deref() != Some(slug) {
            self.clear();
            self.active_song = Some(slug.to_string());
        }
    }

    pub fn passes(&self) -> &[PracticePass] {
        &self.passes
    }

    pub fn len(&self) -> usize {
        self.passes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.passes.is_empty()
    }

    pub fn selected_id(&self) -> Option<u64> {
        self.selected_id
    }

    pub fn selected(&self) -> Option<&PracticePass> {
        let id = self.selected_id?;
        self.passes.iter().find(|p| p.id == id)
    }

    pub fn selected_mut(&mut self) -> Option<&mut PracticePass> {
        let id = self.selected_id?;
        self.passes.iter_mut().find(|p| p.id == id)
    }

    pub fn select_by_id(&mut self, id: u64) -> bool {
        if self.passes.iter().any(|p| p.id == id) {
            self.selected_id = Some(id);
            true
        } else {
            false
        }
    }
}
