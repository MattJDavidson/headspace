//! Compose the original bitmaps at their native resolution. Only the small
//! screen changes at 30 Hz. Core Animation moves and scales the finished parts.

use crate::audio::Status;
use crate::layout::{self as l, Hit};
use crate::list::{Mode, Row};
use crate::player::State;
use crate::skin::{Bitmap, Button, Group};
use crate::viz;
use std::borrow::Cow;

#[repr(u32)]
enum Layer {
    Eq,
    Playlist,
    Screen,
    Notice,
    Chooser,
    Head,
    Transport,
    Buttons,
    Seek,
}

unsafe extern "C" {
    fn hs_present(layer: Layer, bytes: *const u8, w: usize, h: usize, x: f32, y: f32, owned: bool);
    fn hs_text_end(context: *mut std::ffi::c_void);
    fn hs_text(
        context: &mut *mut std::ffi::c_void,
        bytes: *mut u8,
        w: usize,
        h: usize,
        text: *const u8,
        len: usize,
        x: f32,
        y: f32,
        width: f32,
        size: f32,
        color: u32,
        alignment: f32,
        shadow: bool,
    );
}

// Static skin data lives for the process lifetime. Each dynamic bitmap is
// transferred to exactly one CGDataProvider, which releases it on last use.
fn present(layer: Layer, pixels: Cow<'static, [u8]>, w: usize, h: usize, x: f32, y: f32) {
    assert_eq!(pixels.len(), w * h * 4);
    let (bytes, owned) = match pixels {
        Cow::Borrowed(slice) => (slice.as_ptr(), false),
        Cow::Owned(vec) => (Box::into_raw(vec.into_boxed_slice()) as *const u8, true),
    };
    unsafe { hs_present(layer, bytes, w, h, x, y, owned) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn hs_free_pixels(_: *mut std::ffi::c_void, bytes: *const u8, len: usize) {
    // The provider passes the original boxed slice's pointer and byte count.
    unsafe { drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(bytes.cast_mut(), len))) };
}

struct Canvas {
    context: *mut std::ffi::c_void,
    pixels: Vec<u8>,
    w: usize,
    h: usize,
    shadow: bool,
}

impl Drop for Canvas {
    fn drop(&mut self) {
        if !self.context.is_null() {
            // The backing Vec remains live and never changes capacity.
            unsafe { hs_text_end(self.context) }
        }
    }
}

impl Canvas {
    fn new(w: usize, h: usize) -> Self {
        Self { context: std::ptr::null_mut(), pixels: vec![0; w * h * 4], w, h, shadow: false }
    }

    fn present(mut self, layer: Layer, x: f32, y: f32) {
        let (w, h) = (self.w, self.h);
        let pixels = std::mem::take(&mut self.pixels);
        drop(self); // Release any bitmap context before transferring its backing store.
        present(layer, Cow::Owned(pixels), w, h, x, y);
    }

    fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, color: u32) {
        let [_, r, g, b] = color.to_be_bytes();
        for row in self.pixels.chunks_exact_mut(self.w * 4).skip(y.round() as usize).take(h.round() as usize) {
            for pixel in row.as_chunks_mut::<4>().0.iter_mut().skip(x.round() as usize).take(w.round() as usize) {
                pixel.copy_from_slice(&[r, g, b, 255]);
            }
        }
    }

    fn bitmap(&mut self, b: Bitmap, x: f32, y: f32) {
        self.tile(b, x, y, b.w, b.h);
    }

    fn tile(&mut self, b: Bitmap, x: f32, y: f32, w: usize, h: usize) {
        let (x, y) = (x.round() as usize, y.round() as usize);
        let width = w.min(self.w.saturating_sub(x));
        if width == 0 {
            return;
        }
        let source = b.pixels.as_chunks::<4>().0;
        for (dy, row) in self.pixels.as_chunks_mut::<4>().0.chunks_exact_mut(self.w).skip(y).take(h).enumerate() {
            let start = (dy % b.h) * b.w;
            let src = &source[start..start + b.w];
            for tile in row[x..x + width].chunks_mut(b.w) {
                for (out, pixel) in tile.iter_mut().zip(src) {
                    if pixel[3] != 0 {
                        *out = *pixel;
                    }
                }
            }
        }
    }

    fn label(&mut self, text: &str, (x, y): (f32, f32), width: f32, size: f32, color: u32, align: f32) {
        // Core Text draws synchronously into our tightly packed RGBA buffer.
        unsafe {
            hs_text(
                &mut self.context,
                self.pixels.as_mut_ptr(),
                self.w,
                self.h,
                text.as_ptr(),
                text.len(),
                x,
                y,
                width,
                size,
                color,
                align,
                self.shadow,
            );
        }
    }

    fn button(&mut self, s: &State, b: &Button, hit: Hit, (x, y): (f32, f32)) {
        let image = match state_of(s, hit) {
            Some(1) => b.down,
            Some(_) => b.hover,
            None => b.normal,
        };
        self.bitmap(image, x, y);
    }

    fn group(&mut self, s: &State, group: &Group, hits: &[Hit], disabled: &[bool], (x, y): (f32, f32)) {
        self.bitmap(group.base, x, y);
        for (i, &hit) in hits.iter().enumerate() {
            let state = if disabled[i] { Some(2) } else { state_of(s, hit) };
            let Some(state) = state else { continue };
            let img = group.states[state];
            for (n, map) in group.map.pixels.as_chunks::<4>().0.iter().enumerate() {
                if map[..3] == group.colors[i] {
                    let at = ((y as usize + n / img.w) * self.w + x as usize + n % img.w) * 4;
                    self.pixels[at..at + 3].copy_from_slice(&img.pixels[n * 4..n * 4 + 3]);
                    self.pixels[at + 3] = 255;
                }
            }
        }
    }
}

fn state_of(s: &State, hit: Hit) -> Option<usize> {
    match (s.pressed == Some(hit), s.hover == Some(hit)) {
        (true, true) => Some(1),
        (true, false) => Some(0),
        (false, true) if s.pressed.is_none() => Some(0),
        _ => None,
    }
}

const NOTICE_H: usize = 36;

// Cache the inputs to each independently composited layer. AppKit keeps
// the finished image, so we don't need to retain a second set of canvases.
type ButtonStates<const N: usize> = [Option<usize>; N];

#[derive(PartialEq)]
struct PlaylistInputs {
    visible: bool,
    open: bool,
    revision: u64,
    scroll: usize,
    selection: Option<usize>,
    current: Option<usize>,
    progress: Option<usize>,
    handles: ButtonStates<2>,
    hover: Option<Hit>,
}

#[derive(PartialEq)]
struct EqInputs {
    visible: bool,
    open: bool,
    bands: [f32; 10],
    volume: f32,
    balance: f32,
    handles: ButtonStates<2>,
    reset_hover: bool,
}

pub struct Painted {
    eq: EqInputs,
    playlist: PlaylistInputs,
    transport: (Status, bool, ButtonStates<8>),
    buttons: ButtonStates<3>,
    chooser: (usize, bool, ButtonStates<3>),
    seek: (Option<f32>, Option<usize>),
    notice: Option<crate::player::Notice>,
}

impl Painted {
    fn snapshot(s: &State) -> Self {
        use Hit::*;
        let state = |hit| state_of(s, hit);
        Self {
            eq: EqInputs {
                visible: s.show_eq(),
                open: s.cfg.eq_open,
                bands: s.cfg.eq,
                volume: s.cfg.volume,
                balance: s.cfg.balance,
                handles: [EqHandle, EqClose].map(state),
                reset_hover: s.hover == Some(EqReset),
            },
            playlist: PlaylistInputs {
                visible: s.show_playlist(),
                open: s.cfg.pl_open,
                revision: s.list.revision,
                scroll: s.list.scroll,
                selection: s.list.selected,
                current: s.current_index(),
                progress: s.scanning,
                handles: [PlHandle, PlClose].map(state),
                hover: s.hover.filter(|h| matches!(h, ListHeader | Row(_))),
            },
            transport: (
                s.engine.status,
                s.library.is_empty() && s.queue.is_empty(),
                [Minimize, Close, Prev, Play, Stop, Next, Vis, Pause].map(state),
            ),
            buttons: [EqButton, PlButton, Theme].map(state),
            chooser: (s.cfg.viz, s.vis_open, [VizPrev, VizNext, VizClose].map(state)),
            seek: (seek_offset(s), state(Seek)),
            notice: s.notice.clone(),
        }
    }
}

pub fn draw(s: &mut State, changed: bool) {
    let skin = &s.skin;
    if s.screen_dirty {
        let b = skin.screen;
        // Screen frames are reused by incremental renderers. The host copies
        // them into a surface or immutable fallback before returning.
        let pixels = s.viz.rgba();
        assert_eq!(pixels.len(), b.w * b.h * 4);
        unsafe { hs_present(Layer::Screen, pixels.as_ptr(), b.w, b.h, l::HEAD_X + l::SCREEN.0, l::SCREEN.1, false) };
        s.screen_dirty = false;
    }
    if !changed {
        if s.seek_dirty {
            seek(s).present(Layer::Seek, l::HEAD_X + l::SEEK.0, l::SEEK.1);
            s.seek_dirty = false;
        }
        return;
    }
    let next = Painted::snapshot(s);
    let prev = s.painted.as_ref();
    if s.seek_dirty || prev.is_none_or(|p| p.seek != next.seek) {
        seek(s).present(Layer::Seek, l::HEAD_X + l::SEEK.0, l::SEEK.1);
        s.seek_dirty = false;
    }
    let g = s.geo();
    if prev.is_none_or(|p| p.eq != next.eq) {
        eq(s, s.show_eq()).present(Layer::Eq, g.eq_x(), l::EAR_Y);
    }
    if prev.is_none_or(|p| p.playlist != next.playlist) {
        let show = s.show_playlist();
        let ear = if show { l::PL_EAR } else { 0.0 };
        playlist(s, show).present(Layer::Playlist, g.pl_x() + l::PL_EAR - ear, l::EAR_Y);
    }
    if prev.is_none() {
        // The immutable head pixels live for the process lifetime.
        present(Layer::Head, Cow::Borrowed(skin.head.pixels), skin.head.w, skin.head.h, l::HEAD_X, 0.0);
    }
    if prev.is_none_or(|p| p.transport != next.transport) {
        transport(s);
    }
    if prev.is_none_or(|p| p.buttons != next.buttons) {
        buttons(s);
    }
    if prev.is_none_or(|p| p.chooser != next.chooser) {
        chooser(s);
    }
    if prev.is_none_or(|p| p.notice != next.notice) {
        notice(s);
    }
    s.painted = Some(next);
}

fn chooser(s: &State) {
    let skin = &s.skin;
    let mut drop = Canvas::new(skin.viz_drop.w, skin.viz_drop.h);
    drop.bitmap(skin.viz_drop, 0.0, 0.0);
    drop.button(s, &skin.viz_prev, Hit::VizPrev, (9.0, 3.0));
    drop.button(s, &skin.viz_next, Hit::VizNext, (135.0, 3.0));
    drop.button(s, &skin.viz_close, Hit::VizClose, (157.0, 8.0));
    drop.label(viz::PRESETS[s.cfg.viz.min(viz::PRESETS.len() - 1)], (30.0, 6.0), 105.0, 9.0, 0x0B2A00, 0.5);
    drop.present(Layer::Chooser, l::HEAD_X + l::VIS_X, s.geo().vis_y());
}

fn notice(s: &State) {
    let skin = &s.skin;

    if let Some(n) = &s.notice {
        let mut notice = Canvas::new(skin.screen.w, NOTICE_H);
        notice.shadow = true;
        let w = skin.screen.w as f32 - 28.0;
        notice.label(&n.title, (14.0, 3.0), w, 10.5, 0xC8FF5A, 0.5);
        notice.label(&n.detail, (14.0, 19.0), w, 8.5, 0x77CE07, 0.5);
        notice.present(Layer::Notice, l::HEAD_X + l::SCREEN.0, l::SCREEN.1 + 101.0);
    } else {
        unsafe { hs_present(Layer::Notice, std::ptr::null(), 0, 0, 0.0, 0.0, false) }
    }
}

fn transport(s: &State) {
    let b = &s.skin;
    let mut c = Canvas::new(b.head.w, 56);
    let status = s.engine.status;
    let empty = s.library.is_empty() && s.queue.is_empty();

    c.group(s, &b.window_buttons, &[Hit::Minimize, Hit::Close], &[false, false], l::WINDOW_BUTTONS);
    c.group(
        s,
        &b.transport,
        &[Hit::Prev, Hit::Play, Hit::Stop, Hit::Next, Hit::Vis],
        &[empty, empty, status == Status::Stopped, empty, false],
        l::TRANSPORT,
    );
    if status == Status::Playing {
        c.button(s, &b.pause, Hit::Pause, l::PAUSE);
    }
    c.present(Layer::Transport, l::HEAD_X, 0.0);
}

fn buttons(s: &State) {
    let b = &s.skin;
    let top = l::EQ_BUTTON.1;
    let local = |(x, y)| (x, y - top);
    let mut c = Canvas::new(b.head.w, 50);
    c.button(s, &b.eq_button, Hit::EqButton, local(l::EQ_BUTTON));
    c.button(s, &b.pl_button, Hit::PlButton, local(l::PL_BUTTON));
    c.button(s, &b.theme_button, Hit::Theme, local(l::THEME));
    c.present(Layer::Buttons, l::HEAD_X, top);
}

fn seek_offset(s: &State) -> Option<f32> {
    s.current?;
    let b = &s.skin;
    let t = s.seek_preview.unwrap_or_else(|| s.progress());
    Some(l::thumb_at(b.seek_back.w as f32, b.seek_thumb.normal.w as f32, l::SEEK_BORDER, t))
}

fn seek(s: &State) -> Canvas {
    let b = &s.skin;
    let mut c = Canvas::new(b.seek_back.w, b.seek_back.h);
    let (x, y) = (0.0, 0.0);
    c.bitmap(b.seek_back, x, y);
    if let Some(offset) = seek_offset(s) {
        let thumb = b.seek_thumb.normal.w as f32;

        c.tile(b.seek_fore, x, y, (offset + thumb / 2.0).round() as usize, b.seek_fore.h);
        c.button(s, &b.seek_thumb, Hit::Seek, (x + offset, y));
    }
    c
}

fn drawer(s: &State, width: usize, x: f32, y: f32, right: f32) -> Canvas {
    let b = &s.skin;
    let mut c = Canvas::new(width, 170);
    c.fill(x, y, right + 5.0, 140.0, 0x285F03);
    c.bitmap(b.drawer_left, x, y);
    c.bitmap(b.drawer_top, x + 10.0, y);
    c.bitmap(b.drawer_bottom, x + 10.0, y + 137.0);
    c.bitmap(b.drawer_right, x + right, y);
    c
}

fn eq(s: &State, show: bool) -> Canvas {
    let b = &s.skin;
    let mut c = if show { eq_panel(s) } else { Canvas::new(b.left_ear.w, b.left_ear.h) };
    c.bitmap(b.left_ear, 0.0, 0.0);
    c.button(s, if s.cfg.eq_open { &b.eq_close } else { &b.eq_open }, Hit::EqHandle, l::EQ_HANDLE);
    if s.cfg.eq_open {
        c.button(s, &b.left_x, Hit::EqClose, l::EQ_X);
    }
    c
}

fn eq_panel(s: &State) -> Canvas {
    let b = &s.skin;
    let (x, y) = l::EQ_VIEW;
    let mut c = drawer(s, 269, x, y, 166.0);
    for ((left, top), value) in [(l::BALANCE, (s.cfg.balance + 100.0) / 200.0), (l::VOLUME, s.cfg.volume / 100.0)] {
        let thumb = l::thumb_at(l::H_SLIDER_W, b.h_thumb.w as f32, l::SLIDER_BORDER, value);
        c.tile(b.h_track, x + left, y + top, l::H_SLIDER_W as usize, b.h_track.h);
        c.bitmap(b.h_thumb, x + left + thumb, y + top);
    }
    c.label("Balance", (x + 25.0, y + 22.0), 60.0, 8.0, 0x77CE07, 0.0);
    c.label("Volume", (x + l::VOLUME.0 + 19.0, y + 22.0), 60.0, 8.0, 0x77CE07, 0.0);
    for (i, gain) in s.cfg.eq.iter().enumerate() {
        let left = x + l::BAND0.0 + i as f32 * l::BAND_STEP;
        let thumb = l::thumb_at(l::BAND_H, b.v_thumb.h as f32, l::SLIDER_BORDER, 1.0 - (gain + 14.0) / 28.0);
        c.tile(b.v_track, left, y + l::BAND0.1, b.v_track.w, l::BAND_H as usize);
        c.bitmap(b.v_thumb, left, y + l::BAND0.1 + thumb);
    }
    let reset = if s.hover == Some(Hit::EqReset) { 0xFFFFFF } else { 0xDDDDDD };
    c.label("reset", (x + l::RESET.0, y + l::RESET.1), 30.0, 8.0, reset, 0.0);
    c.bitmap(b.left_top, 84.0, 0.0);
    c.bitmap(b.left_bottom, 84.0, 150.0);
    c.bitmap(b.left_edge, 251.0, 0.0);
    c
}

fn playlist(s: &State, show: bool) -> Canvas {
    let b = &s.skin;
    let ear = if show { l::PL_EAR } else { 0.0 };
    let mut c = if show { playlist_panel(s) } else { Canvas::new(b.right_ear.w, b.right_ear.h) };
    c.bitmap(b.right_ear, ear, 0.0);
    c.button(
        s,
        if s.cfg.pl_open { &b.pl_close } else { &b.pl_open },
        Hit::PlHandle,
        (ear + l::PL_HANDLE.0, l::PL_HANDLE.1),
    );
    if s.cfg.pl_open {
        c.button(s, &b.right_x, Hit::PlClose, (ear + l::PL_X.0, l::PL_X.1));
    }
    c
}

fn playlist_panel(s: &State) -> Canvas {
    let b = &s.skin;
    let (x, y) = l::PL_VIEW;
    let mut c = drawer(s, 272, x, y, 167.0);
    let list = &s.list;
    let left = x + l::LIST_X;
    let header = if s.hover == Some(Hit::ListHeader) { 0x3E7A0A } else { 0x1D4602 };
    c.fill(left, y + l::HEADER_Y, l::LIST_W, l::HEADER_H, header);
    c.label(&format!("{} ▾", list.title()), (left + 3.0, y + l::HEADER_Y + 1.0), l::LIST_W - 6.0, 8.5, 0xFFFFFF, 0.0);
    for (slot, row) in list.rows.iter().skip(list.scroll).take(l::ROWS).enumerate() {
        let top = y + l::ROWS_Y + slot as f32 * l::ROW_H;
        let selected = list.selected == Some(list.scroll + slot);
        if selected || s.hover == Some(Hit::Row(slot)) {
            c.fill(left, top, l::LIST_W, l::ROW_H, if selected { 0x4F9A12 } else { 0x336F06 });
        }
        let current = matches!(*row, Row::Track(i) if Some(i)==s.current_index());
        let color = if current { 0xD8FF7A } else { 0xFFFFFF };
        let (text, right) = row.labels(&s.library);
        let width = if right.len() >= 7 { 42.0 } else { 30.0 };
        c.label(&text, (left + 3.0, top + 1.0), l::LIST_W - width - 8.0, 8.5, color, 0.0);
        c.label(&right, (left + l::LIST_W - width - 3.0, top + 1.0), width, 8.0, 0xBEE29A, 1.0);
    }
    if list.rows.is_empty() {
        let msg = match (s.scanning, &list.mode) {
            (Some(n), _) => format!("Scanning… {n}"),
            (None, Mode::Queue) => "Nothing queued".to_owned(),
            (None, _) if !list.search.is_empty() => "No matches".to_owned(),
            (None, _) => "No tracks".to_owned(),
        };
        c.label(&msg, (left, y + l::ROWS_Y + 40.0), l::LIST_W, 8.5, 0xBEE29A, 0.5);
    } else if list.rows.len() > l::ROWS {
        let track = l::ROW_H * l::ROWS as f32;
        let h = (track * l::ROWS as f32 / list.rows.len() as f32).max(6.0);
        let top = (track - h) * list.scroll as f32 / (list.rows.len() - l::ROWS) as f32;
        c.fill(left + l::LIST_W - 2.0, y + l::ROWS_Y + top, 2.0, h, 0x77CE07);
    }
    c.bitmap(b.right_edge, 0.0, 0.0);
    c.bitmap(b.right_top, 13.0, 0.0);
    c.bitmap(b.right_bottom, 13.0, 150.0);
    c
}
