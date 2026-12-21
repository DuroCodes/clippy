use crate::media;
use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

const SAMPLE_RATE: f64 = 8000.0;
const LEVELS: f64 = 4096.0;
// Quieter than this is treated as silence instead of being scaled up.
const MIN_LOUDEST: f32 = 0.01;

/// Loudness over time, filled in while ffmpeg reads the file in the background.
pub struct Waveform {
    levels: Vec<f32>,
    incoming: Receiver<f32>,
    secs_per_level: f64,
}

impl Waveform {
    pub fn load(path: &Path, duration: f64) -> Option<Self> {
        let mut child = media::hidden_command(&media::find_bin("ffmpeg")?)
            .args(["-v", "error", "-i"])
            .arg(path)
            .args(["-map", "0:a:0", "-af", media::AUDIO_ALIGN_FILTER])
            .args(["-f", "s16le", "-ac", "1", "-ar", "8000", "-"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut stdout = child.stdout.take()?;
        let samples_per_level = (duration * SAMPLE_RATE / LEVELS).ceil().max(1.0);
        let (tx, incoming) = mpsc::channel();

        thread::spawn(move || {
            let mut bytes = vec![0; samples_per_level as usize * 2];
            while stdout.read_exact(&mut bytes).is_ok() {
                let samples = bytes.as_chunks().0.iter().map(|&b| i16::from_le_bytes(b));
                let power: f64 = samples.map(|s| (f64::from(s) / 32768.0).powi(2)).sum();
                // Fails once another video is opened, which also ends ffmpeg.
                if tx.send((power / samples_per_level).sqrt() as f32).is_err() {
                    break;
                }
            }
            drop(stdout);
            let _ = child.wait();
        });

        Some(Self {
            levels: Vec::new(),
            incoming,
            secs_per_level: samples_per_level / SAMPLE_RATE,
        })
    }

    /// Collects finished levels. Returns whether more are on the way.
    pub fn poll(&mut self) -> bool {
        loop {
            match self.incoming.try_recv() {
                Ok(level) => self.levels.push(level),
                Err(err) => return err == TryRecvError::Empty,
            }
        }
    }

    /// Bar heights from 0 to 1 for `count` bars that are `secs` long each.
    pub fn bars(&self, count: usize, secs: f64) -> impl Iterator<Item = f32> {
        let peak = |levels: &[f32]| levels.iter().copied().fold(0.0, f32::max);
        let loudest = peak(&self.levels).max(MIN_LOUDEST);
        let index = move |bar: usize| (bar as f64 * secs / self.secs_per_level) as usize;

        (0..count).map(move |bar| {
            let end = index(bar + 1).max(index(bar) + 1).min(self.levels.len());
            let level = peak(self.levels.get(index(bar)..end).unwrap_or_default());
            // The curve keeps speech visible next to much louder moments.
            (level / loudest).powf(0.7)
        })
    }
}
