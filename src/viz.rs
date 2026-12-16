//! Visualizations, drawn on the CPU into the head's screen (216×159 pixels).

use crate::dsp::{Analyzer, BINS};
use crate::skin::Bitmap;

pub const PRESETS: [&str; 6] = ["Bars", "Scope", "Spectrogram", "Tunnel", "Album Art", "Off"];
pub const ALBUM_ART: usize = 4;

/// Whether the preset draws frames while music plays.
pub fn animated(preset: usize) -> bool {
    preset < ALBUM_ART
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
    /// Linear-ish RGB, 0..=1, kept between frames for trails and feedback.
    accum: Vec<[f32; 3]>,
    scratch: Vec<[f32; 3]>,
    rgba: Vec<u8>,
    /// The current track's artwork, letterboxed to the screen.
    cover: Option<Vec<u8>>,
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
            rgba: mask.pixels.to_vec(),
            cover: None,
            t: 0.0,
        }
    }

    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// A black screen.
    pub fn clear(&mut self) {
        self.accum = Vec::new();
        self.scratch = Vec::new();
        self.bars = None;
        self.column = 0;
        self.rgba.copy_from_slice(self.mask.pixels);
    }

    pub fn render(&mut self, preset: usize, an: &Analyzer, dt: f32) {
        self.t += dt;
        if preset != 0 {
            self.bars = None;
        }
        if preset != 3 {
            self.scratch = Vec::new();
        }
        if (1..ALBUM_ART).contains(&preset) {
            self.accum.resize(self.w * self.h, [0.0; 3]);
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
        self.finish();
    }

    pub fn set_cover(&mut self, cover: Option<Vec<u8>>) {
        self.cover = cover.map(|mut image| {
            assert_eq!(image.len(), self.rgba.len());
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

    fn finish(&mut self) {
        #[cfg(not(target_arch = "aarch64"))]
        let start = 0;
        #[cfg(target_arch = "aarch64")]
        let start = {
            unsafe extern "C" {
                fn hs_pack(src: *const [f32; 3], dst: *mut u8, groups: usize);
            }
            let groups = self.accum.len() / 8;
            // Each group reads 8 RGB triples and writes 8 RGBA pixels.
            assert_eq!(self.rgba.len(), self.accum.len() * 4);
            unsafe {
                hs_pack(self.accum.as_ptr(), self.rgba.as_mut_ptr(), groups);
            }
            groups * 8
        };
        for (out, &c) in self.rgba[start * 4..].as_chunks_mut::<4>().0.iter_mut().zip(&self.accum[start..]) {
            *out = pixel(c);
        }
        for (row, span) in self.rgba.chunks_exact_mut(self.w * 4).zip(&self.spans) {
            row[..span.start * 4].fill(0);
            row[span.end * 4..].fill(0);
        }
    }

    fn plot(&mut self, x: i32, y: i32, c: [f32; 3]) {
        if x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h {
            let p = &mut self.accum[y as usize * self.w + x as usize];
            p[0] += c[0];
            p[1] += c[1];
            p[2] += c[2];
        }
    }

    fn bars(&mut self, an: &Analyzer) {
        const N: usize = 32;
        let (w, h) = (self.w, self.h);
        let (top, bottom) = (14usize, h - 6);
        let span = (bottom - top) as f32;
        if self.bars.is_none() {
            self.clear();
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
        self.accum.iter_mut().for_each(|p| *p = [p[0] * 0.72, p[1] * 0.72, p[2] * 0.72]);
        let peak = an.wave.iter().fold(0.05f32, |m, s| m.max(s.abs()));
        let gain = (0.42 / peak).min(4.0);
        let mid = h as f32 / 2.0;
        let mut last = mid;
        let c = rgb(0xAEFF2B);
        for x in 0..w {
            let s = an.wave[x * an.wave.len() / w];
            let y = mid - s * gain * h as f32;
            let (a, b) = if y < last { (y, last) } else { (last, y) };
            for yy in a as i32..=b as i32 {
                self.plot(x as i32, yy, c);
                self.plot(x as i32, yy + 1, [c[0] * 0.3, c[1] * 0.3, c[2] * 0.3]);
            }
            last = y;
        }
    }

    fn spectrogram(&mut self, an: &Analyzer) {
        let (w, h) = (self.w, self.h);
        // Scroll packed pixels only. Keep full precision in a ring for the
        // hidden corners and for transitions into Scope or Tunnel.
        let colors = an.bins.map(|v| ramp(v.powf(1.4)));
        let pixels = self.rgba.as_chunks_mut::<4>().0;
        pixels.copy_within(1.., 0);
        for (y, span) in self.spans.iter().enumerate() {
            let row = y * w;
            self.accum[row + self.column] = colors[(h - 1 - y) * BINS / h];
            if span.start != 0 {
                pixels[row + span.start - 1] = [0; 4];
            }
            let src = (self.column + span.end) % w;
            pixels[row + span.end - 1] = pixel(self.accum[row + src]);
            if span.end != w {
                pixels[row + w - 1] = [0; 4];
            }
        }
        self.column = (self.column + 1) % w;
    }

    fn tunnel(&mut self, an: &Analyzer) {
        self.scratch.resize(self.accum.len(), [0.0; 3]);
        let (w, h) = (self.w as i32, self.h as i32);
        let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
        let zoom = 0.93 - an.bass * 0.05;
        let (sin, cos) = (0.025f32 + an.treble * 0.04).sin_cos();
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = (x as f32 - cx, y as f32 - cy);
                let sx = (cx + (dx * cos - dy * sin) * zoom) as i32;
                let sy = (cy + (dx * sin + dy * cos) * zoom) as i32;
                let src =
                    if sx >= 0 && sy >= 0 && sx < w && sy < h { self.accum[(sy * w + sx) as usize] } else { [0.0; 3] };
                self.scratch[(y * w + x) as usize] = [src[0] * 0.9, src[1] * 0.9, src[2] * 0.9];
            }
        }
        std::mem::swap(&mut self.accum, &mut self.scratch);
        let hue = self.t * 0.15;
        let color = [0.45 + 0.35 * (hue * 6.3).sin(), 0.85 + 0.15 * (hue * 4.1).sin(), 0.25 + 0.25 * (hue * 5.2).cos()];
        let radius = 10.0 + an.bass * 42.0;
        let n = an.wave.len();
        for k in 0..240 {
            let a = k as f32 / 240.0 * std::f32::consts::TAU;
            let r = radius + an.wave[k * n / 240] * 30.0;
            let (x, y) = ((cx + a.cos() * r) as i32, (cy + a.sin() * r) as i32);
            for (ox, oy) in [(0, 0), (1, 0), (0, 1)] {
                self.plot(x + ox, y + oy, [color[0] * 0.6, color[1] * 0.6, color[2] * 0.6]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skin::Skin;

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
