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

impl Viz {
    pub fn new(mask: Bitmap) -> Self {
        let (w, h) = (mask.w, mask.h);
        Self { w, h, mask, accum: Vec::new(), scratch: Vec::new(), rgba: Vec::new(), cover: None, t: 0.0 }
    }

    /// The original screen bitmap is already black with transparent corners.
    /// Only animated frames and actual artwork need writable pixels.
    pub fn take_frame(&mut self) -> std::borrow::Cow<'static, [u8]> {
        if self.rgba.is_empty() {
            std::borrow::Cow::Borrowed(self.mask.pixels)
        } else {
            std::borrow::Cow::Owned(std::mem::take(&mut self.rgba))
        }
    }

    pub fn clear(&mut self) {
        self.accum = Vec::new();
        self.scratch = Vec::new();
        self.rgba = Vec::new();
    }

    pub fn render(&mut self, preset: usize, an: &Analyzer, dt: f32) {
        self.t += dt;
        if preset > ALBUM_ART || (preset == ALBUM_ART && self.cover.is_none()) {
            return self.clear();
        }
        self.rgba.clear();
        self.rgba.extend_from_slice(self.mask.pixels);
        if preset != 3 {
            self.scratch = Vec::new();
        }
        if (1..ALBUM_ART).contains(&preset) {
            self.accum.resize(self.w * self.h, [0.0; 3]);
        } else {
            self.accum = Vec::new();
        }
        match preset {
            0 => return self.bars(an),
            1 => self.scope(an),
            2 => self.spectrogram(an),
            3 => self.tunnel(an),
            ALBUM_ART => {
                if let Some(cover) = &self.cover {
                    for (out, src) in self.rgba.as_chunks_mut::<4>().0.iter_mut().zip(cover.as_chunks::<4>().0) {
                        if out[3] != 0 {
                            out[..3].copy_from_slice(&src[..3]);
                        }
                    }
                }
                return;
            }
            _ => return self.clear(),
        }
        self.finish();
    }

    pub fn set_cover(&mut self, cover: Option<Vec<u8>>) {
        self.cover = cover;
    }

    fn set_pixel(&mut self, i: usize, c: [f32; 3]) {
        let o = &mut self.rgba[i * 4..i * 4 + 4];
        if o[3] != 0 {
            o[..3].copy_from_slice(&c.map(|v| (v * 255.0) as u8));
        }
    }

    fn finish(&mut self) {
        for i in 0..self.accum.len() {
            self.set_pixel(i, self.accum[i]);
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
        // The screen's rounded top corners hide its edges, so keep bars off them.
        let (top, bottom) = (14usize, h - 6);
        let span = (bottom - top) as f32;
        for i in 0..N {
            let v = an.bins[i * 2].max(an.bins[i * 2 + 1]);
            let peak = an.peaks[i * 2].max(an.peaks[i * 2 + 1]);
            let x0 = 8 + i * (w - 16) / N;
            let x1 = 8 + (i + 1) * (w - 16) / N - 1;
            let height = (v * span) as usize;
            for y in (bottom - height)..bottom {
                let c = ramp(0.35 + 0.65 * (bottom - y) as f32 / span);
                for x in x0..x1 {
                    self.set_pixel(y * w + x, c);
                }
            }
            if peak < 0.03 {
                continue;
            }
            let py = bottom - ((peak * span) as usize).min(bottom - top);
            for x in x0..x1 {
                self.set_pixel(py.saturating_sub(1) * w + x, rgb(0xF6FFD0));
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
        for y in 0..h {
            self.accum.copy_within(y * w + 1..y * w + w, y * w);
        }
        for y in 0..h {
            let bin = ((h - 1 - y) * BINS / h).min(BINS - 1);
            self.accum[y * w + w - 1] = ramp(an.bins[bin].powf(1.4));
        }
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
    fn idle_screen_uses_the_read_only_black_bitmap() {
        let screen = Skin::load().screen;
        assert!(screen.pixels.as_chunks::<4>().0.iter().all(|p| p[..3] == [0; 3]));
        let mut viz = Viz::new(screen);
        assert_eq!(viz.take_frame().as_ptr(), screen.pixels.as_ptr());
        viz.render(0, &Analyzer::new(), 0.1);
        let owned = viz.take_frame();
        assert_ne!(owned.as_ptr(), screen.pixels.as_ptr());
        assert_eq!(viz.rgba.capacity(), 0);
        viz.clear();
        assert_eq!(viz.take_frame().as_ptr(), screen.pixels.as_ptr());
    }

    #[test]
    fn bars_use_only_the_screen_and_release_feedback_buffers() {
        let screen = Skin::load().screen;
        let mut viz = Viz::new(screen);
        let mut an = Analyzer::new();
        an.bins.fill(0.75);
        viz.render(0, &an, 1.0 / 30.0);
        assert!(viz.take_frame().as_chunks::<4>().0.iter().any(|p| p[1] > 0));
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
            for (p, mask) in viz.take_frame().as_chunks::<4>().0.iter().zip(screen.pixels.as_chunks::<4>().0) {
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
