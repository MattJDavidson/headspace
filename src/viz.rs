//! Visualizations, drawn on the CPU into the head's screen (216×159 pixels).

use crate::dsp::{Analyzer, BINS};
use crate::skin::Bitmap;

pub const PRESETS: [&str; 6] = ["Bars", "Scope", "Spectrogram", "Tunnel", "Album Art", "Off"];
pub const ALBUM_ART: usize = 4;

/// Whether the preset draws frames while music plays.
pub fn animated(preset: usize) -> bool {
    preset < ALBUM_ART
}

// Four interleaved binary16 lanes, manipulated by the native trail kernels.
type Trail = u64;
const SCOPE_LIFE: u8 = 44;
unsafe extern "C" {
    fn hs_scope(pixels: *mut Trail, out: *mut u8, w: i32, h: i32, lines: *const [u16; 2], life: *mut u8, duration: u8);
    fn hs_tunnel(src: *const Trail, dst: *mut Trail, out: *mut u8, w: i32, h: i32, sin: f32, cos: f32, zoom: f32);
    fn hs_sparks(pixels: *mut Trail, out: *mut u8, indices: *const u32, n: i32, color: *const f32);
    fn hs_column(dst: *mut Trail, src: *const Trail, out: *mut u8, color: *const u8);
}

pub struct Viz {
    w: usize,
    h: usize,
    mask: Bitmap,
    // The original black screen has one contiguous visible span per row.
    spans: Vec<std::ops::Range<usize>>,
    column: usize,
    bars: Option<[(usize, usize); 32]>,
    ramp: Vec<[u8; 4]>,
    accum: Vec<Trail>,
    scratch: Vec<Trail>,
    rgba: Vec<u8>,
    /// The current track's artwork, letterboxed to the screen.
    cover: Option<Vec<u8>>,
    // Frames until each group of eight Scope pixels is black.
    life: Vec<u8>,
    t: f32,
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn rgb(hex: u32) -> [f32; 3] {
    [((hex >> 16) & 0xFF) as f32 / 255.0, ((hex >> 8) & 0xFF) as f32 / 255.0, (hex & 0xFF) as f32 / 255.0]
}

/// The skin's greens, dark to bright.
fn ramp(v: f32) -> [f32; 3] {
    const STOPS: [u32; 5] = [0x000000, 0x1E5A00, 0x5CB800, 0xAEFF2B, 0xF6FFD0];
    let v = v.clamp(0.0, 1.0) * (STOPS.len() - 1) as f32;
    let i = (v as usize).min(STOPS.len() - 2);
    lerp3(rgb(STOPS[i]), rgb(STOPS[i + 1]), v - i as f32)
}

fn pixel(c: [f32; 3]) -> [u8; 4] {
    let [r, g, b] = c.map(|v| (v * 255.0) as u8);
    [r, g, b, 255]
}

impl Viz {
    pub fn new(mask: Bitmap) -> Self {
        let (w, h) = (mask.w, mask.h);
        assert_eq!((w, h), (216, 159));
        assert_eq!(mask.pixels.len(), w * h * 4);
        let spans = mask
            .pixels
            .chunks_exact(w * 4)
            .map(|row| {
                let pixels = row.as_chunks::<4>().0;
                let start = pixels.iter().position(|p| p[3] != 0).unwrap();
                let end = pixels.iter().rposition(|p| p[3] != 0).unwrap() + 1;
                assert!(pixels[start..end].iter().all(|p| *p == [0, 0, 0, 255]));
                start..end
            })
            .collect();
        let ramp =
            (0..h).map(|y| pixel(ramp(0.35 + 0.65 * (h - 6).saturating_sub(y) as f32 / (h - 20) as f32))).collect();
        Self {
            w,
            h,
            mask,
            spans,
            column: 0,
            bars: None,
            ramp,
            accum: Vec::new(),
            scratch: Vec::new(),
            rgba: Vec::new(),
            cover: None,
            life: Vec::new(),
            t: 0.0,
        }
    }

    pub fn rgba(&self) -> &[u8] {
        if self.rgba.is_empty() { self.mask.pixels } else { &self.rgba }
    }

    /// A black screen.
    pub fn clear(&mut self) {
        self.life.clear();
        self.accum = Vec::new();
        self.scratch = Vec::new();
        self.bars = None;
        self.column = 0;
        self.rgba = Vec::new();
    }

    pub fn render(&mut self, preset: usize, an: &Analyzer, dt: f32) {
        self.t += dt;
        if preset > ALBUM_ART || (preset == ALBUM_ART && self.cover.is_none()) {
            return self.clear();
        }
        if self.rgba.is_empty() {
            self.rgba.extend_from_slice(self.mask.pixels);
        }
        if preset != 1 {
            self.life.clear();
        }

        if preset != 0 {
            self.bars = None;
        }
        if preset != 3 {
            self.scratch = Vec::new();
        }
        if (1..ALBUM_ART).contains(&preset) {
            if preset == 2 && self.accum.is_empty() {
                // Neither cover art nor bars leave feedback behind.
                self.rgba.copy_from_slice(self.mask.pixels);
            }
            self.accum.resize(self.w * self.h, 0);
            // Restore linear history only when leaving the spectrogram.
            if preset != 2 && self.column != 0 {
                for row in self.accum.chunks_exact_mut(self.w) {
                    row.rotate_left(self.column);
                }
                self.column = 0;
            }
        }
        match preset {
            0 => return self.bars(an),
            1 => self.scope(an),
            2 => return self.spectrogram(an),
            3 => self.tunnel(an),
            ALBUM_ART => {
                if let Some(cover) = &self.cover {
                    self.column = 0;
                    self.accum = Vec::new();
                    self.rgba.copy_from_slice(cover);
                } else {
                    self.clear();
                }
                return;
            }
            _ => return self.clear(),
        }
        self.mask_corners();
    }

    pub fn set_cover(&mut self, cover: Option<Vec<u8>>) {
        self.cover = cover.map(|mut image| {
            assert_eq!(image.len(), self.mask.pixels.len());
            for (out, mask) in image.as_chunks_mut::<4>().0.iter_mut().zip(self.mask.pixels.as_chunks::<4>().0) {
                if mask[3] == 0 {
                    *out = [0; 4];
                } else {
                    out[3] = 255;
                }
            }
            image
        });
    }

    fn mask_corners(&mut self) {
        for (row, span) in self.rgba.chunks_exact_mut(self.w * 4).zip(&self.spans) {
            row[..span.start * 4].fill(0);
            row[span.end * 4..].fill(0);
        }
    }

    fn bars(&mut self, an: &Analyzer) {
        const N: usize = 32;
        let (w, h) = (self.w, self.h);
        let (top, bottom) = (14usize, h - 6);
        let span = (bottom - top) as f32;
        if self.bars.is_none() {
            self.column = 0;
            self.accum = Vec::new();
            self.rgba.copy_from_slice(self.mask.pixels);
            self.bars = Some([(bottom, 0); N]);
        }
        let pixels = self.rgba.as_chunks_mut::<4>().0;
        for (i, state) in self.bars.as_mut().unwrap().iter_mut().enumerate() {
            let v = an.bins[i * 2].max(an.bins[i * 2 + 1]);
            let peak = an.peaks[i * 2].max(an.peaks[i * 2 + 1]);
            let y = bottom - (v * span) as usize;
            let py = if peak < 0.03 { 0 } else { bottom - (peak * span) as usize - 1 };
            let (old, old_peak) = *state;
            if (y, py) == *state {
                continue;
            }
            *state = (y, py);
            let x0 = 8 + i * (w - 16) / N;
            let x1 = 8 + (i + 1) * (w - 16) / N - 1;
            // Only the rows between the old and new heights, plus the two
            // peak markers, can have changed. All lie inside the mask.
            let mut paint = |row: usize, color| pixels[row * w + x0..row * w + x1].fill(color);
            let color = |row: usize| if row >= y { self.ramp[row] } else { [0, 0, 0, 255] };
            for row in old.min(y)..old.max(y) {
                paint(row, color(row));
            }
            if old_peak != 0 {
                paint(old_peak, color(old_peak));
            }
            if py != 0 {
                paint(py, [246, 255, 208, 255]);
            }
        }
    }

    fn scope(&mut self, an: &Analyzer) {
        let (w, h) = (self.w, self.h);
        let mut lines = [[0u16; 2]; 216];
        let peak = an.wave.iter().fold(0.05f32, |m, s| m.max(s.abs()));
        let gain = (0.42 / peak).min(4.0);
        let mid = h as f32 / 2.0;
        let mut last = mid;
        for (x, line) in lines.iter_mut().enumerate() {
            let s = an.wave[x * an.wave.len() / w];
            let y = mid - s * gain * h as f32;
            let (a, b) = if y < last { (y, last) } else { (last, y) };
            *line = [a as u16, b as u16];
            last = y;
        }
        // On entry even the brightest possible half-float from Tunnel
        // fades below 0.3 byte units after 44 steps. Re-lighting a group
        // resets its countdown in hs_scope.
        self.life.resize(w * h / 8, SCOPE_LIFE);
        // 216 column spans, one timer per eight pixels, and two full frames.
        unsafe {
            hs_scope(
                self.accum.as_mut_ptr(),
                self.rgba.as_mut_ptr(),
                w as i32,
                h as i32,
                lines.as_ptr(),
                self.life.as_mut_ptr(),
                SCOPE_LIFE,
            );
        }
    }

    fn spectrogram(&mut self, an: &Analyzer) {
        let (w, h) = (self.w, self.h);
        // Scroll packed pixels only. Keep the trail colors in a ring for the
        // hidden corners and for transitions into Scope or Tunnel.
        let colors = an.bins.map(|v| pixel(ramp(v.powf(1.4))));
        let pixels = self.rgba.as_chunks_mut::<4>().0;
        pixels.copy_within(1.., 0);
        for (y, span) in self.spans.iter().enumerate() {
            let row = y * w;

            if span.start != 0 {
                pixels[row + span.start - 1] = [0; 4];
            }
            let src = (self.column + span.end) % w;
            // Both indices are in this row. At the right edge the input
            // aliases the destination, which hs_column updates first.
            let history = self.accum.as_mut_ptr();
            unsafe {
                hs_column(
                    history.add(row + self.column),
                    history.add(row + src),
                    pixels[row + span.end - 1].as_mut_ptr(),
                    colors[(h - 1 - y) * BINS / h].as_ptr(),
                );
            }
            if span.end != w {
                pixels[row + w - 1] = [0; 4];
            }
        }
        self.column = (self.column + 1) % w;
    }

    fn tunnel(&mut self, an: &Analyzer) {
        self.scratch.resize(self.accum.len(), 0);
        let (w, h) = (self.w as i32, self.h as i32);
        let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
        let zoom = 0.93 - an.bass * 0.05;
        let (sin, cos) = (0.025f32 + an.treble * 0.04).sin_cos();
        // Source and destination are distinct frames, both w * h pixels.
        unsafe {
            hs_tunnel(self.accum.as_ptr(), self.scratch.as_mut_ptr(), self.rgba.as_mut_ptr(), w, h, sin, cos, zoom);
        }
        std::mem::swap(&mut self.accum, &mut self.scratch);
        let hue = self.t * 0.15;
        let color = [0.45 + 0.35 * (hue * 6.3).sin(), 0.85 + 0.15 * (hue * 4.1).sin(), 0.25 + 0.25 * (hue * 5.2).cos()];
        let radius = 10.0 + an.bass * 42.0;
        let n = an.wave.len();
        static CIRCLE: std::sync::LazyLock<[(f32, f32); 240]> = std::sync::LazyLock::new(|| {
            std::array::from_fn(|k| {
                let a = k as f32 / 240.0 * std::f32::consts::TAU;
                (a.cos(), a.sin())
            })
        });
        let mut indices = [0u32; 720];
        let mut count = 0;
        for (k, &(dx, dy)) in CIRCLE.iter().enumerate() {
            let r = radius + an.wave[k * n / 240] * 30.;
            let (x, y) = ((cx + dx * r) as i32, (cy + dy * r) as i32);
            for (ox, oy) in [(0, 0), (1, 0), (0, 1)] {
                let (px, py) = (x.saturating_add(ox), y.saturating_add(oy));
                if (0..w).contains(&px) && (0..h).contains(&py) {
                    indices[count] = (py * w + px) as u32;
                    count += 1;
                }
            }
        }
        // Only the checked in-frame indices above are passed to C.
        unsafe {
            hs_sparks(
                self.accum.as_mut_ptr(),
                self.rgba.as_mut_ptr(),
                indices.as_ptr(),
                count as i32,
                color.map(|c| c * 0.6 * 255.).as_ptr(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skin::Skin;

    #[test]
    fn idle_screen_uses_the_read_only_black_bitmap() {
        let screen = Skin::load().screen;
        assert!(screen.pixels.as_chunks::<4>().0.iter().all(|p| p[..3] == [0; 3]));
        let mut viz = Viz::new(screen);
        assert_eq!(viz.rgba().as_ptr(), screen.pixels.as_ptr());
        viz.render(0, &Analyzer::new(), 0.1);
        let owned = viz.rgba();
        assert_ne!(owned.as_ptr(), screen.pixels.as_ptr());
        viz.clear();
        assert_eq!(viz.rgba.capacity(), 0);
        assert_eq!(viz.rgba().as_ptr(), screen.pixels.as_ptr());
    }

    #[test]
    fn bars_use_only_the_screen_and_release_feedback_buffers() {
        let screen = Skin::load().screen;
        let mut viz = Viz::new(screen);
        let mut an = Analyzer::new();
        an.bins.fill(0.75);
        viz.render(0, &an, 1.0 / 30.0);
        assert!(viz.rgba().as_chunks::<4>().0.iter().any(|p| p[1] > 0));
        assert_eq!(viz.accum.capacity(), 0);
        viz.render(3, &an, 1.0 / 30.0);
        assert_eq!(viz.scratch.len(), screen.w * screen.h);
        viz.render(0, &an, 1.0 / 30.0);
        assert_eq!(viz.scratch.capacity(), 0);
        assert_eq!(viz.accum.capacity(), 0);
    }

    #[test]
    fn scope_preserves_overbright_trails_then_returns_to_black() {
        let screen = Skin::load().screen;
        let mut viz = Viz::new(screen);
        let mut an = Analyzer::new();
        let dot = (15 * screen.w + 72) * 4;
        let ink = rgb(0xAEFF2B);
        let mut expected = [0.0; 3];
        for frame in 0..80 {
            let lit = frame < 8 || frame == 79;
            an.wave.fill(if lit { 0.1 } else { 0. });
            viz.render(1, &an, 1.0 / 30.0);
            for (value, add) in expected.iter_mut().zip(ink) {
                *value = *value * 0.72 + if lit { add } else { 0. };
            }
            let actual = &viz.rgba()[dot..dot + 4];
            for (a, b) in actual.iter().zip(pixel(expected)) {
                assert!(a.abs_diff(b) <= 2, "frame {frame}, expected {b}, got {a}");
            }
            if frame == 78 {
                assert_eq!(actual, [0, 0, 0, 255]);
            }
        }
    }

    #[test]
    fn spectrogram_starts_without_stale_bars_or_cover_pixels() {
        let screen = Skin::load().screen;
        let mut viz = Viz::new(screen);
        viz.set_cover(Some(vec![255; screen.pixels.len()]));
        let mut an = Analyzer::new();
        for preset in [0, ALBUM_ART] {
            an.bins.fill(1.);
            viz.render(preset, &an, 1.0 / 30.0);
            an.bins.fill(0.);
            viz.render(2, &an, 1.0 / 30.0);
            assert!(viz.rgba() == screen.pixels);
        }
    }

    #[test]
    fn all_presets_keep_the_original_screen_mask() {
        let screen = Skin::load().screen;
        let mut viz = Viz::new(screen);
        let an = Analyzer::new();
        viz.set_cover(Some(vec![255; screen.w * screen.h * 4]));
        for preset in 0..PRESETS.len() {
            viz.render(preset, &an, 1.0 / 30.0);
            for (p, mask) in viz.rgba().as_chunks::<4>().0.iter().zip(screen.pixels.as_chunks::<4>().0) {
                assert_eq!(p[3], mask[3]);
                if p[3] == 0 {
                    assert_eq!(*p, [0; 4]);
                } else if preset == ALBUM_ART {
                    assert_eq!(*p, [255; 4]);
                }
            }
        }
    }
}
