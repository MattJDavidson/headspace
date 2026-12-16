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

impl Tap {
    fn read(&self, heard: u64, out: &mut [f32]) {
        let end = heard.min(self.written);
        // Preserve the original strict age limit. A seek invalidates the
        // whole ring by resetting written, without touching its contents.
        let oldest = self.written.saturating_sub(TAP_LEN as u64 - 1);
        let count = out.len().min(end.saturating_sub(oldest) as usize);
        let (silence, samples) = out.split_at_mut(out.len() - count);
        silence.fill(0.0);
        let start = (end as usize - count) % TAP_LEN;
        let first = count.min(TAP_LEN - start);
        samples[..first].copy_from_slice(&self.buf[start..start + first]);
        samples[first..].copy_from_slice(&self.buf[..count - first]);
    }

    fn write(&mut self, mut samples: &[f32], channels: usize) {
        debug_assert!(samples.len().is_multiple_of(channels));
        while samples.len() >= channels {
            let start = self.written as usize % TAP_LEN;
            let count = (samples.len() / channels).min(TAP_LEN - start);
            let dst = &mut self.buf[start..start + count];
            let (src, rest) = samples.split_at(count * channels);
            match channels {
                1 => dst.copy_from_slice(src),
                2 => {
                    for (out, &[l, r]) in dst.iter_mut().zip(src.as_chunks::<2>().0) {
                        *out = (l + r) * 0.5;
                    }
                }
                _ => {
                    for (out, frame) in dst.iter_mut().zip(src.chunks_exact(channels)) {
                        *out = frame.iter().sum::<f32>() / channels as f32;
                    }
                }
            }
            self.written += count as u64;
            samples = rest;
        }
    }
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
            // Rune has no capacity notification for push streams. Once full,
            // sleep through most of the queue, leaving 45 ms for scheduling
            // jitter and decoding. Seek, resume and stop interrupt the wait.
            drop(self.ready.wait_timeout(pending, BUFFER - Duration::from_millis(45)).unwrap());
        }
    }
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
            w.wake();
        }
    }

    /// Plays `path` from `start` seconds, replacing what was playing.
    pub fn open(&mut self, path: &Path, start: f64) {
        self.halt_worker();
        self.shared.paused.store(false, Relaxed);
        self.generation += 1;
        let worker = Arc::new(Worker {
            path: path.to_owned(),
            stop: AtomicBool::new(false),
            seek: Mutex::new(Some(start)),
            ready: Condvar::new(),
        });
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
            if let Some(w) = &self.worker {
                w.wake();
            }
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
        self.shared.tap.lock().unwrap().read(heard, out);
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
            let mut bands = self.active.as_slice();
            if let Ok(all) = <[usize; 10]>::try_from(bands) {
                stereo_cascade(left, right, all, stereo);
            } else {
                while let Some((chunk, rest)) = bands.split_first_chunk::<4>() {
                    stereo_cascade(left, right, *chunk, stereo);
                    bands = rest;
                }
                for &i in bands {
                    let (mut l, mut r) = (left[i], right[i]);
                    for [a, b] in &mut *stereo {
                        *a = l.process(*a);
                        *b = r.process(*b);
                    }
                    (left[i], right[i]) = (l, r);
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

// Stagger sections by a frame so the CPU can run independent recurrences
// in parallel without reassociating any filter arithmetic. Fill and drain
// the pipeline inside each packet to preserve exact state on gain changes.
fn stereo_cascade<const N: usize>(
    left: &mut [Biquad; 10],
    right: &mut [Biquad; 10],
    bands: [usize; N],
    frames: &mut [[f32; 2]],
) {
    let mut bank = bands.map(|i| [left[i], right[i]]);
    let len = frames.len();
    let mut delay = [[0.0; 2]; N];
    for t in 0..frames.len() + N - 1 {
        if t < len {
            delay[0] = frames[t];
        }
        let mut step = |i: usize| {
            let [x, y] = delay[i];
            let out = [bank[i][0].process(x), bank[i][1].process(y)];
            if i + 1 == N {
                frames[t + 1 - N] = out;
            } else {
                delay[i + 1] = out;
            }
        };
        if t >= N - 1 && t < len {
            for i in (0..N).rev() {
                step(i);
            }
        } else {
            for i in ((t + 1).saturating_sub(len)..(t + 1).min(N)).rev() {
                step(i);
            }
        }
    }
    for (i, [l, r]) in bands.into_iter().zip(bank) {
        left[i] = l;
        right[i] = r;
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
            self.shared.tap.lock().unwrap().write(&pending[..taken], channels);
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
                        samples.clear();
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

            if let Some((out, channels)) = &output {
                let data = &samples;
                if offset < data.len() {
                    offset += self.push(out, &data[offset..], *channels);
                }
                if offset < data.len() || at_end {
                    self.worker.wait(&self.shared.paused, at_end);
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
    fn tap_matches_scalar_history_across_wrap_and_reset() {
        let mut tap = Tap { buf: vec![0.; TAP_LEN], written: 0 };
        for channels in [1, 2, 6] {
            tap.written = 0;
            let data: Vec<_> = (0..(TAP_LEN + 19) * channels).map(|i| i as f32).collect();
            tap.write(&data, channels);
            for heard in [0, 19, 47, TAP_LEN, TAP_LEN + 22] {
                let mut out = [0.; 1024];
                tap.read(heard as u64, &mut out);
                let end = heard.min(TAP_LEN + 19);
                for (i, sample) in out.iter().enumerate() {
                    let n = (end + i).saturating_sub(out.len());
                    let expected = if n <= 19 {
                        0.
                    } else {
                        data[n * channels..(n + 1) * channels].iter().sum::<f32>() / channels as f32
                    };
                    assert_eq!(*sample, expected);
                }
            }
            tap.written = 0;
            let mut out = [1.; 32];
            tap.read(50, &mut out);
            assert_eq!(out, [0.; 32]);
        }
    }

    #[test]
    fn block_eq_matches_scalar_with_short_packets_and_live_gain_changes() {
        let engine = Engine::new();
        for channels in [1, 2, 6] {
            let mut dsp = Dsp::new(44100, channels);
            let mut banks = vec![[Biquad::default(); 10]; channels];
            for n in [10, 9, 5, 2, 0, 10] {
                let gains = std::array::from_fn(|i| if i < n { (i as f32 - 4.5) * 2. } else { 0. });
                let balance = if n == 0 { 0. } else { -0.25 };
                engine.set_eq(&gains);
                engine.set_balance(balance);
                for bank in &mut banks {
                    for (i, filter) in bank.iter_mut().enumerate() {
                        filter.set_peaking(44100., EQ_FREQS[i], gains[i]);
                    }
                }
                for len in [0, 1, 3, 9, 10, 37, 1024] {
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
