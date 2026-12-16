//! Symphonia decodes one packet at a time. The decoder applies EQ and balance
//! before queuing PCM in the default Core Audio output unit's ring.

use crate::dsp::{Biquad, EQ_FREQS, FFT_SIZE};
use rune_core::Waker;
use std::ffi::c_void;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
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
        let mut event = worker.event.lock().unwrap();
        if matches!(*event, Some(Event::Ended)) && (pending || self.status == Status::Paused) {
            return Vec::new();
        }
        let Some(event) = event.take() else { return Vec::new() };
        worker.stop.store(true, Relaxed);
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
}

impl Dsp {
    fn new(rate: u32, channels: usize) -> Self {
        Self { channels, rate, eq_rev: u32::MAX, filters: vec![[Biquad::default(); 10]; channels] }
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
        }
        let any_eq = self.filters.first().is_some_and(|b| b.iter().any(|f| f.active));
        let balance = f32::from_bits(shared.balance.load(Relaxed));
        let gains = [(1.0 - balance).min(1.0), (1.0 + balance).min(1.0)];
        for frame in frames.chunks_exact_mut(self.channels) {
            for (c, s) in frame.iter_mut().enumerate() {
                if any_eq {
                    for f in self.filters[c].iter_mut().filter(|f| f.active) {
                        *s = f.process(*s);
                    }
                }
                if self.channels == 2 {
                    *s *= gains[c];
                }
                *s = s.clamp(-1.0, 1.0);
            }
        }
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
    Ok(Stream { track: track.id, format, decoder })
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
        let mut samples: Option<SampleBuffer<f32>> = None;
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
                        if let Some(buf) = &mut samples {
                            buf.clear();
                        }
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

            if let Some(buf) = &samples {
                let data = buf.samples();
                if offset < data.len() || at_end {
                    let mut guard = self.shared.output.lock().unwrap();
                    if self.stopped() {
                        return;
                    }
                    let Some(out) = guard.as_mut() else { return };
                    if offset < data.len() {
                        offset += out.push(&data[offset..]);
                    }
                    if at_end && out.heard() == out.written {
                        drop(guard);
                        let mut event = self.worker.event.lock().unwrap();
                        if event.is_none() {
                            *event = Some(Event::Ended);
                            drop(event);
                            self.shared.wake();
                        }
                    }
                }
                if offset < data.len() || at_end {
                    let idle = self.shared.paused.load(Relaxed);
                    std::thread::sleep(Duration::from_millis(if idle { 60 } else { 15 }));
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
            let decoded = match s.decoder.decode(&packet) {
                Ok(d) => d,
                Err(SymError::DecodeError(_)) => continue,
                Err(e) => return self.fail(format!("decode error: {e}")),
            };
            let spec = *decoded.spec();
            let channels = spec.channels.count();
            if channels == 0 {
                continue;
            }
            offset = 0;
            if let Some(until) = skip_until {
                let ts = packet.ts();
                if ts + decoded.frames() as u64 <= until {
                    continue;
                }
                skip_until = None;
                offset = until.saturating_sub(ts) as usize * channels;
            }
            let buf = match samples.as_mut() {
                Some(b) if b.capacity() >= decoded.capacity() * channels => b,
                _ => samples.insert(SampleBuffer::new(decoded.capacity() as u64, spec)),
            };
            buf.copy_interleaved_ref(decoded);

            if dsp.as_ref().is_none_or(|d| d.channels != channels || d.rate != spec.rate) {
                if let Err(msg) = self.reset_clock(spec.rate, channels, base) {
                    return self.fail(msg);
                }
                dsp = Some(Dsp::new(spec.rate, channels));
            }
            if let Some(d) = dsp.as_mut() {
                d.process(&self.shared, &mut buf.samples_mut()[offset..]);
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
