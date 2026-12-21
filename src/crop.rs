const MIN_BOX_SIZE: f32 = 16.0;
const SNAP_DISTANCE: f32 = 6.0;
const FULL_EPSILON: f32 = 1e-4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const UNIT: Self = Self {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };

    pub fn full(w: f32, h: f32) -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            w,
            h,
        }
    }

    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub fn center_x(self) -> f32 {
        self.x + self.w * 0.5
    }

    pub fn center_y(self) -> f32 {
        self.y + self.h * 0.5
    }

    pub fn aspect(self) -> f32 {
        if self.h <= 0.0 {
            return 1.0;
        }

        self.w / self.h
    }

    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x <= self.right() && y <= self.bottom()
    }

    pub fn is_full_unit(self) -> bool {
        self.x.abs() <= FULL_EPSILON
            && self.y.abs() <= FULL_EPSILON
            && (self.w - 1.0).abs() <= FULL_EPSILON
            && (self.h - 1.0).abs() <= FULL_EPSILON
    }

    pub fn to_screen(self, video: Rect) -> Rect {
        Rect {
            x: video.x + self.x * video.w,
            y: video.y + self.y * video.h,
            w: self.w * video.w,
            h: self.h * video.h,
        }
    }

    pub fn to_unit(self, video: Rect) -> Rect {
        if video.w <= 0.0 || video.h <= 0.0 {
            return Self::UNIT;
        }

        let x = ((self.x - video.x) / video.w).clamp(0.0, 1.0);
        let y = ((self.y - video.y) / video.h).clamp(0.0, 1.0);
        let w = (self.w / video.w).clamp(0.0, 1.0 - x);
        let h = (self.h / video.h).clamp(0.0, 1.0 - y);

        Rect { x, y, w, h }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    Move,
    N,
    S,
    E,
    W,
    Nw,
    Ne,
    Sw,
    Se,
    New,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AspectPreset {
    #[default]
    Free,
    Original,
    Widescreen,
    Vertical,
    Standard,
    Square,
    Portrait,
}

impl AspectPreset {
    pub const ALL: [Self; 7] = [
        Self::Free,
        Self::Original,
        Self::Widescreen,
        Self::Vertical,
        Self::Standard,
        Self::Square,
        Self::Portrait,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Free => "Free",
            Self::Original => "Original",
            Self::Widescreen => "16:9",
            Self::Vertical => "9:16",
            Self::Standard => "4:3",
            Self::Square => "1:1",
            Self::Portrait => "4:5",
        }
    }

    pub fn ratio(self, src_w: i32, src_h: i32) -> Option<f32> {
        match self {
            Self::Free => None,
            Self::Original => Some(src_w as f32 / src_h.max(1) as f32),
            Self::Widescreen => Some(16.0 / 9.0),
            Self::Vertical => Some(9.0 / 16.0),
            Self::Standard => Some(4.0 / 3.0),
            Self::Square => Some(1.0),
            Self::Portrait => Some(4.0 / 5.0),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DragOptions {
    pub lock_aspect: Option<f32>,
    pub from_center: bool,
    pub snap: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SnapGuides {
    pub vertical: Option<f32>,
    pub horizontal: Option<f32>,
}

pub fn hit(rect: Rect, x: f32, y: f32, slop: f32) -> Handle {
    let outer = slop;
    let inner_x = (slop * 0.65).min(rect.w * 0.3).max(5.0);
    let inner_y = (slop * 0.65).min(rect.h * 0.3).max(5.0);

    let near_left = x >= rect.x - outer && x <= rect.x + inner_x;
    let near_right = x >= rect.right() - inner_x && x <= rect.right() + outer;
    let near_top = y >= rect.y - outer && y <= rect.y + inner_y;
    let near_bottom = y >= rect.bottom() - inner_y && y <= rect.bottom() + outer;

    let in_x = x >= rect.x - outer && x <= rect.right() + outer;
    let in_y = y >= rect.y - outer && y <= rect.bottom() + outer;

    if near_left && near_top {
        return Handle::Nw;
    }
    if near_right && near_top {
        return Handle::Ne;
    }
    if near_left && near_bottom {
        return Handle::Sw;
    }
    if near_right && near_bottom {
        return Handle::Se;
    }

    if near_top && in_x {
        return Handle::N;
    }
    if near_bottom && in_x {
        return Handle::S;
    }
    if near_left && in_y {
        return Handle::W;
    }
    if near_right && in_y {
        return Handle::E;
    }

    if rect.contains(x, y) {
        return Handle::Move;
    }

    Handle::New
}

pub fn fit_aspect_centered(current: Rect, bounds: Rect, aspect: f32) -> Rect {
    if aspect <= 0.0 || bounds.w <= 0.0 || bounds.h <= 0.0 {
        return bounds;
    }

    let (w, h) = if bounds.w / bounds.h > aspect {
        (bounds.h * aspect, bounds.h)
    } else {
        (bounds.w, bounds.w / aspect)
    };

    let x = (current.center_x() - w * 0.5).clamp(bounds.x, bounds.right() - w);
    let y = (current.center_y() - h * 0.5).clamp(bounds.y, bounds.bottom() - h);

    Rect { x, y, w, h }
}

pub fn apply_drag(
    start: Rect,
    handle: Handle,
    dx: f32,
    dy: f32,
    bounds: Rect,
    options: DragOptions,
) -> (Rect, SnapGuides) {
    let min_size = MIN_BOX_SIZE.min(bounds.w).min(bounds.h);

    match handle {
        Handle::Move => drag_move(start, dx, dy, bounds, options.snap),
        Handle::New => drag_new(start, dx, dy, bounds, min_size, options),
        _ if options.from_center => {
            drag_from_center(start, handle, dx, dy, bounds, min_size, options)
        }
        _ => drag_resize(start, handle, dx, dy, bounds, min_size, options),
    }
}

fn drag_move(start: Rect, dx: f32, dy: f32, bounds: Rect, snap: bool) -> (Rect, SnapGuides) {
    let raw_x = (start.x + dx).clamp(bounds.x, bounds.right() - start.w);
    let raw_y = (start.y + dy).clamp(bounds.y, bounds.bottom() - start.h);

    let (x, vertical) = if snap {
        snap_move_axis(raw_x, start.w, bounds.x, bounds.right())
    } else {
        (raw_x, None)
    };
    let (y, horizontal) = if snap {
        snap_move_axis(raw_y, start.h, bounds.y, bounds.bottom())
    } else {
        (raw_y, None)
    };

    let rect = Rect {
        x,
        y,
        w: start.w,
        h: start.h,
    };

    (
        rect,
        SnapGuides {
            vertical,
            horizontal,
        },
    )
}

fn snap_move_axis(pos: f32, size: f32, min: f32, max: f32) -> (f32, Option<f32>) {
    let center = (min + max) * 0.5;
    let rect_center = pos + size * 0.5;

    if (rect_center - center).abs() <= SNAP_DISTANCE {
        return ((center - size * 0.5).clamp(min, max - size), Some(center));
    }
    if (pos - min).abs() <= SNAP_DISTANCE {
        return (min, None);
    }
    if (pos + size - max).abs() <= SNAP_DISTANCE {
        return (max - size, None);
    }

    (pos, None)
}

fn snap_edge(value: f32, min: f32, max: f32) -> (f32, Option<f32>) {
    let center = (min + max) * 0.5;

    if (value - center).abs() <= SNAP_DISTANCE {
        return (center, Some(center));
    }
    if (value - min).abs() <= SNAP_DISTANCE {
        return (min, None);
    }
    if (value - max).abs() <= SNAP_DISTANCE {
        return (max, None);
    }

    (value, None)
}

fn drag_new(
    start: Rect,
    dx: f32,
    dy: f32,
    bounds: Rect,
    min_size: f32,
    options: DragOptions,
) -> (Rect, SnapGuides) {
    let ax = start.x.clamp(bounds.x, bounds.right());
    let ay = start.y.clamp(bounds.y, bounds.bottom());
    let raw_tx = (ax + dx).clamp(bounds.x, bounds.right());
    let raw_ty = (ay + dy).clamp(bounds.y, bounds.bottom());

    let (tx, vertical) = if options.snap {
        snap_edge(raw_tx, bounds.x, bounds.right())
    } else {
        (raw_tx, None)
    };
    let (ty, horizontal) = if options.snap {
        snap_edge(raw_ty, bounds.y, bounds.bottom())
    } else {
        (raw_ty, None)
    };

    let dir_x = if tx >= ax { 1.0 } else { -1.0 };
    let dir_y = if ty >= ay { 1.0 } else { -1.0 };

    let max_w = if dir_x > 0.0 {
        bounds.right() - ax
    } else {
        ax - bounds.x
    };
    let max_h = if dir_y > 0.0 {
        bounds.bottom() - ay
    } else {
        ay - bounds.y
    };

    let raw_w = (tx - ax).abs().max(min_size).min(max_w.max(min_size));
    let raw_h = (ty - ay).abs().max(min_size).min(max_h.max(min_size));

    let (w, h) = match options.lock_aspect {
        Some(aspect) if aspect > 0.0 => {
            fit_locked_extent(raw_w, raw_h, max_w, max_h, min_size, aspect)
        }
        _ => (raw_w, raw_h),
    };

    let x = if dir_x > 0.0 { ax } else { ax - w };
    let y = if dir_y > 0.0 { ay } else { ay - h };

    (
        clamp_rect(Rect { x, y, w, h }, bounds, min_size),
        SnapGuides {
            vertical,
            horizontal,
        },
    )
}

fn move_min_edge(
    moved: bool,
    target: f32,
    bound_min: f32,
    bound_max: f32,
    opposite: f32,
    min_size: f32,
    snap: bool,
) -> (f32, Option<f32>) {
    if !moved {
        return (target, None);
    }

    let clamped = target.clamp(bound_min, opposite - min_size);
    if !snap {
        return (clamped, None);
    }

    let (snapped, guide) = snap_edge(clamped, bound_min, bound_max);
    if snapped <= opposite - min_size {
        (snapped, guide)
    } else {
        (clamped, None)
    }
}

fn move_max_edge(
    moved: bool,
    target: f32,
    bound_min: f32,
    bound_max: f32,
    opposite: f32,
    min_size: f32,
    snap: bool,
) -> (f32, Option<f32>) {
    if !moved {
        return (target, None);
    }

    let clamped = target.clamp(opposite + min_size, bound_max);
    if !snap {
        return (clamped, None);
    }

    let (snapped, guide) = snap_edge(clamped, bound_min, bound_max);
    if snapped >= opposite + min_size {
        (snapped, guide)
    } else {
        (clamped, None)
    }
}

fn drag_resize(
    start: Rect,
    handle: Handle,
    dx: f32,
    dy: f32,
    bounds: Rect,
    min_size: f32,
    options: DragOptions,
) -> (Rect, SnapGuides) {
    let moves_left = matches!(handle, Handle::W | Handle::Nw | Handle::Sw);
    let moves_right = matches!(handle, Handle::E | Handle::Ne | Handle::Se);
    let moves_top = matches!(handle, Handle::N | Handle::Nw | Handle::Ne);
    let moves_bottom = matches!(handle, Handle::S | Handle::Sw | Handle::Se);

    let (left, left_guide) = move_min_edge(
        moves_left,
        if moves_left { start.x + dx } else { start.x },
        bounds.x,
        bounds.right(),
        start.right(),
        min_size,
        options.snap,
    );
    let (right, right_guide) = move_max_edge(
        moves_right,
        if moves_right {
            start.right() + dx
        } else {
            start.right()
        },
        bounds.x,
        bounds.right(),
        left,
        min_size,
        options.snap,
    );
    let (top, top_guide) = move_min_edge(
        moves_top,
        if moves_top { start.y + dy } else { start.y },
        bounds.y,
        bounds.bottom(),
        start.bottom(),
        min_size,
        options.snap,
    );
    let (bottom, bottom_guide) = move_max_edge(
        moves_bottom,
        if moves_bottom {
            start.bottom() + dy
        } else {
            start.bottom()
        },
        bounds.y,
        bounds.bottom(),
        top,
        min_size,
        options.snap,
    );

    let guides = SnapGuides {
        vertical: left_guide.or(right_guide),
        horizontal: top_guide.or(bottom_guide),
    };

    let raw = Rect {
        x: left,
        y: top,
        w: right - left,
        h: bottom - top,
    };

    let Some(aspect) = options.lock_aspect.filter(|&a| a > 0.0) else {
        return (raw, guides);
    };

    (
        apply_aspect_resize(start, handle, raw, bounds, min_size, aspect),
        guides,
    )
}

fn apply_aspect_resize(
    start: Rect,
    handle: Handle,
    raw: Rect,
    bounds: Rect,
    min_size: f32,
    aspect: f32,
) -> Rect {
    match handle {
        Handle::N | Handle::S => {
            let anchor_y = if handle == Handle::N {
                start.bottom()
            } else {
                start.y
            };
            let max_h = if handle == Handle::N {
                anchor_y - bounds.y
            } else {
                bounds.bottom() - anchor_y
            };

            let max_h_by_w = (bounds.w / aspect).min(max_h);
            let desired_h = raw.h.clamp(min_size, max_h_by_w.max(min_size));
            let w = (desired_h * aspect).min(bounds.w);
            let h = w / aspect;

            let x = (start.center_x() - w * 0.5).clamp(bounds.x, bounds.right() - w);
            let y = if handle == Handle::N {
                anchor_y - h
            } else {
                anchor_y
            };

            Rect { x, y, w, h }
        }
        Handle::E | Handle::W => {
            let anchor_x = if handle == Handle::W {
                start.right()
            } else {
                start.x
            };
            let max_w = if handle == Handle::W {
                anchor_x - bounds.x
            } else {
                bounds.right() - anchor_x
            };

            let max_w_by_h = (bounds.h * aspect).min(max_w);
            let desired_w = raw.w.clamp(min_size, max_w_by_h.max(min_size));
            let h = (desired_w / aspect).min(bounds.h);
            let w = h * aspect;

            let x = if handle == Handle::W {
                anchor_x - w
            } else {
                anchor_x
            };
            let y = (start.center_y() - h * 0.5).clamp(bounds.y, bounds.bottom() - h);

            Rect { x, y, w, h }
        }
        _ => {
            let anchor_x = if matches!(handle, Handle::Nw | Handle::Sw) {
                start.right()
            } else {
                start.x
            };
            let anchor_y = if matches!(handle, Handle::Nw | Handle::Ne) {
                start.bottom()
            } else {
                start.y
            };

            let max_w = if matches!(handle, Handle::Nw | Handle::Sw) {
                anchor_x - bounds.x
            } else {
                bounds.right() - anchor_x
            };
            let max_h = if matches!(handle, Handle::Nw | Handle::Ne) {
                anchor_y - bounds.y
            } else {
                bounds.bottom() - anchor_y
            };

            let (w, h) = fit_locked_extent(raw.w, raw.h, max_w, max_h, min_size, aspect);

            let x = if matches!(handle, Handle::Nw | Handle::Sw) {
                anchor_x - w
            } else {
                anchor_x
            };
            let y = if matches!(handle, Handle::Nw | Handle::Ne) {
                anchor_y - h
            } else {
                anchor_y
            };

            Rect { x, y, w, h }
        }
    }
}

fn drag_from_center(
    start: Rect,
    handle: Handle,
    dx: f32,
    dy: f32,
    bounds: Rect,
    min_size: f32,
    options: DragOptions,
) -> (Rect, SnapGuides) {
    let cx = start.center_x();
    let cy = start.center_y();
    let max_w = ((cx - bounds.x).min(bounds.right() - cx) * 2.0).max(min_size);
    let max_h = ((cy - bounds.y).min(bounds.bottom() - cy) * 2.0).max(min_size);

    let dw = match handle {
        Handle::W | Handle::Nw | Handle::Sw => -dx * 2.0,
        Handle::E | Handle::Ne | Handle::Se => dx * 2.0,
        _ => 0.0,
    };
    let dh = match handle {
        Handle::N | Handle::Nw | Handle::Ne => -dy * 2.0,
        Handle::S | Handle::Sw | Handle::Se => dy * 2.0,
        _ => 0.0,
    };

    let raw_w = (start.w + dw).clamp(min_size, max_w);
    let raw_h = (start.h + dh).clamp(min_size, max_h);

    let (w, h) = match options.lock_aspect {
        Some(aspect) if aspect > 0.0 => match handle {
            Handle::N | Handle::S => {
                let capped_h = raw_h.min(max_w / aspect).max(min_size);
                (capped_h * aspect, capped_h)
            }
            Handle::E | Handle::W => {
                let capped_w = raw_w.min(max_h * aspect).max(min_size);
                (capped_w, capped_w / aspect)
            }
            _ => fit_locked_extent(raw_w, raw_h, max_w, max_h, min_size, aspect),
        },
        _ => (raw_w, raw_h),
    };

    let rect = Rect {
        x: cx - w * 0.5,
        y: cy - h * 0.5,
        w,
        h,
    };

    (rect, SnapGuides::default())
}

fn fit_locked_extent(
    raw_w: f32,
    raw_h: f32,
    max_w: f32,
    max_h: f32,
    min_size: f32,
    aspect: f32,
) -> (f32, f32) {
    let limit_w = max_w.min(max_h * aspect);
    let min_w = min_size.max(min_size * aspect);
    let proj_w = (raw_w + raw_h * aspect) * 0.5;
    let w = proj_w.clamp(min_w.min(limit_w), limit_w.max(1.0));
    let h = w / aspect;

    (w, h)
}

pub fn clamp_rect(rect: Rect, bounds: Rect, min: f32) -> Rect {
    let w = rect.w.max(min).min(bounds.w);
    let h = rect.h.max(min).min(bounds.h);
    let x = rect.x.clamp(bounds.x, bounds.right() - w);
    let y = rect.y.clamp(bounds.y, bounds.bottom() - h);

    Rect { x, y, w, h }
}

pub fn even(n: i32) -> i32 {
    n.max(0) & !1
}

pub fn to_source(norm: Rect, src_w: i32, src_h: i32) -> (i32, i32, i32, i32) {
    let max_w = even(src_w).max(2);
    let max_h = even(src_h).max(2);

    let w = even((norm.w * src_w as f32).round() as i32).clamp(2, max_w);
    let h = even((norm.h * src_h as f32).round() as i32).clamp(2, max_h);

    let raw_x = even((norm.x * src_w as f32).round() as i32);
    let raw_y = even((norm.y * src_h as f32).round() as i32);
    let x = if raw_x + w > max_w {
        even(max_w - w)
    } else {
        raw_x
    };
    let y = if raw_y + h > max_h {
        even(max_h - h)
    } else {
        raw_y
    };

    (x.max(0), y.max(0), w, h)
}
