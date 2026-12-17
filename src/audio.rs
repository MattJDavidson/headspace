//! Symphonia decodes one packet at a time. The decoder applies EQ and balance
//! before queuing PCM in the default Core Audio output unit's ring.

use crate::dsp::{Biquad, EQ_FREQS, FFT_SIZE};
use rune_core::Waker;
use std::ffi::c_void;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use symphonia::core::audio::{AudioBuffer, AudioBufferRef, Signal, SignalSpec};
use symphonia::core::codecs::{CODEC_TYPE_NULL, CODEC_TYPE_PCM_S16LE, DecoderOptions};
use symphonia::core::conv::IntoSample;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, FormatReader, Packet, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::sample::Sample;
use symphonia::core::units::Time;

type Handle = *mut c_void;

unsafe extern "C" {
    fn hs_output(rate: u32, channels: u32, history: u32) -> Handle;
    fn hs_close(out: Handle);
    fn hs_flush(out: Handle) -> i32;
    fn hs_play(out: Handle, playing: bool) -> i32;
    fn hs_volume(out: Handle, volume: f32);
    fn hs_heard(out: Handle) -> u64;
    fn hs_samples(out: Handle, mono: *mut f32, count: usize);
    fn hs_push(out: Handle, samples: *const f32, frames: u32) -> u32;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Stopped,
    Playing,
    Paused,
}

pub enum Event {
    /// The current track played to its end.
    Ended,
    Error(String),
}

struct Output {
    handle: Handle,
    rate: u32,
    channels: usize,
    base: f64,
    written: u64,
}

// The callback only sees the stable C allocation. Shared.output serializes
// the producer, history reads and all control operations, including disposal.
unsafe impl Send for Output {}

impl Drop for Output {
    fn drop(&mut self) {
        unsafe { hs_close(self.handle) }
    }
}

impl Output {
    fn heard(&self) -> u64 {
        unsafe { hs_heard(self.handle) }
    }

    fn push(&mut self, pending: &[f32]) -> usize {
        let frames = (pending.len() / self.channels).min(u32::MAX as usize);
        // The ring copies at most this many complete frames synchronously.
        let taken = unsafe { hs_push(self.handle, pending.as_ptr(), frames as u32) };
        self.written += u64::from(taken);
        taken as usize * self.channels
    }
}

struct Shared {
    eq: [AtomicU32; 10],
    eq_rev: AtomicU32,
    balance: AtomicU32,
    output: Mutex<Option<Output>>,
    paused: AtomicBool,
    volume: AtomicU32,
    waker: Mutex<Option<Waker>>,
}

impl Shared {
    fn wake(&self) {
        if let Some(w) = self.waker.lock().unwrap().as_ref() {
            w();
        }
    }
}

struct Worker {
    path: PathBuf,
    stop: AtomicBool,
    // Keep the latest destination visible to the UI until the decoder has
    // reset the output clock. Rapid skips can replace a seek still in flight.
    seek: Mutex<Option<f64>>,
    event: Mutex<Option<Event>>,
    ready: Condvar,
}

impl Worker {
    fn wake(&self) {
        // Synchronize with the predicate check even for atomic flags.
        let _pending = self.seek.lock().unwrap();
        self.ready.notify_one();
    }

    fn wait(&self, paused: &AtomicBool, drained: bool) {
        let pending = self.seek.lock().unwrap();
        if pending.is_some() || self.stop.load(Relaxed) {
            return;
        }
        if drained || paused.load(Relaxed) {
            drop(self.ready.wait(pending).unwrap());
        } else {
            // The render callback never signals or locks. Once full,
            // sleep through most of the queue, leaving 65 ms for scheduling
            // jitter and decoding. Seek, resume and stop interrupt the wait.
            drop(self.ready.wait_timeout(pending, Duration::from_millis(55)).unwrap());
        }
    }
}

pub struct Engine {
    shared: Arc<Shared>,
    worker: Option<Arc<Worker>>,
    generation: u64,
    pub status: Status,
}

impl Engine {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Shared {
                eq: Default::default(),
                eq_rev: AtomicU32::new(0),
                balance: AtomicU32::new(0f32.to_bits()),
                output: Mutex::new(None),
                paused: AtomicBool::new(false),
                volume: AtomicU32::new(0.8f32.to_bits()),
                waker: Mutex::new(None),
            }),
            worker: None,
            generation: 0,
            status: Status::Stopped,
        }
    }

    pub fn set_waker(&self, waker: Waker) {
        *self.shared.waker.lock().unwrap() = Some(waker);
    }

    fn halt_worker(&mut self) {
        if let Some(w) = self.worker.take() {
            w.stop.store(true, Relaxed);
            w.wake();
        }
    }

    /// Plays `path` from `start` seconds, replacing what was playing.
    pub fn open(&mut self, path: &Path, start: f64) {
        self.halt_worker();
        // Silence the previous track immediately. Reuse its unit and PCM
        // allocation if the first decoded packet has the same format.
        let mut guard = self.shared.output.lock().unwrap();
        if let Some(out) = guard.as_mut() {
            if unsafe { hs_flush(out.handle) } != 0 {
                *guard = None;
            } else {
                out.written = 0;
            }
        }
        drop(guard);
        self.shared.paused.store(false, Relaxed);
        self.generation += 1;
        let worker = Arc::new(Worker {
            path: path.to_owned(),
            stop: AtomicBool::new(false),
            seek: Mutex::new(Some(start)),
            event: Mutex::new(None),
            ready: Condvar::new(),
        });
        let job = Job { shared: self.shared.clone(), worker: worker.clone() };
        std::thread::Builder::new()
            .name("headspace-decode".into())
            .spawn(move || job.run())
            .expect("spawn decoder thread");
        self.worker = Some(worker);
        self.status = Status::Playing;
    }

    pub fn path(&self) -> Option<&Path> {
        self.worker.as_ref().map(|w| w.path.as_path())
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn set_playing(&self, playing: bool) {
        if let Some(out) = self.shared.output.lock().unwrap().as_ref()
            && unsafe { hs_play(out.handle, playing) } != 0
        {
            if let Some(worker) = &self.worker {
                *worker.event.lock().unwrap() = Some(Event::Error("Audio output unavailable".into()));
            }
            self.shared.wake();
        }
    }

    pub fn pause(&mut self) {
        if self.status == Status::Playing {
            self.shared.paused.store(true, Relaxed);
            self.set_playing(false);
            self.status = Status::Paused;
        }
    }

    pub fn resume(&mut self) {
        if self.status == Status::Paused {
            self.shared.paused.store(false, Relaxed);
            self.set_playing(true);
            if let Some(w) = &self.worker {
                w.wake();
            }
            self.status = Status::Playing;
        }
    }

    pub fn stop(&mut self) {
        self.halt_worker();
        *self.shared.output.lock().unwrap() = None;
        self.status = Status::Stopped;
    }

    pub fn seek(&mut self, secs: f64) {
        if let Some(w) = &self.worker {
            *w.seek.lock().unwrap() = Some(secs.max(0.0));
            w.ready.notify_one();
        }
    }

    /// Seconds heard of the current track.
    pub fn position(&self) -> f64 {
        if self.status == Status::Stopped {
            return 0.0;
        }
        if let Some(w) = &self.worker
            && let Some(target) = *w.seek.lock().unwrap()
        {
            return target;
        }
        let guard = self.shared.output.lock().unwrap();
        guard.as_ref().map_or(0.0, |out| out.base + out.heard() as f64 / out.rate as f64)
    }

    /// Fills `out` with the mono samples heard most recently. Returns the sample
    /// rate, or None when nothing is playing.
    pub fn heard_samples(&self, out: &mut [f32]) -> Option<u32> {
        if self.status != Status::Playing {
            return None;
        }
        let guard = self.shared.output.lock().unwrap();
        let audio = guard.as_ref()?;
        unsafe { hs_samples(audio.handle, out.as_mut_ptr(), out.len()) };
        Some(audio.rate)
    }

    /// Track ends and errors since the last call.
    pub fn events(&mut self) -> Vec<Event> {
        let Some(worker) = &self.worker else { return Vec::new() };
        // A seek can arrive after the last frame but before the UI processes
        // the end event. Keep the decoder alive to service that seek.
        let pending = worker.seek.lock().unwrap().is_some();
        let mut slot = worker.event.lock().unwrap();
        if matches!(*slot, Some(Event::Ended)) && (pending || self.status == Status::Paused) {
            return Vec::new();
        }
        let Some(event) = slot.take() else { return Vec::new() };
        drop(slot);
        worker.stop.store(true, Relaxed);
        worker.wake();
        self.status = Status::Stopped;
        // Keep path() available so the player can forget the finished position.
        vec![event]
    }

    /// `level` is 0..=1; squared so the slider feels even to the ear.
    pub fn set_volume(&mut self, level: f32) {
        let v = level.clamp(0.0, 1.0).powi(2);
        self.shared.volume.store(v.to_bits(), Relaxed);
        if let Some(out) = self.shared.output.lock().unwrap().as_ref() {
            unsafe { hs_volume(out.handle, v) };
        }
    }

    /// -1 is full left, 1 full right.
    pub fn set_balance(&self, balance: f32) {
        self.shared.balance.store(balance.clamp(-1.0, 1.0).to_bits(), Relaxed);
    }

    /// Gains in dB for the ten bands.
    pub fn set_eq(&self, gains: &[f32; 10]) {
        for (slot, g) in self.shared.eq.iter().zip(gains) {
            slot.store(g.to_bits(), Relaxed);
        }
        self.shared.eq_rev.fetch_add(1, Relaxed);
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.halt_worker();
    }
}

/// Equalizer and balance for one stream.
struct Dsp {
    channels: usize,
    rate: u32,
    eq_rev: u32,
    filters: Vec<[Biquad; 10]>,
    active: Vec<usize>,
}

impl Dsp {
    fn new(rate: u32, channels: usize) -> Self {
        Self {
            channels,
            rate,
            active: Vec::with_capacity(10),
            eq_rev: u32::MAX,
            filters: vec![[Biquad::default(); 10]; channels],
        }
    }

    fn reset(&mut self) {
        self.filters.iter_mut().flatten().for_each(Biquad::reset);
    }

    fn process(&mut self, shared: &Shared, frames: &mut [f32]) {
        let rev = shared.eq_rev.load(Relaxed);
        if rev != self.eq_rev {
            self.eq_rev = rev;
            for bank in &mut self.filters {
                for (band, f) in bank.iter_mut().enumerate() {
                    let gain = f32::from_bits(shared.eq[band].load(Relaxed));
                    f.set_peaking(self.rate as f32, EQ_FREQS[band], gain);
                }
            }
            self.active.clear();
            self.active.extend((0..10).filter(|&i| self.filters[0][i].active));
        }
        if let [left, right] = self.filters.as_mut_slice() {
            let stereo = frames.as_chunks_mut::<2>().0;
            let bands = self.active.as_slice();
            if !bands.is_empty() {
                let mut bank = [[Biquad::default(); 2]; 10];
                for (pair, &i) in bank.iter_mut().zip(bands) {
                    *pair = [left[i], right[i]];
                }
                let (paired, tail) = bank[..bands.len()].split_at_mut(bands.len() & !1);
                match paired.len() {
                    10 => Biquad::stereo::<5>(paired, stereo),
                    8 => Biquad::stereo::<4>(paired, stereo),
                    6 => Biquad::stereo::<3>(paired, stereo),
                    4 => Biquad::stereo::<2>(paired, stereo),
                    2 => Biquad::stereo::<1>(paired, stereo),
                    _ => {}
                }
                if let Some([l, r]) = tail.first_mut() {
                    for [a, b] in stereo {
                        *a = l.process(*a);
                        *b = r.process(*b);
                    }
                }
                for (&i, [l, r]) in bands.iter().zip(bank) {
                    left[i] = l;
                    right[i] = r;
                }
            }
            let balance = f32::from_bits(shared.balance.load(Relaxed));
            if balance != 0.0 {
                let gains = [(1.0 - balance).min(1.0), (1.0 + balance).min(1.0)];
                for [a, b] in frames.as_chunks_mut::<2>().0 {
                    *a *= gains[0];
                    *b *= gains[1];
                }
            }
        } else {
            for &i in &self.active {
                for (c, bank) in self.filters.iter_mut().enumerate() {
                    let mut f = bank[i];
                    for sample in frames.iter_mut().skip(c).step_by(self.channels) {
                        *sample = f.process(*sample);
                    }
                    bank[i] = f;
                }
            }
        }
        // Floating-point codecs can exceed full scale even with flat EQ.
        frames.iter_mut().for_each(|x| *x = x.clamp(-1.0, 1.0));
    }
}

struct Job {
    shared: Arc<Shared>,
    worker: Arc<Worker>,
}

struct Stream {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn symphonia::core::codecs::Decoder>,
    track: u32,
    pcm16: Option<SignalSpec>,
}

impl Stream {
    fn decode(&mut self, packet: &Packet, samples: &mut Vec<f32>) -> Result<SignalSpec, SymError> {
        // Ordinary PCM WAV is already interleaved. Skip deinterleaving to
        // per-channel i16 planes just to interleave them again as floats.
        if let Some(spec) = self.pcm16
            && packet.buf().len().is_multiple_of(2 * spec.channels.count())
            && packet.trim_start() == 0
            && packet.trim_end() == 0
        {
            let data = packet.buf().as_chunks::<2>().0;
            samples.resize(data.len(), 0.);
            for (out, &bytes) in samples.iter_mut().zip(data) {
                *out = i16::from_le_bytes(bytes).into_sample();
            }
            return Ok(spec);
        }
        let decoded = self.decoder.decode(packet)?;
        let spec = *decoded.spec();
        match decoded {
            AudioBufferRef::U8(b) => interleave(&b, samples),
            AudioBufferRef::U16(b) => interleave(&b, samples),
            AudioBufferRef::U24(b) => interleave(&b, samples),
            AudioBufferRef::U32(b) => interleave(&b, samples),
            AudioBufferRef::S8(b) => interleave(&b, samples),
            AudioBufferRef::S16(b) => interleave(&b, samples),
            AudioBufferRef::S24(b) => interleave(&b, samples),
            AudioBufferRef::S32(b) => interleave(&b, samples),
            AudioBufferRef::F32(b) => interleave(&b, samples),
            AudioBufferRef::F64(b) => interleave(&b, samples),
        }
        Ok(spec)
    }
}

fn interleave<S: Sample + IntoSample<f32>>(buf: &AudioBuffer<S>, samples: &mut Vec<f32>) {
    let channels = buf.spec().channels.count();
    samples.resize(buf.frames() * channels, 0.);
    if channels == 2 {
        for (pair, (&l, &r)) in samples.as_chunks_mut::<2>().0.iter_mut().zip(buf.chan(0).iter().zip(buf.chan(1))) {
            *pair = [l.into_sample(), r.into_sample()];
        }
    } else {
        for c in 0..channels {
            for (out, &x) in samples.iter_mut().skip(c).step_by(channels).zip(buf.chan(c)) {
                *out = x.into_sample();
            }
        }
    }
}

fn open_stream(path: &Path) -> Result<Stream, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let options = FormatOptions { enable_gapless: true, ..Default::default() };
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &options, &MetadataOptions::default())
        .map_err(|e| format!("unsupported file: {e}"))?;
    let format = probed.format;
    let track = format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL).ok_or("no audio track")?;
    let decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("unsupported codec: {e}"))?;
    let p = &track.codec_params;
    let pcm16 = match (p.sample_rate, p.channels) {
        (Some(rate), Some(channels))
            if !channels.is_empty()
                && p.codec == CODEC_TYPE_PCM_S16LE
                && p.bits_per_coded_sample.or(p.bits_per_sample) == Some(16) =>
        {
            Some(SignalSpec::new(rate, channels))
        }
        _ => None,
    };
    Ok(Stream { track: track.id, format, decoder, pcm16 })
}

impl Job {
    fn stopped(&self) -> bool {
        self.worker.stop.load(Relaxed)
    }

    fn fail(&self, msg: String) {
        if self.stopped() {
            return;
        }
        *self.worker.event.lock().unwrap() = Some(Event::Error(msg));
        self.shared.wake();
    }

    fn reset_clock(&self, rate: u32, channels: usize, secs: f64) -> Result<(), String> {
        let mut guard = self.shared.output.lock().unwrap();
        if self.stopped() {
            return Ok(());
        }
        if guard.as_ref().is_none_or(|out| out.rate != rate || out.channels != channels) {
            // Loading the component for the first time can take hundreds
            // of milliseconds. Do not hold the UI's position lock across it.
            let old = guard.take();
            drop(guard);
            drop(old);
            let handle = unsafe { hs_output(rate, channels as u32, FFT_SIZE as u32) };
            if handle.is_null() {
                return Err("Could not open audio output".into());
            }
            let output = Output { handle, rate, channels, base: secs, written: 0 };
            guard = self.shared.output.lock().unwrap();
            if self.stopped() {
                return Ok(());
            }
            *guard = Some(output);
        }
        let out = guard.as_mut().unwrap();
        if out.written != 0 && unsafe { hs_flush(out.handle) } != 0 {
            return Err("Could not reset audio output".into());
        }
        out.base = secs;
        out.written = 0;
        let mut event = self.worker.event.lock().unwrap();
        if matches!(*event, Some(Event::Ended)) {
            *event = None;
        }
        drop(event);
        unsafe { hs_volume(out.handle, f32::from_bits(self.shared.volume.load(Relaxed))) };
        if !self.shared.paused.load(Relaxed) && unsafe { hs_play(out.handle, true) } != 0 {
            return Err("Could not start audio output".into());
        }
        Ok(())
    }

    fn run(self) {
        let mut s = match open_stream(&self.worker.path) {
            Ok(s) => s,
            Err(e) => return self.fail(e),
        };
        let mut dsp: Option<Dsp> = None;
        // Keep at most one decoded packet. This is a cursor into the conversion
        // buffer, so partial writes never copy or shift the unplayed tail.
        let mut offset = 0;
        let mut samples = Vec::new();
        // Frames still to drop after an accurate seek lands mid-packet.
        let mut skip_until: Option<u64> = None;
        // The newly opened stream starts at zero. Acknowledge its position
        // only once the first packet has established the output clock.
        let mut applied = Some(0.0);
        // Seconds into the track where the output's clock starts counting.
        let mut base = 0.0;
        let mut at_end = false;

        loop {
            if self.stopped() {
                return;
            }
            let target = {
                let mut pending = self.worker.seek.lock().unwrap();
                if dsp.is_some() && applied.is_some() {
                    if *pending == applied {
                        *pending = None;
                    }
                    applied = None;
                }
                *pending
            };
            if target != applied
                && let Some(secs) = target
            {
                applied = target;
                let to = SeekTo::Time { time: Time::from(secs), track_id: Some(s.track) };
                match s.format.seek(SeekMode::Accurate, to) {
                    Ok(seeked) => {
                        s.decoder.reset();
                        if let Some(d) = dsp.as_mut() {
                            d.reset();
                        }
                        samples.clear();
                        offset = 0;
                        skip_until = Some(seeked.required_ts);
                        at_end = false;
                        base = secs;
                        if let Some(d) = &dsp
                            && let Err(msg) = self.reset_clock(d.rate, d.channels, secs)
                        {
                            return self.fail(msg);
                        }
                    }
                    Err(e) => eprintln!("seek failed: {e}"),
                }
            }

            if offset < samples.len() || at_end {
                let mut guard = self.shared.output.lock().unwrap();
                if self.stopped() {
                    return;
                }
                let Some(out) = guard.as_mut() else { return };
                if offset < samples.len() {
                    offset += out.push(&samples[offset..]);
                }
                let drained = at_end && out.heard() == out.written;
                drop(guard);
                if drained {
                    let mut event = self.worker.event.lock().unwrap();
                    if event.is_none() {
                        *event = Some(Event::Ended);
                        drop(event);
                        self.shared.wake();
                    }
                }
                if offset < samples.len() || at_end {
                    self.worker.wait(&self.shared.paused, drained);
                    continue;
                }
            }

            let packet = match s.format.next_packet() {
                Ok(p) => p,
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    if dsp.is_none() {
                        return self.fail("the file holds no audio".into());
                    }
                    at_end = true;
                    continue;
                }
                Err(SymError::ResetRequired) => {
                    s.decoder.reset();
                    continue;
                }
                Err(e) => return self.fail(format!("read error: {e}")),
            };
            if packet.track_id() != s.track {
                continue;
            }
            let spec = match s.decode(&packet, &mut samples) {
                Ok(d) => d,
                Err(SymError::DecodeError(_)) => continue,
                Err(e) => return self.fail(format!("decode error: {e}")),
            };
            let channels = spec.channels.count();
            if channels == 0 {
                continue;
            }
            offset = 0;
            if let Some(until) = skip_until {
                let ts = packet.ts();
                if ts + (samples.len() / channels) as u64 <= until {
                    samples.clear();
                    continue;
                }
                skip_until = None;
                offset = until.saturating_sub(ts) as usize * channels;
            }
            if dsp.as_ref().is_none_or(|d| d.channels != channels || d.rate != spec.rate) {
                if let Err(msg) = self.reset_clock(spec.rate, channels, base) {
                    return self.fail(msg);
                }
                dsp = Some(Dsp::new(spec.rate, channels));
            }
            if let Some(d) = dsp.as_mut() {
                d.process(&self.shared, &mut samples[offset..]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn balance_is_applied_before_the_visualization_tap() {
        let engine = Engine::new();
        let mut dsp = Dsp::new(44100, 2);
        for (balance, expected) in [(-1.0, [0.8, 0.0]), (0.0, [0.8, -0.6]), (1.0, [0.0, -0.6])] {
            engine.set_balance(balance);
            let mut frame = [0.8, -0.6];
            dsp.process(&engine.shared, &mut frame);
            assert_eq!(frame, expected);
        }
    }

    #[test]
    fn block_eq_matches_scalar_with_short_packets_and_live_gain_changes() {
        let engine = Engine::new();
        for channels in [1, 2, 6] {
            let mut dsp = Dsp::new(44100, channels);
            let mut banks = vec![[Biquad::default(); 10]; channels];
            for n in [10, 9, 7, 6, 5, 3, 2, 1, 0, 10] {
                let gains = std::array::from_fn(|i| if i < n { (i as f32 - 4.5) * 2. } else { 0. });
                let balance = if n == 0 { 0. } else { -0.25 };
                engine.set_eq(&gains);
                engine.set_balance(balance);
                for bank in &mut banks {
                    for (i, filter) in bank.iter_mut().enumerate() {
                        filter.set_peaking(44100., EQ_FREQS[i], gains[i]);
                    }
                }
                for len in [0, 1, 3, 4, 6, 8, 9, 10, 37, 1024, 1152] {
                    let mut samples: Vec<_> = (0..len * channels).map(|i| (i as f32 * 0.07).sin() * 1.1).collect();
                    let mut reference = samples.clone();
                    for frame in reference.chunks_exact_mut(channels) {
                        for (c, x) in frame.iter_mut().enumerate() {
                            for f in banks[c].iter_mut().filter(|f| f.active) {
                                *x = f.process(*x);
                            }
                            if channels == 2 && c == 1 {
                                *x *= 1. + balance;
                            }
                            *x = x.clamp(-1., 1.);
                        }
                    }
                    dsp.process(&engine.shared, &mut samples);
                    assert_eq!(samples, reference);
                }
            }
        }
    }

    #[test]
    #[ignore = "set HEADSPACE_TEST_MUSIC to a directory of test tracks"]
    fn interleaved_pcm_matches_symphonia() {
        use symphonia::core::audio::SampleBuffer;
        let dir = std::env::var_os("HEADSPACE_TEST_MUSIC").unwrap();
        let mut files = 0;
        for entry in walkdir::WalkDir::new(dir).into_iter().flatten() {
            if !crate::library::is_audio(entry.path()) {
                continue;
            }
            let mut stream = open_stream(entry.path()).unwrap();
            let mut reference = open_stream(entry.path()).unwrap();
            let mut samples = Vec::new();
            let mut count = 0;
            while let Ok(packet) = stream.format.next_packet() {
                if packet.track_id() != stream.track {
                    continue;
                }
                let result = stream.decode(&packet, &mut samples);
                let Ok(decoded) = reference.decoder.decode(&packet) else {
                    assert!(result.is_err());
                    continue;
                };
                assert_eq!(result.unwrap(), *decoded.spec());
                let mut expected = SampleBuffer::<f32>::new(decoded.capacity() as u64, *decoded.spec());
                expected.copy_interleaved_ref(decoded);
                assert!(
                    samples.iter().map(|x| x.to_bits()).eq(expected.samples().iter().map(|x| x.to_bits())),
                    "PCM mismatch in {:?} at {}",
                    entry.path(),
                    packet.ts()
                );
                count += samples.len();
            }
            assert!(count > 0);
            files += 1;
        }
        assert!(files > 0);
    }

    /// Plays real files through the default output at volume 0. Run with
    /// `HEADSPACE_TEST_MUSIC=<dir> cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn plays_seeks_and_ends_on_the_real_output() {
        let dir = PathBuf::from(std::env::var("HEADSPACE_TEST_MUSIC").expect("HEADSPACE_TEST_MUSIC"));
        let mut files: Vec<PathBuf> = walkdir::WalkDir::new(&dir)
            .into_iter()
            .filter_map(Result::ok)
            .map(|e| e.path().to_owned())
            .filter(|p| crate::library::is_audio(p))
            .collect();
        files.sort();
        assert!(!files.is_empty());

        let mut engine = Engine::new();
        engine.set_volume(0.0);
        let mut wave = vec![0.0; 1024];
        for file in &files {
            engine.open(file, 0.0);
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(1200) {
                std::thread::sleep(Duration::from_millis(50));
                for e in engine.events() {
                    if let Event::Error(msg) = e {
                        panic!("{}: {msg}", file.display());
                    }
                }
            }
            let pos = engine.position();
            assert!((0.7..1.5).contains(&pos), "{}: position {pos}", file.display());
            let rate = engine.heard_samples(&mut wave).expect("playing");
            let rms = (wave.iter().map(|s| s * s).sum::<f32>() / wave.len() as f32).sqrt();
            assert!(rms > 0.05, "{}: tap rms {rms} at {rate} Hz", file.display());
            println!("{}: {pos:.2}s heard, tap rms {rms:.2}", file.file_name().unwrap().to_string_lossy());
        }

        // A paused seek must discard the old ring history. A queued
        // packet is not audible until the render callback consumes it.
        engine.pause();
        engine.seek(0.5);
        std::thread::sleep(Duration::from_millis(350));
        assert_eq!(engine.status, Status::Paused);
        assert!((engine.position() - 0.5).abs() < 0.05, "paused seek advanced");
        engine.resume();
        std::thread::sleep(Duration::from_millis(400));
        assert!(engine.position() > 0.7, "resume did not restart audio");

        // Seek near the end of the last file and hear it finish.
        let last = files.last().unwrap();
        let secs = crate::library::read_track(last).secs as f64;
        engine.open(last, 0.0);
        std::thread::sleep(Duration::from_millis(300));
        engine.seek(secs - 1.0);
        std::thread::sleep(Duration::from_millis(400));
        let pos = engine.position();
        assert!(pos >= secs - 1.0 && pos < secs, "after seek {pos} of {secs}");
        let start = Instant::now();
        let mut ended = false;
        while !ended && start.elapsed() < Duration::from_secs(4) {
            std::thread::sleep(Duration::from_millis(50));
            ended = engine.events().iter().any(|e| matches!(e, Event::Ended));
        }
        assert!(ended, "no end event");
        assert_eq!(engine.status, Status::Stopped);
        assert_eq!(engine.path(), Some(last.as_path()), "finished file must be available for resume cleanup");
    }
}
