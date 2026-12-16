//! Playback. A worker thread streams each file through symphonia, applies the
//! equalizer and balance, and pushes PCM into Rune's `AudioOutput`, which follows
//! default-device changes and reports what has actually been heard. Samples are
//! copied for the visualizations in step with what reaches the speakers.

use crate::dsp::{Biquad, EQ_FREQS};
use rune_core::Waker;
use rune_media::{AudioEvent, AudioOutput, AudioOutputSpec, SampleFormat};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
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

/// Mono samples kept for the visualizations: enough to cover the output buffer
/// at 96 kHz plus one analysis window.
const TAP_LEN: usize = 1 << 14;
/// Audio queued ahead of the speakers. Equalizer changes are heard after this.
const BUFFER: Duration = Duration::from_millis(120);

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
    audio: AudioOutput,
    rate: u32,
    channels: u16,
}

struct Tap {
    buf: Vec<f32>,
    /// Frames accepted by the output since its clock last reset.
    written: u64,
}

pub struct Shared {
    eq: [AtomicU32; 10],
    eq_rev: AtomicU32,
    balance: AtomicU32,
    output: Mutex<Option<Output>>,
    paused: AtomicBool,
    tap: Mutex<Tap>,
    /// Seconds into the track at which the output's clock last reset.
    base: Mutex<f64>,
    /// The generation whose worker reached the end of its file.
    eof_generation: AtomicU64,
    error: Mutex<Option<(u64, String)>>,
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
}

pub struct Engine {
    shared: Arc<Shared>,
    worker: Option<Arc<Worker>>,
    generation: u64,
    pub status: Status,
    volume: f32,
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
                tap: Mutex::new(Tap { buf: vec![0.0; TAP_LEN], written: 0 }),
                base: Mutex::new(0.0),
                eof_generation: AtomicU64::new(0),
                error: Mutex::new(None),
                waker: Mutex::new(None),
            }),
            worker: None,
            generation: 0,
            status: Status::Stopped,
            volume: 0.8,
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
        self.shared.paused.store(false, Relaxed);
        self.generation += 1;
        let worker =
            Arc::new(Worker { path: path.to_owned(), stop: AtomicBool::new(false), seek: Mutex::new(Some(start)) });
        let job = Job {
            generation: self.generation,
            volume: self.volume,
            shared: self.shared.clone(),
            worker: worker.clone(),
        };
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

    fn with_output(&self, f: impl FnOnce(&AudioOutput)) {
        if let Some(out) = self.shared.output.lock().unwrap().as_ref() {
            f(&out.audio);
        }
    }

    pub fn pause(&mut self) {
        if self.status == Status::Playing {
            self.shared.paused.store(true, Relaxed);
            self.with_output(|o| o.pause());
            self.status = Status::Paused;
        }
    }

    pub fn resume(&mut self) {
        if self.status == Status::Paused {
            self.shared.paused.store(false, Relaxed);
            self.with_output(|o| o.play());
            self.status = Status::Playing;
        }
    }

    pub fn stop(&mut self) {
        self.halt_worker();
        self.with_output(|o| {
            o.pause();
            o.flush();
        });
        *self.shared.base.lock().unwrap() = 0.0;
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
        let base = *self.shared.base.lock().unwrap();
        match guard.as_ref() {
            Some(out) => base + out.audio.heard_frames() as f64 / out.rate as f64,
            None => base,
        }
    }

    /// Fills `out` with the mono samples heard most recently. Returns the sample
    /// rate, or None when nothing is playing.
    pub fn heard_samples(&self, out: &mut [f32]) -> Option<u32> {
        if self.status != Status::Playing {
            return None;
        }
        let (heard, rate) = {
            let guard = self.shared.output.lock().unwrap();
            let o = guard.as_ref()?;
            (o.audio.heard_frames(), o.rate)
        };
        let tap = self.shared.tap.lock().unwrap();
        let end = heard.min(tap.written);
        let n = out.len() as u64;
        for (i, s) in out.iter_mut().enumerate() {
            let frame = (end + i as u64).checked_sub(n);
            *s = match frame {
                Some(f) if tap.written - f < TAP_LEN as u64 => tap.buf[(f % TAP_LEN as u64) as usize],
                _ => 0.0,
            };
        }
        Some(rate)
    }

    /// Track ends and errors since the last call.
    pub fn events(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        if let Some((generation, msg)) = self.shared.error.lock().unwrap().take()
            && generation == self.generation
        {
            self.status = Status::Stopped;
            events.push(Event::Error(msg));
        }
        let mut ended = false;
        self.with_output(|o| {
            ended = o.take_events().iter().any(|e| matches!(e, AudioEvent::Ended));
        });
        if ended && self.status == Status::Playing && self.shared.eof_generation.load(Relaxed) == self.generation {
            self.status = Status::Stopped;
            events.push(Event::Ended);
        }
        events
    }

    /// `level` is 0..=1; squared so the slider feels even to the ear.
    pub fn set_volume(&mut self, level: f32) {
        self.volume = level.clamp(0.0, 1.0) * level.clamp(0.0, 1.0);
        let v = self.volume;
        self.with_output(|o| o.set_volume(v));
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
    generation: u64,
    volume: f32,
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
        *self.shared.error.lock().unwrap() = Some((self.generation, msg));
        self.shared.wake();
    }

    /// Reuses the open output when the format matches, otherwise opens a new one.
    fn output_for(&self, rate: u32, channels: u16) -> Result<AudioOutput, String> {
        let mut guard = self.shared.output.lock().unwrap();
        if self.stopped() {
            return Err("playback cancelled".into());
        }
        if let Some(out) = guard.as_ref().filter(|o| o.rate == rate && o.channels == channels) {
            out.audio.pause();
            out.audio.flush();
            out.audio.take_events();
            return Ok(out.audio.clone());
        }
        if let Some(old) = guard.take() {
            old.audio.pause();
            old.audio.flush();
        }
        let waker = self.shared.waker.lock().unwrap().clone();
        let mut spec = AudioOutputSpec::new(SampleFormat::F32, rate, channels)
            .buffer_duration(BUFFER)
            .volume(self.volume)
            .app_name("Headspace")
            .stream_name("Music");
        if let Some(w) = waker {
            spec = spec.waker(w);
        }
        let audio = AudioOutput::open(spec).map_err(|e| format!("audio output: {e}"))?;
        *guard = Some(Output { audio: audio.clone(), rate, channels });
        Ok(audio)
    }

    fn reset_clock(&self, out: &AudioOutput, secs: f64) {
        // Serialize with pause/stop and replacement workers. A seek while
        // paused should refill the queue without restarting the speakers.
        let _guard = self.shared.output.lock().unwrap();
        if self.stopped() {
            return;
        }
        out.flush();
        *self.shared.base.lock().unwrap() = secs;
        self.shared.tap.lock().unwrap().written = 0;
        if !self.shared.paused.load(Relaxed) {
            out.play();
        }
    }

    /// Returns the number of interleaved samples accepted by the output.
    fn push(&self, out: &AudioOutput, pending: &[f32], channels: usize) -> usize {
        let guard = self.shared.output.lock().unwrap();
        if self.stopped() || guard.is_none() {
            return 0;
        }
        let Ok(frames) = out.push_f32(pending) else { return 0 };
        let taken = frames * channels;
        if taken > 0 {
            let mut tap = self.shared.tap.lock().unwrap();
            for frame in pending[..taken].chunks_exact(channels) {
                let mono = frame.iter().sum::<f32>() / channels as f32;
                let at = (tap.written % TAP_LEN as u64) as usize;
                tap.buf[at] = mono;
                tap.written += 1;
            }
        }
        taken
    }

    fn run(self) {
        let mut s = match open_stream(&self.worker.path) {
            Ok(s) => s,
            Err(e) => return self.fail(e),
        };
        let mut output: Option<(AudioOutput, usize)> = None;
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
                if output.is_some() && applied.is_some() {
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
                        self.shared.eof_generation.store(0, Relaxed);
                        base = secs;
                        if let Some((out, _)) = &output {
                            self.reset_clock(out, secs);
                        }
                    }
                    Err(e) => eprintln!("seek failed: {e}"),
                }
            }

            if let (Some((out, channels)), Some(buf)) = (&output, &samples) {
                let data = buf.samples();
                if offset < data.len() {
                    offset += self.push(out, &data[offset..], *channels);
                }
                if offset < data.len() || at_end {
                    let idle = at_end || self.shared.paused.load(Relaxed);
                    std::thread::sleep(Duration::from_millis(if idle { 60 } else { 15 }));
                    continue;
                }
            }

            let packet = match s.format.next_packet() {
                Ok(p) => p,
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => match &output {
                    Some((out, _)) => {
                        let _guard = self.shared.output.lock().unwrap();
                        if self.stopped() {
                            return;
                        }
                        at_end = true;
                        self.shared.eof_generation.store(self.generation, Relaxed);
                        out.finish();
                        continue;
                    }
                    None => return self.fail("the file holds no audio".into()),
                },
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

            if output.as_ref().is_none_or(|(_, c)| *c != channels) || dsp.as_ref().is_none_or(|d| d.rate != spec.rate) {
                let out = match self.output_for(spec.rate, channels as u16) {
                    Ok(o) => o,
                    Err(e) => return self.fail(e),
                };
                self.reset_clock(&out, base);
                if self.stopped() {
                    return;
                }
                dsp = Some(Dsp::new(spec.rate, channels));
                output = Some((out, channels));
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
    }
}
