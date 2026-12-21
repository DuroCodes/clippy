use crate::media;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::io::Read;
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

const MAX_LAG_SECS: f64 = 0.04;

pub struct AudioPlayback {
    // dropping the stream closes the channel, ending the reader thread
    _stream: cpal::Stream,
    child: Child,
}

impl AudioPlayback {
    pub fn start(
        ffmpeg: &Path,
        path: &Path,
        start: f64,
        duration: f64,
        started: Instant,
    ) -> Option<Self> {
        let device = cpal::default_host().default_output_device()?;
        let config = device.default_output_config().ok()?.config();
        let (channels, rate) = (usize::from(config.channels), config.sample_rate);

        let (tx, rx) = mpsc::sync_channel::<Vec<f32>>(16);
        let mut fill = synced_output(rx, channels, rate);
        let stream = device
            .build_output_stream(
                config,
                move |out: &mut [f32], info: &cpal::OutputCallbackInfo| {
                    let timing = info.timestamp();
                    let delay = timing.playback.duration_since(timing.callback);
                    fill(
                        out,
                        started.elapsed() + delay.min(Duration::from_millis(500)),
                    );
                },
                |_| {},
                None,
            )
            .ok()?;
        stream.play().ok()?;

        let mut child = media::hidden_command(ffmpeg)
            .args(["-v", "error", "-ss", &format!("{start:.3}"), "-i"])
            .arg(path)
            .args(["-t", &format!("{duration:.3}"), "-map", "0:a:0"])
            .args(["-af", media::AUDIO_ALIGN_FILTER, "-f", "f32le"])
            .args(["-ac", &channels.to_string(), "-ar", &rate.to_string(), "-"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut stdout = child.stdout.take()?;

        thread::spawn(move || {
            let chunk_bytes = channels as u64 * 4096;

            loop {
                let mut bytes = Vec::new();
                if stdout
                    .by_ref()
                    .take(chunk_bytes)
                    .read_to_end(&mut bytes)
                    .is_err()
                    || bytes.is_empty()
                {
                    return;
                }

                let samples: Vec<f32> = bytes
                    .as_chunks()
                    .0
                    .iter()
                    .map(|&b| f32::from_le_bytes(b))
                    .collect();

                if tx.send(samples).is_err() {
                    return;
                }
            }
        });

        Some(Self {
            _stream: stream,
            child,
        })
    }
}

impl Drop for AudioPlayback {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct SampleQueue {
    chunks: Receiver<Vec<f32>>,
    current: std::vec::IntoIter<f32>,
    consumed: usize,
}

impl Iterator for SampleQueue {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        let sample = self.current.next().or_else(|| {
            self.current = self
                .chunks
                .try_iter()
                .find(|chunk| !chunk.is_empty())?
                .into_iter();
            self.current.next()
        })?;

        self.consumed += 1;
        Some(sample)
    }
}

fn synced_output(
    chunks: Receiver<Vec<f32>>,
    channels: usize,
    rate: u32,
) -> impl FnMut(&mut [f32], Duration) {
    let samples_in = move |secs: f64| (secs * f64::from(rate)) as usize * channels;
    let mut queue = SampleQueue {
        chunks,
        current: Vec::new().into_iter(),
        consumed: 0,
    };

    move |out, elapsed| {
        let due = samples_in(elapsed.as_secs_f64());

        if due > queue.consumed + samples_in(MAX_LAG_SECS) {
            let skip = due - queue.consumed;
            let _ = queue.by_ref().take(skip).count();
        }

        out.fill_with(|| queue.next().unwrap_or(0.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_ahead_only_when_late() {
        let play = |millis| {
            let (tx, rx) = mpsc::channel();
            tx.send((0..600).flat_map(|n| [n as f32; 2]).collect())
                .unwrap();

            let mut out = [9.0; 4];
            synced_output(rx, 2, 1000)(&mut out, Duration::from_millis(millis));

            out
        };

        assert_eq!(play(20), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(play(500), [500.0, 500.0, 501.0, 501.0]);
        assert_eq!(play(599), [599.0, 599.0, 0.0, 0.0]);
        assert_eq!(play(900), [0.0; 4]);
    }
}
