use crate::crop::{self, AspectPreset, Rect};
use crate::media::{self, Frame, FrameGrabber, Info, Playback};
use crate::stage::StageState;
use crate::timeline::{TimelineState, TimelineView};
use crate::waveform::Waveform;
use eframe::egui::{self, Color32, Key, Pos2, Stroke, StrokeKind};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

const MAX_UNDO: usize = 50;
const MIN_CLIP_SECS: f64 = 0.04;
const COMPACT_BAR_WIDTH: f32 = 1040.0;

const FRAME_TEXTURE: egui::TextureOptions = egui::TextureOptions {
    magnification: egui::TextureFilter::Nearest,
    minification: egui::TextureFilter::Linear,
    wrap_mode: egui::TextureWrapMode::ClampToEdge,
    mipmap_mode: None,
};

pub struct ClippyApp(Option<State>);

impl ClippyApp {
    pub fn new(open: Option<PathBuf>) -> Self {
        Self(Some(State::new(open)))
    }
}

impl eframe::App for ClippyApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if let Some(state) = self.0.take() {
            self.0 = Some(state.render(ui));
        }
    }
}

struct State {
    path: Option<PathBuf>,
    info: Option<Info>,
    texture: Option<egui::TextureHandle>,
    preview: (usize, usize),
    still: (usize, usize),
    frame_is_hi_res: bool,
    crop: Rect,
    preset: AspectPreset,
    undo: Vec<Rect>,
    redo: Vec<Rect>,
    stage: StageState,
    timeline: TimelineState,
    time: f64,
    trim_in: f64,
    trim_out: f64,
    playing: bool,
    play_started: Option<Instant>,
    play_origin: f64,
    playback: Option<Playback>,
    grabber: FrameGrabber,
    waveform: Option<Waveform>,
    export_rx: Option<Receiver<Result<PathBuf, String>>>,
    last_export: Option<PathBuf>,
    status: String,
    error: Option<String>,
}

enum TopAction {
    Open,
    Export,
    ResetCrop,
    Preset(AspectPreset),
    ZoomIn,
    ZoomOut,
    ZoomFit,
    Reveal(PathBuf),
}

impl State {
    fn new(open: Option<PathBuf>) -> Self {
        let base = Self {
            path: None,
            info: None,
            texture: None,
            preview: (2, 2),
            still: (2, 2),
            frame_is_hi_res: false,
            crop: Rect::UNIT,
            preset: AspectPreset::Free,
            undo: Vec::new(),
            redo: Vec::new(),
            stage: StageState::new(),
            timeline: TimelineState::new(),
            time: 0.0,
            trim_in: 0.0,
            trim_out: 0.0,
            playing: false,
            play_started: None,
            play_origin: 0.0,
            playback: None,
            grabber: FrameGrabber::new(),
            waveform: None,
            export_rx: None,
            last_export: None,
            status: "Open a video, or drop one here.".into(),
            error: None,
        };

        match open {
            Some(path) => base.loaded(path),
            None => base,
        }
    }

    fn loaded(self, path: PathBuf) -> Self {
        let stopped = self.stopped();
        stopped.grabber.invalidate();

        let info = match media::probe(&path) {
            Ok(info) => info,
            Err(err) => {
                return Self {
                    error: Some(err),
                    ..stopped
                };
            }
        };

        let preview = media::preview_size(info.width, info.height);
        let still = media::still_size(info.width, info.height);
        let status = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("video")
            .to_string();

        stopped
            .grabber
            .request(path.clone(), 0.0, preview.0, preview.1);

        let waveform = info
            .has_audio
            .then(|| Waveform::load(&path, info.duration))
            .flatten();

        Self {
            path: Some(path),
            info: Some(info.clone()),
            waveform,
            preview,
            still,
            frame_is_hi_res: false,
            crop: Rect::UNIT,
            preset: AspectPreset::Free,
            undo: Vec::new(),
            redo: Vec::new(),
            stage: StageState::new(),
            timeline: TimelineState::new(),
            time: 0.0,
            trim_in: 0.0,
            trim_out: info.duration,
            last_export: None,
            status,
            error: None,
            ..stopped
        }
    }

    fn stopped(self) -> Self {
        if let Some(playback) = self.playback {
            playback.stop();
        }

        Self {
            playing: false,
            play_started: None,
            playback: None,
            ..self
        }
    }

    fn desired_still_size(&self) -> (usize, usize) {
        if self.stage.zoom() > 1.5 {
            self.still
        } else {
            self.preview
        }
    }

    fn with_still(self, path: PathBuf, info: &Info, time: f64) -> Self {
        let max_grab = (info.duration - (1.0 / info.fps).max(0.05)).max(0.0);
        let grab_time = time.min(max_grab);
        let (w, h) = self.desired_still_size();
        self.grabber.request(path, grab_time, w, h);

        Self {
            frame_is_hi_res: (w, h) == self.still,
            ..self
        }
    }

    fn with_frame(self, ctx: &egui::Context, frame: Frame) -> Self {
        let image =
            egui::ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.rgba);

        Self {
            texture: Some(ctx.load_texture("frame", image, FRAME_TEXTURE)),
            ..self
        }
    }

    fn started_playback(self) -> Self {
        let (Some(path), Some(info)) = (self.path.clone(), self.info.clone()) else {
            return self;
        };

        let stopped = self.stopped();
        stopped.grabber.invalidate();

        let start = stopped.time.clamp(stopped.trim_in, stopped.trim_out);
        match media::play(
            &path,
            start,
            stopped.trim_out,
            stopped.preview.0,
            stopped.preview.1,
            info.fps.min(30.0),
            info.has_audio,
        ) {
            Ok(playback) => Self {
                play_started: Some(playback.started),
                playback: Some(playback),
                playing: true,
                play_origin: start,
                ..stopped
            },
            Err(err) => Self {
                error: Some(err),
                ..stopped
            },
        }
    }

    fn toggled_playback(self) -> Self {
        if self.playing {
            let t = self.time;
            return self.sought(t);
        }

        self.started_playback()
    }

    fn sought(self, time: f64) -> Self {
        let (Some(info), Some(path)) = (self.info.clone(), self.path.clone()) else {
            return self;
        };

        let next = time.clamp(0.0, info.duration);
        if !self.playing && (next - self.time).abs() <= 1e-4 {
            return self;
        }

        let stopped = self.stopped();
        Self {
            time: next,
            ..stopped
        }
        .with_still(path, &info, next)
    }

    fn with_undo(self, previous: Rect) -> Self {
        if self.undo.last().copied() == Some(previous) {
            return self;
        }

        let skip = usize::from(self.undo.len() >= MAX_UNDO);
        let undo = self
            .undo
            .iter()
            .copied()
            .skip(skip)
            .chain(std::iter::once(previous))
            .collect();

        Self {
            undo,
            redo: Vec::new(),
            ..self
        }
    }

    fn undone(self) -> Self {
        let Some((&previous, rest)) = self.undo.split_last() else {
            return self;
        };

        let redo = self
            .redo
            .iter()
            .copied()
            .chain(std::iter::once(self.crop))
            .collect();
        let preset = synced_preset(self.preset, previous, self.info.as_ref());

        Self {
            crop: previous,
            preset,
            undo: rest.to_vec(),
            redo,
            ..self
        }
    }

    fn redone(self) -> Self {
        let Some((&next, rest)) = self.redo.split_last() else {
            return self;
        };

        let undo = self
            .undo
            .iter()
            .copied()
            .chain(std::iter::once(self.crop))
            .collect();
        let preset = synced_preset(self.preset, next, self.info.as_ref());

        Self {
            crop: next,
            preset,
            undo,
            redo: rest.to_vec(),
            ..self
        }
    }

    fn with_preset(self, preset: AspectPreset) -> Self {
        let updated = Self { preset, ..self };
        let Some(info) = updated.info.clone() else {
            return updated;
        };
        let Some(ratio) = preset.ratio(info.width, info.height) else {
            return updated;
        };

        let bounds = Rect::full(info.width as f32, info.height as f32);
        let fitted = crop::fit_aspect_centered(updated.crop.to_screen(bounds), bounds, ratio)
            .to_unit(bounds);
        if fitted == updated.crop {
            return updated;
        }

        let previous = updated.crop;
        Self {
            crop: fitted,
            ..updated.with_undo(previous)
        }
    }

    fn reset_crop(self) -> Self {
        let base = Self {
            stage: self.stage.cancel_drag(),
            preset: AspectPreset::Free,
            ..self
        };

        if base.crop.is_full_unit() {
            return base;
        }

        let previous = base.crop;
        Self {
            crop: Rect::UNIT,
            ..base.with_undo(previous)
        }
    }

    fn exported(self) -> Self {
        if self.export_rx.is_some() {
            return self;
        }

        let (Some(path), Some(info)) = (self.path.clone(), self.info.clone()) else {
            return self;
        };

        let crop = crop::to_source(self.crop, info.width, info.height);
        let out = media::output_path(&path);
        if out == path {
            return Self {
                error: Some("Export would overwrite the original file.".into()),
                ..self
            };
        }

        let stopped = self.stopped();
        let start = stopped.trim_in;
        let end = stopped.trim_out.max(start + MIN_CLIP_SECS);
        let has_audio = info.has_audio;
        let (tx, rx) = mpsc::channel();

        thread::spawn(move || {
            let result = media::export(&path, &out, start, end, crop, has_audio).map(|_| out);
            let _ = tx.send(result);
        });

        Self {
            export_rx: Some(rx),
            last_export: None,
            error: None,
            status: "Exporting…".into(),
            ..stopped
        }
    }

    fn opened_dialog(self) -> Self {
        let picked = rfd::FileDialog::new()
            .add_filter("Video", &["mp4", "mov", "m4v", "mkv", "webm", "avi"])
            .pick_file();

        match picked {
            Some(path) => self.loaded(path),
            None => self,
        }
    }

    fn polled(self, ctx: &egui::Context) -> Self {
        let after_grab = match self.grabber.poll() {
            Some(Ok(frame)) => Self {
                error: None,
                ..self.with_frame(ctx, frame)
            },
            _ => self,
        };

        let (waveform, loading_waveform) = match after_grab.waveform {
            Some(waveform) => {
                let (next, loading) = waveform.polled();
                (Some(next), loading)
            }
            None => (None, false),
        };
        if loading_waveform {
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        let after_waveform = Self {
            waveform,
            ..after_grab
        };

        let after_play_frame = match after_waveform
            .playback
            .as_ref()
            .and_then(Playback::latest_frame)
        {
            Some(frame) => after_waveform.with_frame(ctx, frame),
            None => after_waveform,
        };

        let after_clock = if after_play_frame.playing {
            ctx.request_repaint();
            match after_play_frame.play_started {
                Some(started) => {
                    let next_time = (after_play_frame.play_origin
                        + started.elapsed().as_secs_f64())
                    .min(after_play_frame.trim_out);
                    if next_time >= after_play_frame.trim_out - 0.001 {
                        let start = after_play_frame.trim_in;
                        after_play_frame.sought(start)
                    } else {
                        Self {
                            time: next_time,
                            ..after_play_frame
                        }
                    }
                }
                None => after_play_frame,
            }
        } else {
            if after_play_frame.grabber.is_active() || after_play_frame.export_rx.is_some() {
                ctx.request_repaint();
            }
            after_play_frame
        };

        let export_done = after_clock
            .export_rx
            .as_ref()
            .and_then(|rx| rx.try_recv().ok());

        match export_done {
            Some(Ok(path)) => {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("clip.mp4");
                Self {
                    export_rx: None,
                    status: format!("Saved {name}"),
                    last_export: Some(path),
                    error: None,
                    ..after_clock
                }
            }
            Some(Err(err)) => {
                let status = after_clock
                    .path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .unwrap_or("Ready")
                    .to_string();
                Self {
                    export_rx: None,
                    status,
                    error: Some(err),
                    ..after_clock
                }
            }
            None => after_clock,
        }
    }

    fn handled_keys(self, ctx: &egui::Context) -> Self {
        let (open, export, play, reset, undo, redo, zoom_in, zoom_out, zoom_fit, step) =
            ctx.input(|i| {
                let cmd = i.modifiers.command;
                let shift = i.modifiers.shift;

                let step = if i.key_pressed(Key::ArrowRight) {
                    if shift { 10 } else { 1 }
                } else if i.key_pressed(Key::ArrowLeft) {
                    if shift { -10 } else { -1 }
                } else {
                    0
                };

                (
                    cmd && i.key_pressed(Key::O),
                    i.key_pressed(Key::Enter) || (cmd && i.key_pressed(Key::E)),
                    i.key_pressed(Key::Space),
                    i.key_pressed(Key::Escape),
                    cmd && !shift && i.key_pressed(Key::Z),
                    cmd && shift && i.key_pressed(Key::Z),
                    cmd && (i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals)),
                    cmd && i.key_pressed(Key::Minus),
                    cmd && i.key_pressed(Key::Num0),
                    step,
                )
            });

        let state = if open { self.opened_dialog() } else { self };
        let state = if export { state.exported() } else { state };
        let state = if play {
            state.toggled_playback()
        } else {
            state
        };
        let state = if reset { state.reset_crop() } else { state };
        let state = if undo { state.undone() } else { state };
        let state = if redo { state.redone() } else { state };

        let state = match state.info.clone() {
            Some(info) => {
                let stage = if zoom_in {
                    state.stage.zoom_by(1.5, &info)
                } else {
                    state.stage
                };
                let stage = if zoom_out {
                    stage.zoom_by(1.0 / 1.5, &info)
                } else {
                    stage
                };
                let stage = if zoom_fit { stage.reset_view() } else { stage };

                Self { stage, ..state }
            }
            None => state,
        };

        if step != 0
            && let Some(info) = state.info.clone()
        {
            let dt = step as f64 / info.fps;
            let next = (state.time + dt).clamp(state.trim_in, state.trim_out);
            return state.sought(next);
        }

        state
    }

    fn apply_top_action(self, action: TopAction) -> Self {
        match action {
            TopAction::Open => self.opened_dialog(),
            TopAction::Export => self.exported(),
            TopAction::ResetCrop => self.reset_crop(),
            TopAction::Preset(preset) => self.with_preset(preset),
            TopAction::ZoomIn => match self.info.clone() {
                Some(info) => Self {
                    stage: self.stage.zoom_by(1.5, &info),
                    ..self
                },
                None => self,
            },
            TopAction::ZoomOut => match self.info.clone() {
                Some(info) => Self {
                    stage: self.stage.zoom_by(1.0 / 1.5, &info),
                    ..self
                },
                None => self,
            },
            TopAction::ZoomFit => Self {
                stage: self.stage.reset_view(),
                ..self
            },
            TopAction::Reveal(path) => {
                media::reveal_in_file_manager(&path);
                self
            }
        }
    }

    fn export_button(&self, ui: &mut egui::Ui) -> Option<TopAction> {
        let exporting = self.export_rx.is_some();
        let can_export = self.path.is_some() && !exporting;
        let label = if exporting { "Exporting…" } else { "Export" };

        let clicked = ui
            .add_enabled(can_export, egui::Button::new(label))
            .clicked();

        if exporting {
            ui.spinner();
        }

        clicked.then_some(TopAction::Export)
    }

    fn zoom_buttons(&self, ui: &mut egui::Ui) -> Option<TopAction> {
        let zoom = self.stage.zoom();
        let zoomed = zoom > 1.001;

        let plus = ui.button("+").clicked().then_some(TopAction::ZoomIn);

        let label = if !zoomed {
            "Fit".to_string()
        } else if zoom >= 10.0 {
            format!("{zoom:.0}×")
        } else {
            format!("{zoom:.1}×")
        };
        let fit = ui
            .add_enabled(zoomed, egui::Button::new(label))
            .clicked()
            .then_some(TopAction::ZoomFit);

        let minus = ui
            .add_enabled(zoomed, egui::Button::new("−"))
            .clicked()
            .then_some(TopAction::ZoomOut);

        plus.or(fit).or(minus)
    }

    fn draw_top_bar(&self, ui: &mut egui::Ui) -> Option<TopAction> {
        let compact = ui.available_width() < COMPACT_BAR_WIDTH;

        ui.add_space(4.0);

        let row1 = ui
            .horizontal(|ui| {
                let open = ui.button("Open").clicked().then_some(TopAction::Open);

                let reveal = self.last_export.as_ref().and_then(|exported| {
                    ui.button("Reveal")
                        .clicked()
                        .then(|| TopAction::Reveal(exported.clone()))
                });

                if compact || self.info.is_none() {
                    let export = ui
                        .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let action = self.export_button(ui);
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.add(egui::Label::new(&self.status).truncate());
                                },
                            );
                            action
                        })
                        .inner;

                    return open.or(reveal).or(export);
                }

                let Some(info) = &self.info else {
                    return open.or(reveal);
                };

                let right = ui
                    .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let export = self.export_button(ui);

                        let reset = ui
                            .add_enabled(!self.crop.is_full_unit(), egui::Button::new("Reset"))
                            .clicked()
                            .then_some(TopAction::ResetCrop);

                        let (_, _, w, h) = crop::to_source(self.crop, info.width, info.height);
                        ui.label(format!("{w} × {h}"));
                        ui.separator();

                        let zoom = self.zoom_buttons(ui);
                        ui.separator();

                        let preset = AspectPreset::ALL.into_iter().rev().fold(None, |acc, p| {
                            let clicked = ui
                                .selectable_label(self.preset == p, p.label())
                                .clicked()
                                .then_some(TopAction::Preset(p));
                            acc.or(clicked)
                        });

                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(egui::Label::new(&self.status).truncate());
                        });

                        export.or(reset).or(zoom).or(preset)
                    })
                    .inner;

                open.or(reveal).or(right)
            })
            .inner;

        let row2 = if compact && let Some(info) = &self.info {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let preset = AspectPreset::ALL.into_iter().fold(None, |acc, p| {
                    let clicked = ui
                        .selectable_label(self.preset == p, p.label())
                        .clicked()
                        .then_some(TopAction::Preset(p));
                    acc.or(clicked)
                });

                let right = ui
                    .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let reset = ui
                            .add_enabled(!self.crop.is_full_unit(), egui::Button::new("Reset"))
                            .clicked()
                            .then_some(TopAction::ResetCrop);

                        let (_, _, w, h) = crop::to_source(self.crop, info.width, info.height);
                        ui.label(format!("{w} × {h}"));
                        ui.separator();

                        let zoom = self.zoom_buttons(ui);
                        reset.or(zoom)
                    })
                    .inner;

                preset.or(right)
            })
            .inner
        } else {
            None
        };

        if let Some(err) = &self.error {
            ui.colored_label(Color32::from_rgb(232, 120, 120), err);
        }

        ui.add_space(4.0);
        row1.or(row2)
    }

    fn draw_drop_overlay(&self, ui: &egui::Ui) {
        let ctx = ui.ctx();
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if !hovering {
            return;
        }

        let rect = ctx.content_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            ui.scope_id().with("drop_overlay"),
        ));

        painter.rect_filled(rect, 0.0, Color32::from_black_alpha(150));
        painter.rect_stroke(
            rect.shrink(20.0),
            8.0,
            Stroke::new(2.0, Color32::from_rgb(90, 165, 255)),
            StrokeKind::Inside,
        );
        painter.text(
            Pos2::new(rect.center().x, rect.center().y),
            egui::Align2::CENTER_CENTER,
            "Drop video to open",
            egui::FontId::proportional(18.0),
            Color32::WHITE,
        );
    }

    fn render(self, ui: &mut egui::Ui) -> Self {
        let ctx = ui.ctx().clone();
        let state = self.polled(&ctx).handled_keys(&ctx);

        let dropped = ctx
            .input(|i| i.raw.dropped_files.clone())
            .into_iter()
            .next()
            .map(|f| f.path().to_path_buf());
        let state = match dropped {
            Some(path) => state.loaded(path),
            None => state,
        };

        let top_action = egui::Panel::top("bar")
            .show(ui, |ui| state.draw_top_bar(ui))
            .inner;
        let state = match top_action {
            Some(action) => state.apply_top_action(action),
            None => state,
        };

        let timeline_result = egui::Panel::bottom("trim")
            .show(ui, |ui| {
                ui.add_space(6.0);

                let Some(info) = state.info.as_ref() else {
                    ui.label(" ");
                    ui.add_space(6.0);
                    return None;
                };

                let result = state.timeline.show(
                    ui,
                    TimelineView {
                        info,
                        waveform: state.waveform.as_ref(),
                        time: state.time,
                        trim_in: state.trim_in,
                        trim_out: state.trim_out,
                        playing: state.playing,
                    },
                );
                ui.add_space(6.0);
                Some(result)
            })
            .inner;

        let state = match timeline_result {
            Some((next_timeline, outcome)) => {
                let state = Self {
                    timeline: next_timeline,
                    trim_in: outcome.trim_in,
                    trim_out: outcome.trim_out,
                    ..state
                };
                let state = if outcome.toggle_play {
                    state.toggled_playback()
                } else {
                    state
                };
                match outcome.seek_to {
                    Some(t) => state.sought(t),
                    None => state,
                }
            }
            None => state,
        };

        let stage_result = egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(Color32::from_rgb(28, 28, 28)))
            .show(ui, |ui| {
                let (Some(texture), Some(info)) = (state.texture.as_ref(), state.info.as_ref())
                else {
                    ui.centered_and_justified(|ui| {
                        ui.label("Drop a video here");
                    });
                    return None;
                };

                Some(
                    state
                        .stage
                        .show(ui, texture, info, state.crop, state.preset),
                )
            })
            .inner;

        let state = match stage_result {
            Some((next_stage, outcome)) => {
                let state = Self {
                    stage: next_stage,
                    crop: outcome.crop,
                    ..state
                };
                let state = match outcome.committed_from {
                    Some(previous) => state.with_undo(previous),
                    None => state,
                };
                let state = if outcome.reset_requested {
                    state.reset_crop()
                } else {
                    state
                };

                let wants_hi_res = state.stage.zoom() > 1.5;
                if !state.playing
                    && wants_hi_res != state.frame_is_hi_res
                    && state.preview != state.still
                    && let (Some(path), Some(info)) = (state.path.clone(), state.info.clone())
                {
                    let t = state.time;
                    state.with_still(path, &info, t)
                } else {
                    state
                }
            }
            None => state,
        };

        state.draw_drop_overlay(ui);
        state
    }
}

fn synced_preset(preset: AspectPreset, crop: Rect, info: Option<&Info>) -> AspectPreset {
    let Some(info) = info else {
        return preset;
    };
    let Some(expected) = preset.ratio(info.width, info.height) else {
        return preset;
    };

    let (_, _, w, h) = crop::to_source(crop, info.width, info.height);
    let actual = w as f32 / h.max(1) as f32;
    if (actual - expected).abs() > 0.03 {
        AspectPreset::Free
    } else {
        preset
    }
}
