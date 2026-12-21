use crate::audio::AudioPlayback;
use std::env;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

// pad or trim audio start so it lines up with video
pub const AUDIO_ALIGN_FILTER: &str = "aresample=async=1:first_pts=0";

#[derive(Clone, Debug)]
pub struct Info {
    pub width: i32,
    pub height: i32,
    pub duration: f64,
    pub fps: f64,
    pub has_audio: bool,
}

#[derive(Clone)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

struct GrabRequest {
    generation: u64,
    path: PathBuf,
    time: f64,
    width: usize,
    height: usize,
}

struct GrabResult {
    generation: u64,
    outcome: Result<Frame, String>,
}

struct GrabberState {
    pending: Option<GrabRequest>,
    stopped: bool,
}

impl GrabberState {
    fn take_pending(&mut self) -> Option<GrabRequest> {
        if self.stopped {
            return None;
        }

        self.pending.take()
    }
}

pub struct FrameGrabber {
    shared: Arc<(Mutex<GrabberState>, Condvar)>,
    results: Receiver<GrabResult>,
    generation: Arc<AtomicU64>,
    busy: Arc<AtomicBool>,
}

impl FrameGrabber {
    pub fn new() -> Self {
        let shared = Arc::new((
            Mutex::new(GrabberState {
                pending: None,
                stopped: false,
            }),
            Condvar::new(),
        ));
        let generation = Arc::new(AtomicU64::new(0));
        let busy = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();

        let worker_shared = shared.clone();
        let worker_gen = generation.clone();
        let worker_busy = busy.clone();

        thread::spawn(move || {
            let (lock, cvar) = &*worker_shared;

            loop {
                let req = cvar
                    .wait_while(lock.lock().unwrap_or_else(|e| e.into_inner()), |s| {
                        s.pending.is_none() && !s.stopped
                    })
                    .unwrap_or_else(|e| e.into_inner())
                    .take_pending();

                let Some(req) = req else {
                    return;
                };

                if req.generation != worker_gen.load(Ordering::Relaxed) {
                    continue;
                }

                worker_busy.store(true, Ordering::Relaxed);
                let outcome = grab(&req.path, req.time, req.width, req.height);
                worker_busy.store(false, Ordering::Relaxed);

                if req.generation != worker_gen.load(Ordering::Relaxed) {
                    continue;
                }

                if tx
                    .send(GrabResult {
                        generation: req.generation,
                        outcome,
                    })
                    .is_err()
                {
                    return;
                }
            }
        });

        Self {
            shared,
            results: rx,
            generation,
            busy,
        }
    }

    pub fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        let (lock, _) = &*self.shared;
        lock.lock().unwrap_or_else(|e| e.into_inner()).pending = None;
    }

    pub fn request(&self, path: PathBuf, time: f64, width: usize, height: usize) {
        let generation = self.generation.load(Ordering::Relaxed);
        let (lock, cvar) = &*self.shared;
        lock.lock().unwrap_or_else(|e| e.into_inner()).pending = Some(GrabRequest {
            generation,
            path,
            time,
            width,
            height,
        });
        cvar.notify_one();
    }

    pub fn poll(&self) -> Option<Result<Frame, String>> {
        let current_gen = self.generation.load(Ordering::Relaxed);

        std::iter::from_fn(|| self.results.try_recv().ok())
            .filter(|res| res.generation == current_gen)
            .last()
            .map(|res| res.outcome)
    }

    pub fn is_active(&self) -> bool {
        if self.busy.load(Ordering::Relaxed) {
            return true;
        }

        let (lock, _) = &*self.shared;
        lock.lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending
            .is_some()
    }
}

impl Drop for FrameGrabber {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.shared;
        lock.lock().unwrap_or_else(|e| e.into_inner()).stopped = true;
        cvar.notify_one();
    }
}

pub fn find_bin(name: &str) -> Option<PathBuf> {
    let file = format!("{name}{}", env::consts::EXE_SUFFIX);

    let from_path = env::var_os("PATH").and_then(|path| {
        env::split_paths(&path)
            .map(|dir| dir.join(&file))
            .find(|candidate| candidate.is_file())
    });

    #[cfg(unix)]
    let fallback = || {
        ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"]
            .into_iter()
            .map(|dir| Path::new(dir).join(&file))
            .find(|candidate| candidate.is_file())
    };

    #[cfg(not(unix))]
    let fallback = || None;

    from_path.or_else(fallback)
}

pub fn hidden_command(program: &Path) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let mut cmd = Command::new(program);
        cmd.creation_flags(CREATE_NO_WINDOW);

        cmd
    }

    #[cfg(not(windows))]
    Command::new(program)
}

pub fn probe(path: &Path) -> Result<Info, String> {
    let ffprobe =
        find_bin("ffprobe").ok_or("ffprobe was not found. Install FFmpeg and try again.")?;

    let output = hidden_command(&ffprobe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height,r_frame_rate",
            "-show_entries",
            "stream_side_data=rotation",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1",
        ])
        .arg(path)
        .output()
        .map_err(|e| format!("Could not run ffprobe: {e}"))?;

    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let (raw_w, raw_h, rotation, duration, fps) =
        text.lines().filter_map(|line| line.split_once('=')).fold(
            (0i32, 0i32, 0.0f64, 0.0f64, 30.0f64),
            |(w, h, rot, dur, fps), (key, value)| match key {
                "width" => (value.parse().unwrap_or(0), h, rot, dur, fps),
                "height" => (w, value.parse().unwrap_or(0), rot, dur, fps),
                "rotation" => (w, h, value.parse().unwrap_or(0.0), dur, fps),
                "duration" => (w, h, rot, value.parse().unwrap_or(0.0), fps),
                "r_frame_rate" => (w, h, rot, dur, parse_fps(value).unwrap_or(30.0)),
                _ => (w, h, rot, dur, fps),
            },
        );

    if raw_w < 2 || raw_h < 2 {
        return Err("Could not read the video size.".into());
    }

    let (width, height) = if rotation.abs() % 180.0 == 90.0 {
        (raw_h, raw_w)
    } else {
        (raw_w, raw_h)
    };

    Ok(Info {
        width,
        height,
        duration: duration.max(0.0),
        fps: fps.clamp(1.0, 60.0),
        has_audio: has_audio(path),
    })
}

fn parse_fps(value: &str) -> Option<f64> {
    if let Some((n, d)) = value.split_once('/') {
        let n: f64 = n.parse().ok()?;
        let d: f64 = d.parse().ok()?;
        if d == 0.0 {
            return None;
        }

        return Some(n / d);
    }

    value.parse().ok()
}

fn has_audio(path: &Path) -> bool {
    let Some(ffprobe) = find_bin("ffprobe") else {
        return false;
    };

    let output = hidden_command(&ffprobe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=index",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output();

    matches!(output, Ok(out) if !out.stdout.is_empty())
}

pub fn preview_size(src_w: i32, src_h: i32) -> (usize, usize) {
    scaled_size(src_w, src_h, 1280.0)
}

pub fn still_size(src_w: i32, src_h: i32) -> (usize, usize) {
    scaled_size(src_w, src_h, 4096.0)
}

fn scaled_size(src_w: i32, src_h: i32, max_dim: f32) -> (usize, usize) {
    let longest = src_w.max(src_h).max(2) as f32;
    let scale = (max_dim / longest).min(1.0);
    let w = even_usize((src_w as f32 * scale).round() as i32);
    let h = even_usize((src_h as f32 * scale).round() as i32);

    (w.max(2), h.max(2))
}

fn even_usize(n: i32) -> usize {
    (n.max(2) & !1) as usize
}

pub fn grab(path: &Path, time: f64, width: usize, height: usize) -> Result<Frame, String> {
    let ffmpeg = find_bin("ffmpeg").ok_or("ffmpeg was not found. Install FFmpeg and try again.")?;

    let output = hidden_command(&ffmpeg)
        .args(["-v", "error", "-ss", &format!("{time:.3}"), "-i"])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            &format!("scale={width}:{height}"),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-",
        ])
        .output()
        .map_err(|e| format!("Could not run ffmpeg: {e}"))?;

    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }

    let expected = width * height * 4;
    if output.stdout.len() < expected {
        return Err("ffmpeg returned an incomplete frame.".into());
    }

    let rgba = if output.stdout.len() == expected {
        output.stdout
    } else {
        output.stdout[..expected].to_vec()
    };

    Ok(Frame {
        width,
        height,
        rgba,
    })
}

pub struct Playback {
    pub frames: Receiver<Frame>,
    pub started: Instant,
    stop: Arc<AtomicBool>,
    child: Child,
    _audio: Option<AudioPlayback>,
}

impl Playback {
    pub fn latest_frame(&self) -> Option<Frame> {
        std::iter::from_fn(|| self.frames.try_recv().ok()).last()
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn play(
    path: &Path,
    start: f64,
    end: f64,
    width: usize,
    height: usize,
    fps: f64,
    has_audio: bool,
) -> Result<Playback, String> {
    let ffmpeg = find_bin("ffmpeg").ok_or("ffmpeg was not found. Install FFmpeg and try again.")?;
    let duration = (end - start).max(0.04);

    let mut child = hidden_command(&ffmpeg)
        .args(["-v", "error", "-ss", &format!("{start:.3}"), "-i"])
        .arg(path)
        .args([
            "-t",
            &format!("{duration:.3}"),
            "-vf",
            &format!("scale={width}:{height},fps={fps:.3}"),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not start playback: {e}"))?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or("ffmpeg playback had no output.")?;
    let (tx, rx) = mpsc::sync_channel(2);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    let frame_len = width * height * 4;
    let started = Instant::now();
    let audio = has_audio
        .then(|| AudioPlayback::start(&ffmpeg, path, start, duration, started))
        .flatten();

    thread::spawn(move || {
        let mut buf = vec![0u8; frame_len];

        for index in 0u32.. {
            if stop_thread.load(Ordering::Relaxed) || stdout.read_exact(&mut buf).is_err() {
                break;
            }

            let due = Duration::from_secs_f64(f64::from(index) / fps);
            thread::sleep(due.saturating_sub(started.elapsed()));

            let frame = Frame {
                width,
                height,
                rgba: buf.clone(),
            };
            if tx.send(frame).is_err() {
                break;
            }
        }
    });

    Ok(Playback {
        frames: rx,
        started,
        stop,
        child,
        _audio: audio,
    })
}

pub fn export(
    path: &Path,
    out: &Path,
    start: f64,
    end: f64,
    crop: (i32, i32, i32, i32),
    has_audio: bool,
) -> Result<(), String> {
    let ffmpeg = find_bin("ffmpeg").ok_or("ffmpeg was not found. Install FFmpeg and try again.")?;
    let duration = (end - start).max(0.04);
    let (x, y, w, h) = crop;
    let audio_args: &[&str] = if has_audio {
        &["-c:a", "aac", "-b:a", "192k"]
    } else {
        &["-an"]
    };

    let output = hidden_command(&ffmpeg)
        .args(["-y", "-v", "error", "-ss", &format!("{start:.3}"), "-i"])
        .arg(path)
        .args([
            "-t",
            &format!("{duration:.3}"),
            "-vf",
            &format!("crop={w}:{h}:{x}:{y}"),
            "-c:v",
            "libx264",
            "-crf",
            "18",
            "-preset",
            "medium",
            "-pix_fmt",
            "yuv420p",
        ])
        .args(audio_args)
        .args(["-movflags", "+faststart"])
        .arg(out)
        .output()
        .map_err(|e| format!("Could not run ffmpeg: {e}"))?;

    if output.status.success() {
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if stderr.is_empty() {
        return Err("ffmpeg failed while exporting.".into());
    }

    Err(stderr)
}

pub fn output_path(path: &Path) -> PathBuf {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("clip");
    let parent = path.parent().unwrap_or_else(|| Path::new("."));

    parent.join(format!("{stem}-clip.mp4"))
}

pub fn reveal_in_file_manager(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg("-R").arg(path).spawn();
    }

    #[cfg(target_os = "windows")]
    {
        let _ = Command::new("explorer").arg("/select,").arg(path).spawn();
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(parent) = path.parent() {
            let _ = Command::new("xdg-open").arg(parent).spawn();
        }
    }
}
