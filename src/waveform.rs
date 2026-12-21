use crate::media;
use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

const SAMPLE_RATE: f64 = 8000.0;
const LEVELS: f64 = 4096.0;
const MIN_LOUDEST: f32 = 0.01;

pub struct Waveform {
    levels: Vec<f32>,
    incoming: Option<Receiver<f32>>,
    secs_per_level: f64,
}

impl Waveform {
    pub fn load(path: &Path, duration: f64) -> Option<Self> {
        let ffmpeg = media::find_bin("ffmpeg")?;
        let mut child = media::hidden_command(&ffmpeg)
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
                let rms = (power / samples_per_level).sqrt() as f32;

                if tx.send(rms).is_err() {
                    let _ = child.kill();
                    break;
                }
            }

            drop(stdout);
            let _ = child.wait();
        });

        Some(Self {
            levels: Vec::new(),
            incoming: Some(incoming),
            secs_per_level: samples_per_level / SAMPLE_RATE,
        })
    }

    pub fn polled(self) -> Self {
        let Some(rx) = self.incoming else {
            return self;
        };

        let received: Vec<f32> = rx.try_iter().collect();
        let (extra, incoming) = match rx.try_recv() {
            Ok(level) => (Some(level), Some(rx)),
            Err(TryRecvError::Empty) => (None, Some(rx)),
            Err(TryRecvError::Disconnected) => (None, None),
        };
        let levels = if received.is_empty() && extra.is_none() {
            self.levels
        } else {
            self.levels
                .into_iter()
                .chain(received)
                .chain(extra)
                .collect()
        };

        Self {
            levels,
            incoming,
            ..self
        }
    }

    pub fn is_loading(&self) -> bool {
        self.incoming.is_some()
    }

    pub fn bars(&self, count: usize, secs: f64) -> impl Iterator<Item = f32> {
        let peak = |levels: &[f32]| levels.iter().copied().fold(0.0, f32::max);
        let loudest = peak(&self.levels).max(MIN_LOUDEST);
        let index = move |bar: usize| (bar as f64 * secs / self.secs_per_level) as usize;

        (0..count).map(move |bar| {
            let end = index(bar + 1).max(index(bar) + 1).min(self.levels.len());
            let level = peak(self.levels.get(index(bar)..end).unwrap_or_default());

            (level / loudest).powf(0.7)
        })
    }
}
