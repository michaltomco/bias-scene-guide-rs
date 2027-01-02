use super::*;

// ---------------------------------------------------------------------------
// Single-clock 48 kHz stereo backing stream backed by AudioCodec
// ---------------------------------------------------------------------------

/// Song Audio Mix paths paired with the unified [`AudioCodec`] seam.
#[derive(Clone)]
pub struct BackingTracks {
    tracks: BTreeMap<String, PathBuf>,
    codec: Arc<dyn AudioCodec>,
}

impl BackingTracks {
    pub fn new(tracks: BTreeMap<String, PathBuf>, codec: Arc<dyn AudioCodec>) -> Self {
        Self { tracks, codec }
    }

    pub fn has_track(&self, mix_mode: &str) -> bool {
        self.tracks.contains_key(mix_mode)
    }

    pub fn open(
        &self,
        mix_mode: &str,
        start_s: f64,
        duration_s: f64,
        locked: LockedPlaybackSettings,
    ) -> Result<CodecBackingStream, String> {
        self.open_at_frame(mix_mode, start_s, duration_s, locked, 0)
    }

    pub fn open_at_frame(
        &self,
        mix_mode: &str,
        start_s: f64,
        duration_s: f64,
        locked: LockedPlaybackSettings,
        start_frame: usize,
    ) -> Result<CodecBackingStream, String> {
        let path = self
            .tracks
            .get(mix_mode)
            .or_else(|| self.tracks.get("full"))
            .ok_or_else(|| format!("audio mix '{mix_mode}' not available"))?;
        CodecBackingStream::open_at_frame(
            self.codec.clone(),
            path,
            start_s,
            duration_s,
            locked,
            start_frame,
        )
    }
}

/// Seekable 48 kHz stereo backing stream backed by [`AudioCodec`].
pub struct CodecBackingStream {
    codec: Arc<dyn AudioCodec>,
    path: PathBuf,
    start_s: f64,
    duration_s: f64,
    locked: LockedPlaybackSettings,
    stream: Box<dyn PcmStream>,
    current_frame: usize,
}

impl CodecBackingStream {
    pub fn open_at_frame(
        codec: Arc<dyn AudioCodec>,
        path: &Path,
        start_s: f64,
        duration_s: f64,
        locked: LockedPlaybackSettings,
        start_frame: usize,
    ) -> Result<Self, String> {
        let offset_s = start_frame as f64 / SAMPLE_RATE as f64;
        let stream =
            Self::spawn_from_offset(codec.as_ref(), path, start_s, duration_s, locked, offset_s)?;
        Ok(Self {
            codec,
            path: path.to_path_buf(),
            start_s: start_s.max(0.0),
            duration_s: duration_s.max(0.0),
            locked,
            stream,
            current_frame: start_frame,
        })
    }

    fn spawn_from_offset(
        codec: &dyn AudioCodec,
        path: &Path,
        start_s: f64,
        duration_s: f64,
        locked: LockedPlaybackSettings,
        stream_offset_s: f64,
    ) -> Result<Box<dyn PcmStream>, String> {
        let speed = locked.speed.clamp(0.5, 1.5);
        let song_offset_s = (start_s + stream_offset_s * speed).max(0.0);
        let rem_song_s = if duration_s > 0.0 {
            let r = duration_s - stream_offset_s * speed;
            Some(if r <= 0.0 { 0.001 } else { r })
        } else {
            None
        };
        let spec = AudioDecodeSpec::new(path)
            .with_range(Some(song_offset_s), rem_song_s)
            .with_speed_and_transpose(locked.speed, locked.transpose);
        codec.open_stream(&spec)
    }

    pub fn read_frames(&mut self, out: &mut [f32]) -> Result<usize, String> {
        let got = self.stream.read_frames(out)?;
        self.current_frame += got;
        Ok(got)
    }

    pub fn seek_frame(&mut self, frame: usize) -> Result<(), String> {
        let offset_s = frame as f64 / SAMPLE_RATE as f64;
        let next = Self::spawn_from_offset(
            self.codec.as_ref(),
            &self.path,
            self.start_s,
            self.duration_s,
            self.locked,
            offset_s,
        )?;
        self.stream = next;
        self.current_frame = frame;
        Ok(())
    }

    #[allow(dead_code)] // Exposed for callers/tests inspecting playhead frame position.
    pub fn current_frame(&self) -> usize {
        self.current_frame
    }
}

#[cfg(test)]
#[derive(Clone)]
pub(super) struct FakeBackingTracks {
    codec: Arc<crate::audio_codec::FakeAudioCodec>,
    tracks: Arc<Mutex<BTreeMap<String, PathBuf>>>,
}

#[cfg(test)]
impl FakeBackingTracks {
    pub(super) fn new() -> Self {
        Self {
            codec: Arc::new(crate::audio_codec::FakeAudioCodec::new()),
            tracks: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    pub(super) fn insert_mix(&self, mode: &str, stereo_pcm: Vec<f32>) {
        let path = PathBuf::from(format!("fake-mix/{mode}.flac"));
        self.codec
            .insert_stereo_track(&path, stereo_pcm, SAMPLE_RATE);
        self.tracks.lock().unwrap().insert(mode.to_string(), path);
    }

    pub(super) fn backing_tracks(&self) -> BackingTracks {
        BackingTracks::new(self.tracks.lock().unwrap().clone(), self.codec.clone())
    }

    pub(super) fn open_history(&self) -> Vec<AudioDecodeSpec> {
        self.codec.opened_specs()
    }
}
