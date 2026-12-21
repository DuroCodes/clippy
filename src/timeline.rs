use crate::media::Info;
use crate::waveform::Waveform;
use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, FontId, Pos2, Rect as ERect, Sense, Stroke, Vec2,
};

const MIN_CLIP_SECS: f64 = 0.04;
const HANDLE_WIDTH: f32 = 12.0;
const HANDLE_HIT: f32 = 18.0;
const RAIL_THICKNESS: f32 = 3.0;

const TRACK_BG: Color32 = Color32::from_rgb(46, 46, 48);
const TRACK_ACTIVE: Color32 = Color32::from_rgb(66, 66, 70);
const TRIM_YELLOW: Color32 = Color32::from_rgb(245, 200, 56);
const TRIM_YELLOW_HOT: Color32 = Color32::from_rgb(255, 218, 92);
const HANDLE_GRIP: Color32 = Color32::from_rgb(40, 34, 14);
const WAVE_BAR: f32 = 2.0;
const WAVE_STEP: f32 = 3.0;
const WAVE_TRIMMED: Color32 = Color32::from_rgb(74, 74, 78);
const WAVE_KEPT: Color32 = Color32::from_rgb(160, 160, 168);
const WAVE_PLAYED: Color32 = Color32::from_rgb(245, 208, 96);
const PLAYHEAD: Color32 = Color32::WHITE;
const PLAYHEAD_SHADOW: Color32 = Color32::from_black_alpha(150);
const PILL_BG: Color32 = Color32::from_rgba_premultiplied(16, 16, 18, 220);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrimKind {
    Playhead,
    Start,
    End,
}

#[derive(Clone, Copy, Debug)]
struct ActiveDrag {
    kind: TrimKind,
    grab_offset: f32,
}

#[derive(Clone, Copy)]
pub struct TimelineState {
    drag: Option<ActiveDrag>,
}

pub struct TimelineView<'a> {
    pub info: &'a Info,
    pub waveform: Option<&'a Waveform>,
    pub time: f64,
    pub trim_in: f64,
    pub trim_out: f64,
    pub playing: bool,
}

pub struct TimelineOutcome {
    pub trim_in: f64,
    pub trim_out: f64,
    pub toggle_play: bool,
    pub seek_to: Option<f64>,
}

impl TimelineState {
    pub fn new() -> Self {
        Self { drag: None }
    }

    pub fn show(self, ui: &mut egui::Ui, view: TimelineView<'_>) -> (Self, TimelineOutcome) {
        let TimelineView {
            info,
            waveform,
            time,
            trim_in,
            trim_out,
            playing,
        } = view;
        let is_trimmed = trim_in > 0.01 || trim_out < (info.duration - 0.01).max(0.0);

        let (toggle_play, reset_trim) = ui
            .horizontal(|ui| {
                let play_label = if playing { "Pause" } else { "Play" };
                let toggled = ui.button(play_label).clicked();

                ui.label(format!("{}  /  {}", clock(time), clock(info.duration)));

                if is_trimmed {
                    let clip_len = (trim_out - trim_in).max(0.0);
                    ui.label(format!("({})", clock(clip_len)));
                }

                let reset = ui
                    .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        is_trimmed && ui.button("Reset").clicked()
                    })
                    .inner;

                (toggled, reset)
            })
            .inner;

        let (base_in, base_out) = if reset_trim {
            (0.0, info.duration)
        } else {
            (trim_in, trim_out)
        };

        ui.add_space(6.0);

        let height = if info.has_audio { 56.0 } else { 34.0 };
        let (response, painter) = ui.allocate_painter(
            Vec2::new(ui.available_width(), height),
            Sense::click_and_drag(),
        );
        let rect = response.rect;
        let track = ERect::from_min_max(
            Pos2::new(rect.left() + HANDLE_WIDTH, rect.top() + 2.0),
            Pos2::new(rect.right() - HANDLE_WIDTH, rect.bottom() - 2.0),
        );

        let duration = info.duration.max(0.001);
        let x_at = |t: f64| track.left() + (t / duration).clamp(0.0, 1.0) as f32 * track.width();
        let t_at = |x: f32| {
            ((x - track.left()) / track.width().max(1.0)).clamp(0.0, 1.0) as f64 * info.duration
        };

        let in_x = x_at(base_in);
        let out_x = x_at(base_out);
        let left_handle_cx = in_x - HANDLE_WIDTH * 0.5;
        let right_handle_cx = out_x + HANDLE_WIDTH * 0.5;

        let hit_target = |x: f32| {
            let d_start = (x - left_handle_cx).abs().min((x - in_x).abs());
            let d_end = (x - right_handle_cx).abs().min((x - out_x).abs());

            if d_start <= HANDLE_HIT && d_start <= d_end {
                TrimKind::Start
            } else if d_end <= HANDLE_HIT {
                TrimKind::End
            } else {
                TrimKind::Playhead
            }
        };

        let hover_target = response.hover_pos().map(|p| hit_target(p.x));
        if let Some(target) = self.drag.map(|d| d.kind).or(hover_target) {
            let icon = match target {
                TrimKind::Start | TrimKind::End => CursorIcon::ResizeHorizontal,
                TrimKind::Playhead => CursorIcon::PointingHand,
            };
            response.clone().on_hover_cursor(icon);
        }

        let pointer = response.interact_pointer_pos();
        let press_origin = ui.input(|i| i.pointer.press_origin()).or(pointer);

        let started_drag = match (
            self.drag,
            response.is_pointer_button_down_on(),
            press_origin,
        ) {
            (None, true, Some(origin)) => {
                let kind = hit_target(origin.x);
                let grab_offset = match kind {
                    TrimKind::Start => in_x - origin.x,
                    TrimKind::End => out_x - origin.x,
                    TrimKind::Playhead => 0.0,
                };
                Some(ActiveDrag { kind, grab_offset })
            }
            (existing, _, _) => existing,
        };

        let (next_in, next_out, seek_to) = match (started_drag, pointer) {
            (Some(drag), Some(pos)) => {
                let t = t_at(pos.x + drag.grab_offset);
                match drag.kind {
                    TrimKind::Start => {
                        let start = t.min(base_out - MIN_CLIP_SECS).max(0.0);
                        (start, base_out, Some(start))
                    }
                    TrimKind::End => {
                        let end = t.max(base_in + MIN_CLIP_SECS).min(info.duration);
                        (base_in, end, Some(end))
                    }
                    TrimKind::Playhead => (base_in, base_out, Some(t.clamp(base_in, base_out))),
                }
            }
            _ => (base_in, base_out, None),
        };

        let next_drag = if !response.is_pointer_button_down_on() && !response.dragged() {
            None
        } else {
            started_drag
        };

        let in_x = x_at(next_in);
        let out_x = x_at(next_out);
        let play_x = x_at(time.clamp(next_in, next_out));

        let outer_track = ERect::from_min_max(
            Pos2::new(rect.left(), track.top()),
            Pos2::new(rect.right(), track.bottom()),
        );
        painter.rect_filled(outer_track, 5.0, TRACK_BG);

        let kept_rect = ERect::from_min_max(
            Pos2::new(in_x, track.top()),
            Pos2::new(out_x, track.bottom()),
        );
        painter.rect_filled(kept_rect, 0.0, TRACK_ACTIVE);

        if let Some(waveform) = waveform {
            let count = (track.width() / WAVE_STEP) as usize;
            let max_height = track.height() - 14.0;

            for (n, level) in waveform
                .bars(count, duration / count.max(1) as f64)
                .enumerate()
            {
                let x = track.left() + (n as f32 + 0.5) * WAVE_STEP;
                let size = Vec2::new(WAVE_BAR, (level * max_height).max(WAVE_BAR));
                let color = if x < in_x || x > out_x {
                    WAVE_TRIMMED
                } else if x < play_x {
                    WAVE_PLAYED
                } else {
                    WAVE_KEPT
                };
                let center = Pos2::new(x, track.center().y);

                painter.rect_filled(ERect::from_center_size(center, size), 1.0, color);
            }
        }

        let active_kind = next_drag.map(|d| d.kind).or(hover_target);
        draw_bracket(
            &painter,
            track,
            in_x,
            out_x,
            active_kind == Some(TrimKind::Start),
            active_kind == Some(TrimKind::End),
        );

        let scrub_x = match next_drag.map(|d| d.kind) {
            Some(TrimKind::Start) => Some((in_x, next_in)),
            Some(TrimKind::End) => Some((out_x, next_out)),
            Some(TrimKind::Playhead) => Some((play_x, time.clamp(next_in, next_out))),
            None => response.hover_pos().map(|p| {
                let hx = p.x.clamp(track.left(), track.right());
                (hx, t_at(hx))
            }),
        };

        if let Some((hx, ht)) = scrub_x {
            if next_drag.is_none() {
                painter.line_segment(
                    [
                        Pos2::new(hx, track.top() + RAIL_THICKNESS),
                        Pos2::new(hx, track.bottom() - RAIL_THICKNESS),
                    ],
                    Stroke::new(1.0, Color32::from_white_alpha(65)),
                );
            }
            draw_time_pill(&painter, track, hx, ht);
        }

        painter.line_segment(
            [
                Pos2::new(play_x, track.top() - 1.0),
                Pos2::new(play_x, track.bottom() + 1.0),
            ],
            Stroke::new(4.0, PLAYHEAD_SHADOW),
        );
        painter.line_segment(
            [
                Pos2::new(play_x, track.top() - 1.0),
                Pos2::new(play_x, track.bottom() + 1.0),
            ],
            Stroke::new(2.0, PLAYHEAD),
        );

        (
            Self { drag: next_drag },
            TimelineOutcome {
                trim_in: next_in,
                trim_out: next_out,
                toggle_play,
                seek_to,
            },
        )
    }
}

fn draw_bracket(
    painter: &egui::Painter,
    track: ERect,
    in_x: f32,
    out_x: f32,
    start_hot: bool,
    end_hot: bool,
) {
    let top_rail = ERect::from_min_max(
        Pos2::new(in_x, track.top()),
        Pos2::new(out_x, track.top() + RAIL_THICKNESS),
    );
    let bottom_rail = ERect::from_min_max(
        Pos2::new(in_x, track.bottom() - RAIL_THICKNESS),
        Pos2::new(out_x, track.bottom()),
    );
    painter.rect_filled(top_rail, 0.0, TRIM_YELLOW);
    painter.rect_filled(bottom_rail, 0.0, TRIM_YELLOW);

    let left_rect = ERect::from_min_max(
        Pos2::new(in_x - HANDLE_WIDTH, track.top()),
        Pos2::new(in_x, track.bottom()),
    );
    let left_radius = CornerRadius {
        nw: 5,
        sw: 5,
        ne: 0,
        se: 0,
    };
    painter.rect_filled(
        left_rect,
        left_radius,
        if start_hot {
            TRIM_YELLOW_HOT
        } else {
            TRIM_YELLOW
        },
    );
    draw_grip(painter, left_rect.center());

    let right_rect = ERect::from_min_max(
        Pos2::new(out_x, track.top()),
        Pos2::new(out_x + HANDLE_WIDTH, track.bottom()),
    );
    let right_radius = CornerRadius {
        nw: 0,
        sw: 0,
        ne: 5,
        se: 5,
    };
    painter.rect_filled(
        right_rect,
        right_radius,
        if end_hot {
            TRIM_YELLOW_HOT
        } else {
            TRIM_YELLOW
        },
    );
    draw_grip(painter, right_rect.center());
}

fn draw_grip(painter: &egui::Painter, center: Pos2) {
    painter.line_segment(
        [
            Pos2::new(center.x, center.y - 6.0),
            Pos2::new(center.x, center.y + 6.0),
        ],
        Stroke::new(1.5, HANDLE_GRIP),
    );
}

fn draw_time_pill(painter: &egui::Painter, track: ERect, x: f32, t: f64) {
    let galley = painter.layout_no_wrap(clock(t), FontId::monospace(10.5), Color32::WHITE);
    let pad = Vec2::new(5.0, 2.0);
    let size = galley.size() + pad * 2.0;
    let px = if x + 10.0 + size.x <= track.right() - 4.0 {
        x + 10.0
    } else {
        (x - size.x - 10.0).max(track.left() + 4.0)
    };
    let py = track.center().y - size.y * 0.5;
    let pill = ERect::from_min_size(Pos2::new(px, py), size);

    painter.rect_filled(pill, 3.0, PILL_BG);
    painter.galley(pill.min + pad, galley, Color32::WHITE);
}

pub fn clock(t: f64) -> String {
    let t = t.max(0.0);
    let m = (t / 60.0).floor() as i32;
    let s = t - (m as f64) * 60.0;

    format!("{m}:{s:04.1}")
}
