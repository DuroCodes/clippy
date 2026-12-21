use crate::media;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

const MAX_LAG_SECS: f64 = 0.04;

pub struct AudioPlayback {
    // Dropping the stream closes the channel, which ends the reader thread.
    _stream: cpal::Stream,
    child: Child,
}

impl AudioPlayback {
    /// Plays the sound of `path` in step with `started`, or returns `None` if it can't.
    pub fn start(
        mut ffmpeg: Command,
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

        let mut child = ffmpeg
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
            loop {
                let mut bytes = Vec::new();
                let mut chunk = stdout.by_ref().take(channels as u64 * 4096);
                if chunk.read_to_end(&mut bytes).is_err() || bytes.is_empty() {
                    return;
                }

                let samples = bytes.as_chunks().0.iter().map(|&b| f32::from_le_bytes(b));
                if tx.send(samples.collect()).is_err() {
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

/// Fills output buffers from `chunks`, skipping samples if sound falls behind the clock.
fn synced_output(
    chunks: Receiver<Vec<f32>>,
    channels: usize,
    rate: u32,
) -> impl FnMut(&mut [f32], Duration) {
    let samples_in = move |secs: f64| (secs * f64::from(rate)) as usize * channels;
    let mut current = Vec::new().into_iter();
    let mut consumed = 0;

    move |out, elapsed| {
        let due = samples_in(elapsed.as_secs_f64());
        let late = due > consumed + samples_in(MAX_LAG_SECS);
        let mut next = || {
            while current.len() == 0 {
                current = chunks.try_recv().ok()?.into_iter();
            }
            consumed += 1;
            current.next().map(|sample| (sample, consumed))
        };

        if late {
            while next().is_some_and(|(_, consumed)| consumed < due) {}
        }
        for sample in out {
            *sample = next().map_or(0.0, |(sample, _)| sample);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_ahead_only_when_late() {
        // Two channels at 1000 Hz, each sample holding its time in milliseconds.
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
