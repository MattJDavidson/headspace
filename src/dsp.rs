//! Equalizer filters and the spectrum analysis behind the visualizations.

use std::f32::consts::PI;

/// Windows Media Player's ten graphic equalizer bands, in Hz.
pub const EQ_FREQS: [f32; 10] = [31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];
/// One octave per band.
const EQ_Q: f32 = 1.414;

/// RBJ peaking biquad in transposed direct form II.
#[derive(Clone, Copy, Default)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
    pub active: bool,
}

impl Biquad {
    /// Sets peaking coefficients, keeping the filter state so gain changes
    /// during playback do not click.
    pub fn set_peaking(&mut self, rate: f32, freq: f32, gain_db: f32) {
        self.active = gain_db.abs() > 0.05 && freq < rate * 0.45;
        if !self.active {
            self.reset();
            return;
        }
        let a = 10f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq / rate;
        let alpha = w0.sin() / (2.0 * EQ_Q);
        let cos = w0.cos();
        let a0 = 1.0 + alpha / a;
        self.b0 = (1.0 + alpha * a) / a0;
        self.b1 = -2.0 * cos / a0;
        self.b2 = (1.0 - alpha * a) / a0;
        self.a1 = -2.0 * cos / a0;
        self.a2 = (1.0 - alpha / a) / a0;
    }

    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    // Each vector contains two successive stereo filters. A one-frame
    // stagger lets every section run concurrently, without reassociating
    // the recurrence. Fill and drain inside the packet so a gain change or
    // seek always sees the exact scalar delay state.
    pub fn stereo<const PAIRS: usize>(bank: &mut [[Self; 2]], frames: &mut [[f32; 2]]) {
        fn block(filters: &mut [Biquad; 2], frames: &mut [[f32; 2]]) {
            for [l, r] in frames {
                *l = filters[0].process(*l);
                *r = filters[1].process(*r);
            }
        }
        assert_eq!(bank.len(), 2 * PAIRS);
        let n = frames.len();
        let lag = bank.len() - 1;
        if n <= lag {
            for pair in bank {
                block(pair, frames);
            }
            return;
        }
        for (i, pair) in bank.iter_mut().enumerate() {
            block(pair, &mut frames[..lag - i]);
        }

        // After priming, the last output of section i is in frame lag-1-i.
        // The last section has no downstream consumer.
        let mut delay = std::array::from_fn::<_, PAIRS, _>(|i| {
            let [l, r] = frames[lag - 1 - 2 * i];
            let [a, b] = frames[lag.saturating_sub(2 + 2 * i)];
            [l, r, a, b]
        });
        let pack = |get: fn(&Self) -> f32| {
            std::array::from_fn::<_, PAIRS, _>(|i| std::array::from_fn::<_, 4, _>(|j| get(&bank[2 * i + j / 2][j % 2])))
        };
        let (b0, b1, b2, a2) = (pack(|f| f.b0), pack(|f| f.b1), pack(|f| f.b2), pack(|f| f.a2));
        let (mut z1, mut z2) = (pack(|f| f.z1), pack(|f| f.z2));

        #[cfg(target_arch = "aarch64")]
        // Each load/store covers exactly one [f32; 4] or one stereo frame.
        // NEON is available on every Apple silicon Mac.
        unsafe {
            use std::arch::aarch64::*;
            let load = |p: [f32; 4]| vld1q_f32(p.as_ptr());
            let (b0, b1, b2, a2) = (b0.map(load), b1.map(load), b2.map(load), a2.map(load));
            let mut u = z1.map(load);
            let mut v = z2.map(load);
            let mut out = delay.map(load);
            for t in lag..n {
                let mut prev = vcombine_f32(vdup_n_f32(0.), vld1_f32(frames[t].as_ptr()));
                for i in 0..PAIRS {
                    let x = vextq_f32::<2>(prev, out[i]);
                    prev = out[i];
                    let y = vaddq_f32(vmulq_f32(b0[i], x), u[i]);
                    // Peaking EQ has b1 == a1.
                    u[i] = vaddq_f32(vsubq_f32(vmulq_f32(b1[i], x), vmulq_f32(b1[i], y)), v[i]);
                    v[i] = vsubq_f32(vmulq_f32(b2[i], x), vmulq_f32(a2[i], y));
                    out[i] = y;
                }
                vst1_f32(frames[t - lag].as_mut_ptr(), vget_high_f32(out[PAIRS - 1]));
            }
            for i in 0..PAIRS {
                vst1q_f32(delay[i].as_mut_ptr(), out[i]);
                vst1q_f32(z1[i].as_mut_ptr(), u[i]);
                vst1q_f32(z2[i].as_mut_ptr(), v[i]);
            }
        }
        #[cfg(not(target_arch = "aarch64"))]
        for t in lag..n {
            let mut prev = frames[t];
            for i in 0..PAIRS {
                let [l, r, a, b] = delay[i];
                let x = [prev[0], prev[1], l, r];
                let y = std::array::from_fn(|j| b0[i][j] * x[j] + z1[i][j]);
                z1[i] = std::array::from_fn(|j| b1[i][j] * x[j] - b1[i][j] * y[j] + z2[i][j]);
                z2[i] = std::array::from_fn(|j| b2[i][j] * x[j] - a2[i][j] * y[j]);
                prev = [a, b];
                delay[i] = y;
            }
            frames[t - lag] = [delay[PAIRS - 1][2], delay[PAIRS - 1][3]];
        }
        for (i, pair) in bank.iter_mut().enumerate() {
            let j = i / 2;
            let k = i % 2 * 2;
            for (ch, f) in pair.iter_mut().enumerate() {
                f.z1 = z1[j][k + ch];
                f.z2 = z2[j][k + ch];
            }
            if i < lag {
                frames[n - 1 - i] = [delay[j][k], delay[j][k + 1]];
            }
            block(pair, &mut frames[n - i..]);
        }
    }
}

/// In-place iterative radix-2 FFT. `re.len()` must be a power of two.
#[cfg(test)]
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    debug_assert!(n.is_power_of_two() && im.len() == n);
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * PI / len as f32;
        let (wr, wi) = (ang.cos(), ang.sin());
        for start in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0f32, 0.0f32);
            for k in 0..len / 2 {
                let (a, b) = (start + k, start + k + len / 2);
                let tr = re[b] * cr - im[b] * ci;
                let ti = re[b] * ci + im[b] * cr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                let next = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = next;
            }
        }
        len <<= 1;
    }
}

pub const FFT_SIZE: usize = 1024;
pub const BINS: usize = 64;
// Dimensions of the stack buffers and radix-2 setup in accelerate.c.
const _: () = assert!(FFT_SIZE == 1024 && BINS == 64);

/// Turns the most recent samples into smoothed log-spaced levels in 0..=1.
pub struct Analyzer {
    window: Vec<f32>,
    window_sum: f32,
    rate: u32,
    bands: [[u16; 2]; BINS],
    pub bins: [f32; BINS],
    pub peaks: [f32; BINS],
    /// The newest samples, oldest first.
    pub wave: Vec<f32>,
    pub bass: f32,
    pub treble: f32,
}

impl Analyzer {
    pub fn new() -> Self {
        let window: Vec<f32> =
            (0..FFT_SIZE).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / (FFT_SIZE - 1) as f32).cos()).collect();
        Self {
            window_sum: window.iter().sum(),
            window,
            rate: 0,
            bands: [[0; 2]; BINS],
            bins: [0.0; BINS],
            peaks: [0.0; BINS],
            wave: vec![0.0; FFT_SIZE],
            bass: 0.0,
            treble: 0.0,
        }
    }

    /// Lets every level fall towards silence.
    pub fn decay(&mut self, dt: f32) {
        for v in self.bins.iter_mut().chain(self.peaks.iter_mut()) {
            *v = (*v - dt * 1.5).max(0.0);
        }
        self.wave.iter_mut().for_each(|s| *s *= 0.5);
        self.bass *= 0.8;
        self.treble *= 0.8;
    }

    pub fn update(&mut self, samples: &[f32], rate: u32, dt: f32) {
        debug_assert_eq!(samples.len(), FFT_SIZE);
        self.wave.copy_from_slice(samples);
        let rate = rate.max(8000);
        if self.rate != rate {
            self.rate = rate;
            let hz_per_bin = rate as f32 / FFT_SIZE as f32;
            let (lo, hi) = (40.0f32, (rate as f32 / 2.0).min(16000.0));
            let edge = |b: usize| lo * (hi / lo).powf(b as f32 / BINS as f32) / hz_per_bin;
            for (b, band) in self.bands.iter_mut().enumerate() {
                let start = edge(b).floor() as u16;
                let end = (edge(b + 1).ceil() as u16).clamp(start + 1, FFT_SIZE as u16 / 2);
                *band = [start, end];
            }
        }
        let mut levels = [0.0f32; BINS];
        unsafe extern "C" {
            fn hs_spectrum(
                samples: *const f32,
                window: *const f32,
                bands: *const [u16; 2],
                scale: f32,
                levels: *mut f32,
            );
        }
        // Both slices are exactly FFT_SIZE long. The half-open band ranges
        // are bounded above by FFT_SIZE/2, and no pointers are retained.
        unsafe {
            hs_spectrum(
                samples.as_ptr(),
                self.window.as_ptr(),
                self.bands.as_ptr(),
                1.0 / self.window_sum,
                levels.as_mut_ptr(),
            );
        }
        for (b, level) in levels.iter_mut().enumerate() {
            let db = 20.0 * *level;
            // Treble carries less energy, so tilt it up to keep the display even.
            let tilt = 9.0 * b as f32 / BINS as f32;
            *level = ((db + tilt + 66.0) / 58.0).clamp(0.0, 1.0);
        }
        for b in 0..BINS {
            let (cur, new) = (self.bins[b], levels[b]);
            self.bins[b] = if new > cur { cur + (new - cur) * 0.7 } else { (cur - dt * 1.4).max(new) };
            self.peaks[b] =
                if self.bins[b] >= self.peaks[b] { self.bins[b] } else { (self.peaks[b] - dt * 0.35).max(0.0) };
        }
        let avg = |r: std::ops::Range<usize>| r.clone().map(|i| levels[i]).sum::<f32>() / r.len() as f32;
        self.bass = self.bass * 0.5 + avg(0..10) * 0.5;
        self.treble = self.treble * 0.5 + avg(40..BINS) * 0.5;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_finds_a_pure_tone() {
        let mut re: Vec<f32> = (0..64).map(|i| (2.0 * PI * 5.0 * i as f32 / 64.0).sin()).collect();
        let mut im = vec![0.0; 64];
        fft(&mut re, &mut im);
        let mags: Vec<f32> = re.iter().zip(&im).map(|(r, i)| (r * r + i * i).sqrt()).collect();
        let peak = mags[..32].iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0;
        assert_eq!(peak, 5);
        assert!((mags[5] - 32.0).abs() < 1e-3);
    }

    #[test]
    fn flat_eq_passes_signal_unchanged_and_boost_raises_its_band() {
        let mut flat = Biquad::default();
        flat.set_peaking(44100.0, 1000.0, 0.0);
        assert!(!flat.active);

        let mut boost = Biquad::default();
        boost.set_peaking(44100.0, 1000.0, 12.0);
        let mut peak = 0.0f32;
        for i in 0..44100 {
            let x = (2.0 * PI * 1000.0 * i as f32 / 44100.0).sin();
            let y = boost.process(x);
            if i > 4410 {
                peak = peak.max(y.abs());
            }
        }
        // +12 dB is roughly 3.98x amplitude.
        assert!((peak - 3.98).abs() < 0.1, "peak {peak}");
    }

    #[test]
    fn accelerated_bands_match_scalar_fft_when_rate_changes() {
        let mut an = Analyzer::new();
        for rate in [8000, 44100, 48000, 96000, 22050] {
            an.bins.fill(0.);
            let mut seed = 42u32;
            let samples: Vec<_> = (0..FFT_SIZE)
                .map(|i| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    0.04 + 0.2 * (seed as i32 as f32 / i32::MAX as f32) + if i % 2 == 0 { 0.3 } else { -0.3 }
                })
                .collect();
            an.update(&samples, rate, 1. / 30.);
            let mut re: Vec<_> = samples.iter().zip(&an.window).map(|(x, w)| x * w).collect();
            let mut im = vec![0.; FFT_SIZE];
            fft(&mut re, &mut im);
            let edge =
                |b: usize| 40. * ((rate as f32 / 2.).min(16000.) / 40.).powf(b as f32 / 64.) / (rate as f32 / 1024.);
            for b in 0..BINS {
                let lo = edge(b).floor() as usize;
                let hi = (edge(b + 1).ceil() as usize).clamp(lo + 1, FFT_SIZE / 2);
                let mag = (lo..hi).map(|i| (re[i] * re[i] + im[i] * im[i]).sqrt()).fold(0f32, f32::max);
                let db = 20. * (mag * 2. / an.window_sum).max(1e-9).log10();
                let expected = ((db + 9. * b as f32 / 64. + 66.) / 58.).clamp(0., 1.) * 0.7;
                assert!((an.bins[b] - expected).abs() < 0.0001, "{rate} Hz band {b}");
            }
        }
    }

    #[test]
    fn analyzer_puts_a_low_tone_in_low_bins() {
        let mut an = Analyzer::new();
        let samples: Vec<f32> = (0..FFT_SIZE).map(|i| 0.5 * (2.0 * PI * 100.0 * i as f32 / 44100.0).sin()).collect();
        an.update(&samples, 44100, 1.0 / 30.0);
        let loudest = an.bins.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0;
        assert!(loudest < 16, "loudest bin {loudest}");
        assert!(an.bass > an.treble);
    }
}
