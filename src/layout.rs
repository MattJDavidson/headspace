//! Where everything sits, in the skin's own pixels (from headspace.wms), and
//! what the pointer is over.

use crate::skin::{Bitmap, Skin};

pub const VIEW_W: f32 = 760.0;
pub const VIEW_H: f32 = 394.0;
pub const HEAD_X: f32 = 261.0;
pub const EAR_Y: f32 = 86.0;
pub const EQ_CLOSED: f32 = 207.0;
pub const EQ_OPEN: f32 = 0.0;
pub const PL_CLOSED: f32 = 277.0;
pub const PL_OPEN: f32 = 488.0;
pub const VIS_CLOSED: f32 = 33.0;
pub const VIS_OPEN: f32 = 59.0;
/// The original skin slides its drawers over 120 ms.
pub const SLIDE_SECS: f32 = 0.12;

// Inside the head.
pub const VIS_X: f32 = 30.0;
pub const SCREEN: (f32, f32) = (9.0, 59.0);
pub const WINDOW_BUTTONS: (f32, f32) = (101.0, 4.0);
pub const TRANSPORT: (f32, f32) = (48.0, 31.0);
pub const PAUSE: (f32, f32) = (74.0, 32.0);
pub const EQ_BUTTON: (f32, f32) = (15.0, 214.0);
pub const PL_BUTTON: (f32, f32) = (204.0, 214.0);
pub const SEEK: (f32, f32) = (39.0, 223.0);
pub const SEEK_BORDER: f32 = 9.0;
pub const THEME: (f32, f32) = (101.0, 232.0);

// Inside the equalizer drawer.
pub const EQ_VIEW: (f32, f32) = (84.0, 10.0);
pub const EQ_HANDLE: (f32, f32) = (8.0, 66.0);
pub const EQ_X: (f32, f32) = (72.0, 7.0);
/// Relative to EQ_VIEW.
pub const BALANCE: (f32, f32) = (8.0, 11.0);
pub const VOLUME: (f32, f32) = (89.0, 11.0);
pub const H_SLIDER_W: f32 = 71.0;
pub const BAND0: (f32, f32) = (11.0, 44.0);
pub const BAND_STEP: f32 = 15.0;
pub const BAND_H: f32 = 76.0;
pub const SLIDER_BORDER: f32 = 7.0;
pub const RESET: (f32, f32) = (140.0, 127.0);

// Inside the playlist drawer.
pub const PL_VIEW: (f32, f32) = (13.0, 10.0);
pub const PL_EAR: f32 = 185.0;
pub const PL_HANDLE: (f32, f32) = (61.0, 65.0);
pub const PL_X: (f32, f32) = (4.0, 7.0);
/// Relative to PL_VIEW.
pub const LIST_X: f32 = 10.0;
pub const LIST_W: f32 = 156.0;
pub const HEADER_Y: f32 = 11.0;
pub const HEADER_H: f32 = 13.0;
pub const ROWS_Y: f32 = 25.0;
pub const ROW_H: f32 = 12.0;
pub const ROWS: usize = 9;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Minimize,
    Close,
    Prev,
    Play,
    Pause,
    Stop,
    Next,
    Vis,
    EqButton,
    PlButton,
    Seek,
    Theme,
    VizPrev,
    VizNext,
    VizClose,
    EqHandle,
    EqClose,
    PlHandle,
    PlClose,
    Balance,
    Volume,
    Band(u8),
    EqReset,
    ListHeader,
    /// A visible row slot, counted from the top of the list.
    Row(usize),
    List,
    /// Skin that moves the window.
    Drag,
}

impl Hit {
    /// Whether pressing it then releasing over it does something.
    pub fn is_button(self) -> bool {
        !matches!(
            self,
            Hit::Seek | Hit::Balance | Hit::Volume | Hit::Band(_) | Hit::Row(_) | Hit::List | Hit::Drag
        )
    }
}

/// The positions the hit test needs.
#[derive(Clone, Copy)]
pub struct Geo {
    pub eq_open: bool,
    pub pl_open: bool,
    pub vis_open: bool,
    pub playing: bool,
}

impl Geo {
    pub fn eq_x(&self) -> f32 {
        if self.eq_open { EQ_OPEN } else { EQ_CLOSED }
    }
    pub fn pl_x(&self) -> f32 {
        if self.pl_open { PL_OPEN } else { PL_CLOSED }
    }
    pub fn vis_y(&self) -> f32 {
        if self.vis_open { VIS_OPEN } else { VIS_CLOSED }
    }
}

fn in_rect(x: f32, y: f32, (rx, ry): (f32, f32), w: f32, h: f32) -> bool {
    x >= rx && y >= ry && x < rx + w && y < ry + h
}

fn on(b: &Bitmap, x: f32, y: f32, (ox, oy): (f32, f32)) -> bool {
    b.opaque(x - ox, y - oy)
}

/// Leading edge of a thumb `thumb` long on a track `len` long, for `t` in 0..=1.
pub fn thumb_at(len: f32, thumb: f32, border: f32, t: f32) -> f32 {
    let lo = (border - thumb / 2.0).max(0.0);
    let hi = (len - border - thumb / 2.0).min(len - thumb);
    lo + (hi - lo) * t.clamp(0.0, 1.0)
}

/// The value, 0..=1, for a pointer `pos` along a track.
pub fn value_at(len: f32, thumb: f32, border: f32, pos: f32) -> f32 {
    let lo = (border - thumb / 2.0).max(0.0);
    let hi = (len - border - thumb / 2.0).min(len - thumb);
    ((pos - thumb / 2.0 - lo) / (hi - lo)).clamp(0.0, 1.0)
}

/// What sits at skin point (x, y), topmost first; None where the skin is see-through.
pub fn hit_test(skin: &Skin, g: Geo, x: f32, y: f32) -> Option<Hit> {
    let (hx, hy) = (x - HEAD_X, y);
    if g.playing && on(&skin.pause.normal, hx, hy, PAUSE) {
        return Some(Hit::Pause);
    }
    if let Some(i) = skin.window_buttons.element_at(hx - WINDOW_BUTTONS.0, hy - WINDOW_BUTTONS.1) {
        return Some([Hit::Minimize, Hit::Close][i]);
    }
    if let Some(i) = skin.transport.element_at(hx - TRANSPORT.0, hy - TRANSPORT.1) {
        return Some([Hit::Prev, Hit::Play, Hit::Stop, Hit::Next, Hit::Vis][i]);
    }
    if on(&skin.eq_button.normal, hx, hy, EQ_BUTTON) {
        return Some(Hit::EqButton);
    }
    if on(&skin.pl_button.normal, hx, hy, PL_BUTTON) {
        return Some(Hit::PlButton);
    }
    if in_rect(hx, hy, SEEK, skin.seek_back.w as f32, skin.seek_back.h as f32) {
        return Some(Hit::Seek);
    }
    if on(&skin.theme_button.normal, hx, hy, THEME) {
        return Some(Hit::Theme);
    }
    if skin.head.opaque(hx, hy) {
        return Some(Hit::Drag);
    }

    // The visualization chooser, seen through the screen.
    if g.vis_open {
        let vy = g.vis_y();
        if on(&skin.viz_prev.normal, hx, hy, (VIS_X + 9.0, vy + 3.0)) {
            return Some(Hit::VizPrev);
        }
        if on(&skin.viz_next.normal, hx, hy, (VIS_X + 135.0, vy + 3.0)) {
            return Some(Hit::VizNext);
        }
        if on(&skin.viz_close.normal, hx, hy, (VIS_X + 157.0, vy + 8.0)) {
            return Some(Hit::VizClose);
        }
        if on(&skin.viz_drop, hx, hy, (VIS_X, vy)) {
            return Some(Hit::Drag);
        }
    }
    let (sx, sy) = (hx - SCREEN.0, hy - SCREEN.1);
    if sx >= 0.0 && sy >= 0.0 && (sx as usize) < skin.screen_w && (sy as usize) < skin.screen_h {
        if skin.screen_mask[sy as usize * skin.screen_w + sx as usize] {
            return Some(Hit::Drag);
        }
    }

    // The playlist drawer sits above the equalizer drawer.
    let (px, py) = (x - g.pl_x(), y - EAR_Y);
    if g.pl_open && on(&skin.right_x.normal, px, py, (PL_EAR + PL_X.0, PL_X.1)) {
        return Some(Hit::PlClose);
    }
    if on(&skin.pl_open.normal, px, py, (PL_EAR + PL_HANDLE.0, PL_HANDLE.1)) {
        return Some(Hit::PlHandle);
    }
    if on(&skin.right_ear, px, py, (PL_EAR, 0.0))
        || on(&skin.right_edge, px, py, (0.0, 0.0))
        || on(&skin.right_top, px, py, (13.0, 0.0))
        || on(&skin.right_bottom, px, py, (13.0, 150.0))
    {
        return Some(Hit::Drag);
    }
    if g.pl_open && in_rect(px, py, PL_VIEW, 172.0, 140.0) {
        let (cx, cy) = (px - PL_VIEW.0, py - PL_VIEW.1);
        if in_rect(cx, cy, (LIST_X, HEADER_Y), LIST_W, HEADER_H) {
            return Some(Hit::ListHeader);
        }
        if in_rect(cx, cy, (LIST_X, ROWS_Y), LIST_W, ROW_H * ROWS as f32) {
            return Some(Hit::Row(((cy - ROWS_Y) / ROW_H) as usize));
        }
        return Some(Hit::List);
    }

    let (ex, ey) = (x - g.eq_x(), y - EAR_Y);
    if g.eq_open && on(&skin.left_x.normal, ex, ey, EQ_X) {
        return Some(Hit::EqClose);
    }
    if on(&skin.eq_open.normal, ex, ey, EQ_HANDLE) {
        return Some(Hit::EqHandle);
    }
    if on(&skin.left_ear, ex, ey, (0.0, 0.0))
        || on(&skin.left_top, ex, ey, (84.0, 0.0))
        || on(&skin.left_bottom, ex, ey, (84.0, 150.0))
        || on(&skin.left_edge, ex, ey, (251.0, 0.0))
    {
        return Some(Hit::Drag);
    }
    if g.eq_open && in_rect(ex, ey, EQ_VIEW, 171.0, 140.0) {
        let (cx, cy) = (ex - EQ_VIEW.0, ey - EQ_VIEW.1);
        if in_rect(cx, cy, BALANCE, H_SLIDER_W, 11.0) {
            return Some(Hit::Balance);
        }
        if in_rect(cx, cy, VOLUME, H_SLIDER_W, 11.0) {
            return Some(Hit::Volume);
        }
        for band in 0..10u8 {
            let at = (BAND0.0 + band as f32 * BAND_STEP, BAND0.1);
            if in_rect(cx, cy, at, 11.0, BAND_H) {
                return Some(Hit::Band(band));
            }
        }
        if in_rect(cx, cy, RESET, 26.0, 11.0) {
            return Some(Hit::EqReset);
        }
        return Some(Hit::Drag);
    }
    None
}
