use crate::crop::{self, AspectPreset, DragOptions, Handle, Rect, SnapGuides};
use crate::media::Info;
use eframe::egui::{
    self, Color32, CursorIcon, FontId, PointerButton, Pos2, Rect as ERect, Sense, Stroke,
    StrokeKind, Vec2,
};

const HIT_SLOP: f32 = 24.0;
const STAGE_PAD: f32 = 28.0;
const NEW_DRAG_THRESHOLD: f32 = 4.0;
const MAX_PIXEL_POINTS: f32 = 32.0;
const PIXEL_GRID_MIN_PX: f32 = 6.0;
const PIXEL_GRID_FULL_PX: f32 = 12.0;
const PIXEL_SNAP_MIN_PX: f32 = 4.0;

const ACCENT: Color32 = Color32::from_rgb(90, 165, 255);
const SCRIM_IDLE: Color32 = Color32::from_black_alpha(150);
const SCRIM_DRAG: Color32 = Color32::from_black_alpha(178);
const PILL_BG: Color32 = Color32::from_rgba_premultiplied(16, 16, 18, 218);

#[derive(Clone, Copy)]
pub struct StageState {
    drag: Option<Drag>,
    guides: SnapGuides,
    zoom: f32,
    pan: Vec2,
    last_fit: Option<ERect>,
}

#[derive(Clone, Copy)]
struct Drag {
    handle: Handle,
    start_screen: Rect,
    start_norm: Rect,
    origin: Pos2,
    activated: bool,
}

pub struct StageOutcome {
    pub crop: Rect,
    pub committed_from: Option<Rect>,
    pub reset_requested: bool,
}

impl StageState {
    pub fn new() -> Self {
        Self {
            drag: None,
            guides: SnapGuides::default(),
            zoom: 1.0,
            pan: Vec2::ZERO,
            last_fit: None,
        }
    }

    pub fn cancel_drag(self) -> Self {
        Self {
            drag: None,
            guides: SnapGuides::default(),
            ..self
        }
    }

    pub fn reset_view(self) -> Self {
        Self {
            zoom: 1.0,
            pan: Vec2::ZERO,
            ..self
        }
    }

    pub fn zoom(self) -> f32 {
        self.zoom
    }

    pub fn zoom_by(self, factor: f32, info: &Info) -> Self {
        let Some(fit) = self.last_fit else {
            return self;
        };

        self.with_zoom(
            self.zoom * factor,
            fit.center(),
            fit,
            max_zoom_for(fit, info),
        )
    }

    fn with_zoom(self, next_zoom: f32, anchor: Pos2, fit: ERect, max_zoom: f32) -> Self {
        let clamped = next_zoom.clamp(1.0, max_zoom);
        if clamped <= 1.001 {
            return self.reset_view();
        }

        let ratio = clamped / self.zoom;
        let offset = anchor - fit.center();
        Self {
            zoom: clamped,
            pan: offset * (1.0 - ratio) + self.pan * ratio,
            ..self
        }
    }

    fn clamped_pan(self, stage_rect: ERect, fit: ERect) -> Self {
        if self.zoom <= 1.001 {
            return self.reset_view();
        }

        let half_video = fit.size() * self.zoom * 0.5;
        let avail_half = (stage_rect.size() * 0.5 - Vec2::splat(STAGE_PAD)).max(Vec2::ZERO);
        let max_pan = (half_video - avail_half).max(Vec2::ZERO);

        Self {
            pan: Vec2::new(
                self.pan.x.clamp(-max_pan.x, max_pan.x),
                self.pan.y.clamp(-max_pan.y, max_pan.y),
            ),
            ..self
        }
    }

    pub fn show(
        self,
        ui: &mut egui::Ui,
        texture: &egui::TextureHandle,
        info: &Info,
        crop_norm: Rect,
        preset: AspectPreset,
    ) -> (Self, StageOutcome) {
        let avail = ui.available_size();
        let (response, raw_painter) = ui.allocate_painter(avail, Sense::click_and_drag());
        let stage_rect = response.rect;
        let painter = raw_painter.with_clip_rect(stage_rect);
        let fit = fit_rect(stage_rect, info.width as f32 / info.height as f32);
        let max_zoom = max_zoom_for(fit, info);

        let zoomed = Self {
            last_fit: Some(fit),
            ..self
        }
        .handle_zoom_and_pan(ui, &response, stage_rect, fit, max_zoom);

        let video_egui =
            ERect::from_center_size(fit.center() + zoomed.pan, fit.size() * zoomed.zoom);
        let video = from_egui(video_egui);
        let safe_zone = video_egui.expand(STAGE_PAD);

        painter.image(
            texture.id(),
            video_egui,
            ERect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );

        let px_w = video_egui.width() / info.width.max(1) as f32;
        let px_h = video_egui.height() / info.height.max(1) as f32;
        draw_pixel_grid(&painter, stage_rect, video_egui, info, px_w, px_h);

        let initial_crop_screen = crop_norm.to_screen(video);
        let is_panning = zoomed.zoom > 1.0
            && ui.input(|i| {
                i.pointer.button_down(PointerButton::Middle)
                    || i.pointer.button_down(PointerButton::Secondary)
            });

        let hovered_handle = response
            .hover_pos()
            .filter(|p| safe_zone.contains(*p))
            .map(|p| crop::hit(initial_crop_screen, p.x, p.y, HIT_SLOP));

        if is_panning {
            response.clone().on_hover_cursor(CursorIcon::Grabbing);
        } else if let Some(active) = zoomed.drag.map(|d| d.handle).or(hovered_handle) {
            let icon = cursor_for(active, zoomed.drag.is_some());
            response.clone().on_hover_cursor(icon);
        }

        let reset_requested = response.double_clicked()
            && response
                .interact_pointer_pos()
                .is_some_and(|pos| initial_crop_screen.contains(pos.x, pos.y))
            && !crop_norm.is_full_unit();

        let primary_down = response.is_pointer_button_down_on()
            && ui.input(|i| i.pointer.button_down(PointerButton::Primary));
        let pointer = response.interact_pointer_pos();
        let press_origin = ui.input(|i| i.pointer.press_origin()).or(pointer);

        let started_drag = match (zoomed.drag, primary_down, press_origin) {
            (None, true, Some(origin)) if safe_zone.contains(origin) => {
                let handle = crop::hit(initial_crop_screen, origin.x, origin.y, HIT_SLOP);
                let start_screen = if handle == Handle::New {
                    Rect {
                        x: origin.x.clamp(video.x, video.right()),
                        y: origin.y.clamp(video.y, video.bottom()),
                        w: 0.0,
                        h: 0.0,
                    }
                } else {
                    initial_crop_screen
                };

                Some(Drag {
                    handle,
                    start_screen,
                    start_norm: crop_norm,
                    origin,
                    activated: handle != Handle::New,
                })
            }
            (existing, _, _) => existing,
        };

        let (updated_drag, crop_screen, next_norm, guides) = match (started_drag, pointer) {
            (Some(drag), Some(pos)) => {
                let dx = pos.x - drag.origin.x;
                let dy = pos.y - drag.origin.y;
                let activated = drag.activated || dx.hypot(dy) >= NEW_DRAG_THRESHOLD;
                let next_drag = Drag { activated, ..drag };

                if activated && (dx != 0.0 || dy != 0.0) {
                    let (shift, alt, cmd) = ui.input(|i| {
                        (
                            i.modifiers.shift,
                            i.modifiers.alt,
                            i.modifiers.command || i.modifiers.ctrl,
                        )
                    });

                    let lock_aspect = preset.ratio(info.width, info.height).or_else(|| {
                        if !shift {
                            return None;
                        }

                        if drag.handle == Handle::New {
                            Some(1.0)
                        } else {
                            Some(drag.start_screen.aspect())
                        }
                    });

                    let options = DragOptions {
                        lock_aspect,
                        from_center: alt,
                        snap: !cmd,
                    };

                    let (raw_screen, guides) =
                        crop::apply_drag(drag.start_screen, drag.handle, dx, dy, video, options);
                    let snapped_screen = if options.snap
                        && options.lock_aspect.is_none()
                        && px_w >= PIXEL_SNAP_MIN_PX
                        && px_h >= PIXEL_SNAP_MIN_PX
                    {
                        snap_to_pixels(raw_screen, drag.handle, video, px_w, px_h)
                    } else {
                        raw_screen
                    };

                    (
                        Some(next_drag),
                        snapped_screen,
                        snapped_screen.to_unit(video),
                        guides,
                    )
                } else {
                    (
                        Some(next_drag),
                        initial_crop_screen,
                        crop_norm,
                        zoomed.guides,
                    )
                }
            }
            (drag, _) => (drag, initial_crop_screen, crop_norm, zoomed.guides),
        };

        let finished = !primary_down && !response.dragged_by(PointerButton::Primary);
        let (final_drag, final_guides, committed_from) = if finished {
            let committed = updated_drag
                .filter(|d| d.activated && d.start_norm != next_norm)
                .map(|d| d.start_norm);
            (None, SnapGuides::default(), committed)
        } else {
            (updated_drag, guides, None)
        };

        let is_dragging = final_drag.is_some_and(|d| d.activated);
        let active_handle = final_drag
            .filter(|d| d.activated)
            .map(|d| d.handle)
            .or(hovered_handle);

        let crop_egui = to_egui(crop_screen);
        draw_scrim(&painter, video_egui, crop_egui, is_dragging);
        draw_frame(&painter, crop_egui, is_dragging, next_norm.is_full_unit());
        draw_guides(&painter, video_egui, final_guides);
        draw_handles(&painter, crop_egui, active_handle);
        draw_badge(
            &painter, stage_rect, video_egui, crop_egui, next_norm, info, preset,
        );

        let next_state = Self {
            drag: final_drag,
            guides: final_guides,
            ..zoomed
        };

        (
            next_state,
            StageOutcome {
                crop: next_norm,
                committed_from,
                reset_requested,
            },
        )
    }

    fn handle_zoom_and_pan(
        self,
        ui: &egui::Ui,
        response: &egui::Response,
        stage_rect: ERect,
        fit: ERect,
        max_zoom: f32,
    ) -> Self {
        let after_hover = if response.hovered() {
            let (zoom_delta, scroll_delta, hover_pos) = ui.input(|i| {
                (
                    i.zoom_delta(),
                    i.smooth_scroll_delta,
                    i.pointer.hover_pos().unwrap_or(fit.center()),
                )
            });

            if (zoom_delta - 1.0).abs() > 1e-4 {
                self.with_zoom(self.zoom * zoom_delta, hover_pos, fit, max_zoom)
            } else if self.zoom > 1.0 && scroll_delta != Vec2::ZERO {
                Self {
                    pan: self.pan + scroll_delta,
                    ..self
                }
            } else {
                self
            }
        } else {
            self
        };

        let after_drag = if after_hover.zoom > 1.0
            && (response.dragged_by(PointerButton::Middle)
                || response.dragged_by(PointerButton::Secondary))
        {
            Self {
                pan: after_hover.pan + response.drag_delta(),
                ..after_hover
            }
        } else {
            after_hover
        };

        after_drag.clamped_pan(stage_rect, fit)
    }
}

fn max_zoom_for(fit: ERect, info: &Info) -> f32 {
    let base_px = (fit.width() / info.width.max(1) as f32).max(0.05);
    (MAX_PIXEL_POINTS / base_px).max(8.0)
}

fn snap_to_pixels(rect: Rect, handle: Handle, video: Rect, px_w: f32, px_h: f32) -> Rect {
    let snap_x = |x: f32| {
        let col = ((x - video.x) / px_w).round();
        (video.x + col * px_w).clamp(video.x, video.right())
    };
    let snap_y = |y: f32| {
        let row = ((y - video.y) / px_h).round();
        (video.y + row * px_h).clamp(video.y, video.bottom())
    };

    if handle == Handle::Move {
        let x = snap_x(rect.x).min(video.right() - rect.w);
        let y = snap_y(rect.y).min(video.bottom() - rect.h);
        return Rect {
            x,
            y,
            w: rect.w,
            h: rect.h,
        };
    }

    let left = if matches!(handle, Handle::W | Handle::Nw | Handle::Sw | Handle::New) {
        snap_x(rect.x)
    } else {
        rect.x
    };
    let right = if matches!(handle, Handle::E | Handle::Ne | Handle::Se | Handle::New) {
        snap_x(rect.right())
    } else {
        rect.right()
    };
    let top = if matches!(handle, Handle::N | Handle::Nw | Handle::Ne | Handle::New) {
        snap_y(rect.y)
    } else {
        rect.y
    };
    let bottom = if matches!(handle, Handle::S | Handle::Sw | Handle::Se | Handle::New) {
        snap_y(rect.bottom())
    } else {
        rect.bottom()
    };

    Rect {
        x: left,
        y: top,
        w: (right - left).max(px_w),
        h: (bottom - top).max(px_h),
    }
}

fn draw_pixel_grid(
    painter: &egui::Painter,
    stage_rect: ERect,
    video: ERect,
    info: &Info,
    px_w: f32,
    px_h: f32,
) {
    let px = px_w.min(px_h);
    if px < PIXEL_GRID_MIN_PX {
        return;
    }

    let t = ((px - PIXEL_GRID_MIN_PX) / (PIXEL_GRID_FULL_PX - PIXEL_GRID_MIN_PX)).clamp(0.0, 1.0);
    let alpha = (t * 80.0).round() as u8;
    if alpha == 0 {
        return;
    }

    let visible = video.intersect(stage_rect);
    if visible.width() <= 0.0 || visible.height() <= 0.0 {
        return;
    }

    let stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(180, 180, 180, alpha));

    let first_col = ((visible.left() - video.left()) / px_w).ceil().max(1.0) as i32;
    let last_col = ((visible.right() - video.left()) / px_w)
        .floor()
        .min((info.width - 1) as f32) as i32;
    for col in first_col..=last_col {
        let x = video.left() + col as f32 * px_w;
        painter.line_segment(
            [Pos2::new(x, visible.top()), Pos2::new(x, visible.bottom())],
            stroke,
        );
    }

    let first_row = ((visible.top() - video.top()) / px_h).ceil().max(1.0) as i32;
    let last_row = ((visible.bottom() - video.top()) / px_h)
        .floor()
        .min((info.height - 1) as f32) as i32;
    for row in first_row..=last_row {
        let y = video.top() + row as f32 * px_h;
        painter.line_segment(
            [Pos2::new(visible.left(), y), Pos2::new(visible.right(), y)],
            stroke,
        );
    }
}

fn fit_rect(bounds: ERect, aspect: f32) -> ERect {
    let avail = ERect::from_min_max(
        bounds.min + Vec2::splat(STAGE_PAD),
        bounds.max - Vec2::splat(STAGE_PAD),
    );
    let safe_aspect = aspect.max(0.01);
    let raw_w = avail.width().max(1.0);
    let raw_h = raw_w / safe_aspect;

    let (w, h) = if raw_h > avail.height() {
        let h = avail.height().max(1.0);
        (h * safe_aspect, h)
    } else {
        (raw_w, raw_h)
    };

    ERect::from_center_size(avail.center(), Vec2::new(w, h))
}

fn to_egui(rect: Rect) -> ERect {
    ERect::from_min_size(Pos2::new(rect.x, rect.y), Vec2::new(rect.w, rect.h))
}

fn from_egui(rect: ERect) -> Rect {
    Rect {
        x: rect.left(),
        y: rect.top(),
        w: rect.width(),
        h: rect.height(),
    }
}

fn draw_scrim(painter: &egui::Painter, video: ERect, crop: ERect, dragging: bool) {
    let fill = if dragging { SCRIM_DRAG } else { SCRIM_IDLE };

    painter.rect_filled(
        ERect::from_min_max(video.left_top(), Pos2::new(video.right(), crop.top())),
        0.0,
        fill,
    );
    painter.rect_filled(
        ERect::from_min_max(Pos2::new(video.left(), crop.bottom()), video.right_bottom()),
        0.0,
        fill,
    );
    painter.rect_filled(
        ERect::from_min_max(
            Pos2::new(video.left(), crop.top()),
            Pos2::new(crop.left(), crop.bottom()),
        ),
        0.0,
        fill,
    );
    painter.rect_filled(
        ERect::from_min_max(
            Pos2::new(crop.right(), crop.top()),
            Pos2::new(video.right(), crop.bottom()),
        ),
        0.0,
        fill,
    );
}

fn draw_frame(painter: &egui::Painter, crop: ERect, dragging: bool, is_full: bool) {
    painter.rect_stroke(
        crop,
        0.0,
        Stroke::new(3.0, Color32::from_black_alpha(125)),
        StrokeKind::Middle,
    );
    painter.rect_stroke(
        crop,
        0.0,
        Stroke::new(1.25, Color32::from_white_alpha(235)),
        StrokeKind::Middle,
    );

    if !dragging && is_full {
        return;
    }

    let grid_alpha = if dragging { 115 } else { 42 };
    let grid_stroke = Stroke::new(1.0, Color32::from_white_alpha(grid_alpha));

    for i in 1..3 {
        let x = crop.left() + crop.width() * (i as f32) / 3.0;
        let y = crop.top() + crop.height() * (i as f32) / 3.0;

        painter.line_segment(
            [Pos2::new(x, crop.top()), Pos2::new(x, crop.bottom())],
            grid_stroke,
        );
        painter.line_segment(
            [Pos2::new(crop.left(), y), Pos2::new(crop.right(), y)],
            grid_stroke,
        );
    }
}

fn draw_guides(painter: &egui::Painter, video: ERect, guides: SnapGuides) {
    let stroke = Stroke::new(1.0, ACCENT);

    if let Some(x) = guides.vertical {
        painter.line_segment(
            [Pos2::new(x, video.top()), Pos2::new(x, video.bottom())],
            stroke,
        );
    }

    if let Some(y) = guides.horizontal {
        painter.line_segment(
            [Pos2::new(video.left(), y), Pos2::new(video.right(), y)],
            stroke,
        );
    }
}

fn draw_handles(painter: &egui::Painter, crop: ERect, active: Option<Handle>) {
    let arm = 14.0_f32
        .min(crop.width() * 0.3)
        .min(crop.height() * 0.3)
        .max(6.0);
    let shadow = Stroke::new(5.0, Color32::from_black_alpha(150));

    let corners = [
        (
            Handle::Nw,
            crop.left_top(),
            Vec2::new(arm, 0.0),
            Vec2::new(0.0, arm),
        ),
        (
            Handle::Ne,
            crop.right_top(),
            Vec2::new(-arm, 0.0),
            Vec2::new(0.0, arm),
        ),
        (
            Handle::Sw,
            crop.left_bottom(),
            Vec2::new(arm, 0.0),
            Vec2::new(0.0, -arm),
        ),
        (
            Handle::Se,
            crop.right_bottom(),
            Vec2::new(-arm, 0.0),
            Vec2::new(0.0, -arm),
        ),
    ];

    for (handle, p, a, b) in corners {
        let is_hot = active == Some(handle);
        let color = if is_hot { ACCENT } else { Color32::WHITE };
        let width = if is_hot { 3.5 } else { 2.5 };
        let stroke = Stroke::new(width, color);

        painter.line_segment([p, p + a], shadow);
        painter.line_segment([p, p + b], shadow);
        painter.line_segment([p, p + a], stroke);
        painter.line_segment([p, p + b], stroke);
    }

    let bar_h = 12.0_f32.min(crop.width() * 0.22);
    let bar_v = 12.0_f32.min(crop.height() * 0.22);
    let edges = [
        (
            Handle::N,
            Pos2::new(crop.center().x, crop.top()),
            Vec2::new(bar_h, 0.0),
        ),
        (
            Handle::S,
            Pos2::new(crop.center().x, crop.bottom()),
            Vec2::new(bar_h, 0.0),
        ),
        (
            Handle::W,
            Pos2::new(crop.left(), crop.center().y),
            Vec2::new(0.0, bar_v),
        ),
        (
            Handle::E,
            Pos2::new(crop.right(), crop.center().y),
            Vec2::new(0.0, bar_v),
        ),
    ];

    for (handle, p, half) in edges {
        if half.length() < 4.0 {
            continue;
        }

        let is_hot = active == Some(handle);
        let color = if is_hot { ACCENT } else { Color32::WHITE };
        let width = if is_hot { 4.0 } else { 3.0 };

        painter.line_segment([p - half, p + half], shadow);
        painter.line_segment([p - half, p + half], Stroke::new(width, color));
    }
}

fn draw_badge(
    painter: &egui::Painter,
    stage_rect: ERect,
    video: ERect,
    crop: ERect,
    crop_norm: Rect,
    info: &Info,
    preset: AspectPreset,
) {
    let (_, _, w, h) = crop::to_source(crop_norm, info.width, info.height);
    let label = match preset {
        AspectPreset::Free => format!("{w} × {h}"),
        other => format!("{w} × {h} · {}", other.label()),
    };

    let galley = painter.layout_no_wrap(label, FontId::proportional(12.0), Color32::WHITE);
    let pad = Vec2::new(7.0, 3.0);
    let pill_size = galley.size() + pad * 2.0;

    let fits_inside = crop.width() >= pill_size.x + 28.0 && crop.height() >= pill_size.y + 28.0;
    let margin = 10.0;

    let raw_origin = if fits_inside {
        Pos2::new(crop.left() + margin, crop.top() + margin)
    } else if crop.top() - pill_size.y - 8.0 >= video.top() - STAGE_PAD + 4.0 {
        Pos2::new(crop.left(), crop.top() - pill_size.y - 8.0)
    } else {
        Pos2::new(crop.left(), crop.bottom() + 8.0)
    };

    let clamp_bounds = stage_rect.shrink(8.0);
    let origin = Pos2::new(
        raw_origin.x.clamp(
            clamp_bounds.left(),
            (clamp_bounds.right() - pill_size.x).max(clamp_bounds.left()),
        ),
        raw_origin.y.clamp(
            clamp_bounds.top(),
            (clamp_bounds.bottom() - pill_size.y).max(clamp_bounds.top()),
        ),
    );

    let pill = ERect::from_min_size(origin, pill_size);
    painter.rect_filled(pill, 4.0, PILL_BG);
    painter.galley(pill.min + pad, galley, Color32::WHITE);
}

fn cursor_for(handle: Handle, dragging: bool) -> CursorIcon {
    match handle {
        Handle::Move if dragging => CursorIcon::Grabbing,
        Handle::Move => CursorIcon::Grab,
        Handle::N | Handle::S => CursorIcon::ResizeVertical,
        Handle::E | Handle::W => CursorIcon::ResizeHorizontal,
        Handle::Nw | Handle::Se => CursorIcon::ResizeNwSe,
        Handle::Ne | Handle::Sw => CursorIcon::ResizeNeSw,
        Handle::New => CursorIcon::Crosshair,
    }
}
