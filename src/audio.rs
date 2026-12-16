//! A worker streams into a 120 ms Core Audio ring. The render callback
//! never takes a lock. The UI and decoder serialize control operations.
use crate::dsp::{Biquad, EQ_FREQS};
use crate::task::Waker;
use dispatch::{Queue, QueuePriority};
use std::ffi::{CString, c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Handle = *mut c_void;
unsafe extern "C" {
    fn hs_decoder(path: *const c_char, rate: &mut u32) -> Handle;
    fn hs_decode(file: Handle, samples: *mut f32, frames: u32) -> i32;
    fn ExtAudioFileSeek(file: Handle, frame: i64) -> i32;
    fn ExtAudioFileDispose(file: Handle) -> i32;
    fn hs_output(rate: u32) -> Handle;
    fn hs_close(out: Handle);
    fn hs_play(out: Handle, playing: bool) -> i32;
    fn hs_flush(out: Handle);
    fn hs_volume(out: Handle, volume: f32);
    fn hs_heard(out: Handle) -> u64;
    fn hs_push(out: Handle, samples: *const f32, frames: u32) -> u32;
}

struct Decoder(Handle);

enum Stream {
    System(Decoder),
    Vorbis(Box<rustb_vorbis::Vorbis<'static>>),
}

impl Stream {
    fn open(path: &Path) -> Result<(Self, u32), &'static str> {
        let name = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| "Invalid path")?;
        let mut rate = 0;
        let file = unsafe { hs_decoder(name.as_ptr(), &mut rate) };
        if !file.is_null() {
            return Ok((Self::System(Decoder(file)), rate));
        }
        // Older systems have no Ogg AudioFile component.
        let decoder = rustb_vorbis::Vorbis::open_filename(path).map_err(|_| "Unsupported audio file")?;
        let rate = decoder.info().sample_rate;
        if !(1..=768000).contains(&rate) {
            return Err("Invalid sample rate");
        }
        Ok((Self::Vorbis(Box::new(decoder)), rate))
    }

    fn seek(&mut self, frame: i64) -> bool {
        match self {
            Self::System(d) => unsafe { ExtAudioFileSeek(d.0, frame) == 0 },
            Self::Vorbis(d) => u32::try_from(frame).is_ok_and(|f| d.seek(f).is_ok()),
        }
    }

    fn read(&mut self, samples: &mut [f32]) -> i32 {
        match self {
            Self::System(d) => unsafe { hs_decode(d.0, samples.as_mut_ptr(), (samples.len() / 2) as u32) },
            Self::Vorbis(d) => {
                let frames = d.get_samples_float_interleaved(2, samples);
                if d.info().channels == 1 {
                    for pair in samples[..frames * 2].as_chunks_mut::<2>().0 {
                        pair[1] = pair[0];
                    }
                }
                frames as i32
            }
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe {
            ExtAudioFileDispose(self.0);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Stopped,
    Playing,
    Paused,
}

pub enum Event {
    Ended,
    Error(String),
}

struct Output {
    handle: Handle,
    rate: u32,
    base: f64,
    // A mono history of queued and recently rendered frames for visualizations.
    tap: Vec<f32>,
    written: u64,
}

// The AudioUnit and its ring have a stable address in C. Only one owner
// can control them at a time, under Worker.state.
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

    fn push(&mut self, samples: &[f32]) -> usize {
        let count = unsafe { hs_push(self.handle, samples.as_ptr(), (samples.len() / 2) as u32) } as usize;
        for frame in samples[..count * 2].as_chunks::<2>().0 {
            let index = self.written as usize % self.tap.len();
            self.tap[index] = (frame[0] + frame[1]) * 0.5;
            self.written += 1;
        }
        count * 2
    }
}

#[derive(Clone, Copy, Default)]
struct Controls {
    volume: f32,
    balance: f32,
    eq: [f32; 10],
}

struct Playback {
    status: Status,
    controls: Controls,
    output: Option<Output>,
    seek: Option<f64>,
    event: Option<Event>,
}

struct Worker {
    path: PathBuf,
    state: Mutex<Playback>,
    wake: Option<Waker>,
}

pub struct Engine {
    worker: Option<Arc<Worker>>,
    generation: u64,
    pub status: Status,
    controls: Controls,
    wake: Option<Waker>,
}

impl Engine {
    pub fn new() -> Self {
        Self {
            worker: None,
            generation: 0,
            status: Status::Stopped,
            controls: Controls { volume: 0.8, ..Default::default() },
            wake: None,
        }
    }

    pub fn set_waker(&mut self, waker: Waker) {
        self.wake = Some(waker);
    }

    pub fn open(&mut self, path: &Path, start: f64) {
        self.stop();
        self.generation += 1;
        let worker = Arc::new(Worker {
            path: path.to_owned(),
            wake: self.wake,
            state: Mutex::new(Playback {
                status: Status::Playing,
                controls: self.controls,
                output: None,
                seek: Some(start),
                event: None,
            }),
        });
        self.worker = Some(worker.clone());
        self.status = Status::Playing;
        Queue::global(QueuePriority::High).exec_async(move || {
            if let Err(msg) = worker.run() {
                let mut state = worker.state.lock().unwrap();
                if state.status != Status::Stopped {
                    state.output = None;
                    state.event = Some(Event::Error(msg.into()));
                }
            }
            if let Some(wake) = &worker.wake {
                wake();
            }
        });
    }

    pub fn path(&self) -> Option<&Path> {
        self.worker.as_ref().map(|w| w.path.as_path())
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn set_status(&mut self, status: Status) {
        self.status = status;
        if let Some(w) = &self.worker {
            let mut state = w.state.lock().unwrap();
            state.status = status;
            if status == Status::Stopped {
                state.output = None;
            } else if state.seek.is_none()
                && let Some(out) = &state.output
                && unsafe { hs_play(out.handle, status == Status::Playing) } != 0
            {
                state.event = Some(Event::Error("Audio output unavailable".into()));
            }
        }
    }

    pub fn pause(&mut self) {
        if self.status == Status::Playing {
            self.set_status(Status::Paused);
        }
    }

    pub fn resume(&mut self) {
        if self.status == Status::Paused {
            self.set_status(Status::Playing);
        }
    }

    pub fn stop(&mut self) {
        self.set_status(Status::Stopped);
        self.worker = None;
    }

    pub fn seek(&mut self, secs: f64) {
        if let Some(w) = &self.worker {
            let mut state = w.state.lock().unwrap();
            state.seek = Some(secs.max(0.0));
        }
    }

    pub fn position(&self) -> f64 {
        let Some(w) = &self.worker else { return 0.0 };
        let state = w.state.lock().unwrap();
        if let Some(secs) = state.seek {
            return secs;
        }
        state.output.as_ref().map_or(0.0, |o| o.base + o.heard() as f64 / o.rate as f64)
    }

    pub fn heard_samples(&self, samples: &mut [f32]) -> Option<u32> {
        if self.status != Status::Playing {
            return None;
        }
        let state = self.worker.as_ref()?.state.lock().unwrap();
        let out = state.output.as_ref()?;
        let end = out.heard();
        let n = samples.len() as u64;
        for (i, s) in samples.iter_mut().enumerate() {
            *s = match (end + i as u64).checked_sub(n) {
                Some(f) if out.written - f <= out.tap.len() as u64 => out.tap[f as usize % out.tap.len()],
                _ => 0.0,
            };
        }
        Some(out.rate)
    }

    pub fn events(&mut self) -> Option<Event> {
        let event = self.worker.as_ref()?.state.lock().unwrap().event.take()?;
        self.set_status(Status::Stopped);
        Some(event)
    }

    fn update(&self) {
        if let Some(w) = &self.worker {
            let mut state = w.state.lock().unwrap();
            state.controls = self.controls;
            if let Some(out) = &state.output {
                unsafe { hs_volume(out.handle, self.controls.volume) };
            }
        }
    }

    pub fn set_volume(&mut self, level: f32) {
        self.controls.volume = level.clamp(0.0, 1.0).powi(2);
        self.update();
    }

    pub fn set_balance(&mut self, balance: f32) {
        self.controls.balance = balance.clamp(-1.0, 1.0);
        self.update();
    }

    pub fn set_eq(&mut self, gains: &[f32; 10]) {
        self.controls.eq = *gains;
        self.update();
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Default)]
struct Dsp {
    gains: [f32; 10],
    filters: [[Biquad; 10]; 2],
}

impl Dsp {
    fn process(&mut self, controls: Controls, rate: u32, frames: &mut [f32]) {
        if self.gains != controls.eq {
            self.gains = controls.eq;
            for bank in &mut self.filters {
                for (band, f) in bank.iter_mut().enumerate() {
                    f.set_peaking(rate as f32, EQ_FREQS[band], self.gains[band]);
                }
            }
        }
        let gains = [(1.0 - controls.balance).min(1.0), (1.0 + controls.balance).min(1.0)];
        for frame in frames.as_chunks_mut::<2>().0 {
            for (c, s) in frame.iter_mut().enumerate() {
                for f in self.filters[c].iter_mut().filter(|f| f.active) {
                    *s = f.process(*s);
                }
                *s = (*s * gains[c]).clamp(-1.0, 1.0);
            }
        }
    }
}

impl Worker {
    fn run(&self) -> Result<(), &'static str> {
        let (mut decoder, rate) = Stream::open(&self.path)?;
        let handle = unsafe { hs_output(rate) };
        if handle.is_null() {
            return Err("Audio output unavailable");
        }
        let out = Output { handle, rate, base: 0.0, tap: vec![0.0; rate as usize / 8 + 2048], written: 0 };
        {
            let mut state = self.state.lock().unwrap();
            if state.status == Status::Stopped {
                return Ok(());
            }
            unsafe {
                hs_volume(handle, state.controls.volume);
            }
            state.output = Some(out);
        }
        let mut dsp = Dsp::default();
        let mut buf = [0.0; 2048];
        let mut pending = &buf[..0];
        let mut eof = false;
        let mut fresh = true;
        loop {
            let mut state = self.state.lock().unwrap();
            let status = state.status;
            let controls = state.controls;
            let target = state.seek;
            let Some(out) = &mut state.output else { return Ok(()) };
            if let Some(secs) = target {
                // Leave the requested position visible during slow seeks.
                // A newer request supersedes this one before we restart.
                unsafe { hs_flush(handle) };
                drop(state);
                if (!fresh || secs != 0.0) && !decoder.seek((secs * rate as f64) as i64) {
                    return Err("Seek failed");
                }
                fresh = false;
                dsp = Dsp::default();
                pending = &[];
                eof = false;
                let mut state = self.state.lock().unwrap();
                if state.seek != target {
                    continue;
                }
                let Some(out) = &mut state.output else { return Ok(()) };
                out.written = 0;
                out.base = secs;
                state.seek = None;
                if state.status == Status::Playing && unsafe { hs_play(handle, true) } != 0 {
                    return Err("Audio output unavailable");
                }
                continue;
            }
            if !pending.is_empty() {
                pending = &pending[out.push(pending)..];
            }
            if eof && status == Status::Playing && out.heard() == out.written {
                if out.written == 0 && out.base == 0.0 {
                    return Err("Empty audio file");
                }
                state.event = Some(Event::Ended);
                return Ok(());
            }
            drop(state);
            if !pending.is_empty() || eof {
                std::thread::sleep(Duration::from_millis(if status == Status::Paused { 40 } else { 10 }));
                continue;
            }
            let frames = decoder.read(&mut buf);
            if frames < 0 {
                return Err("Audio decode failed");
            }
            eof = frames == 0;
            let samples = &mut buf[..frames as usize * 2];
            dsp.process(controls, rate, samples);
            pending = samples;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn balance_and_eq_apply_before_the_visualization_tap() {
        let mut dsp = Dsp::default();
        let mut c = Controls { balance: -1.0, ..Controls::default() };
        let mut stereo = [0.25, 0.25];
        dsp.process(c, 44100, &mut stereo);
        assert_eq!(stereo, [0.25, 0.0]);
        c.balance = 1.0;
        c.eq[5] = 9.0;
        stereo = [0.25, 0.25];
        dsp.process(c, 44100, &mut stereo);
        assert_eq!(stereo[0], 0.0);
        assert!(stereo[1] > 0.25);
    }

    #[test]
    #[ignore = "generated by scripts/test-playback.sh"]
    fn every_fixture_seeks_and_decodes_through_eof() {
        let dir = PathBuf::from(std::env::var_os("HEADSPACE_FIXTURES").unwrap()).join("music");
        let mut files = crate::library::Files::open(&dir).unwrap();
        let mut count = 0;
        while let Some(file) = files.next_audio() {
            let track = crate::library::read_track(file);
            assert!((track.secs - 12.0).abs() < 0.1, "{track:?}");
            let (mut decoder, rate) = Stream::open(file).unwrap();
            let test = |decoder: &mut Stream| {
                let mut buf = [0.; 2048];
                assert!(decoder.read(&mut buf) > 0);
                assert!(decoder.seek(11 * rate as i64), "seek {file:?}");
                let mut total = 0;
                loop {
                    let n = decoder.read(&mut buf);
                    assert!(n >= 0, "decode {file:?}");
                    if n == 0 {
                        break;
                    }
                    total += n;
                    assert!(total < 2 * rate as i32, "too many samples: {file:?}");
                }
                assert!((total as f32 / rate as f32 - 1.).abs() < 0.15, "{file:?}: {total} frames");
            };
            test(&mut decoder);
            if file.extension().unwrap() == "ogg" {
                let vorbis = rustb_vorbis::Vorbis::open_filename(file).unwrap();
                test(&mut Stream::Vorbis(Box::new(vorbis)));
            }
            count += 1;
        }
        assert_eq!(count, crate::library::EXTENSIONS.len() + 1);
    }

    /// Plays real files through the default output at volume 0. Run with
    /// `HEADSPACE_TEST_MUSIC=<dir> cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn plays_seeks_and_ends_on_the_real_output() {
        let dir = PathBuf::from(std::env::var("HEADSPACE_TEST_MUSIC").expect("HEADSPACE_TEST_MUSIC"));
        let mut files = Vec::new();
        let mut walk = crate::library::Files::open(&dir).unwrap();
        while let Some(path) = walk.next_audio() {
            files.push(path.to_owned());
        }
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
                if let Some(Event::Error(msg)) = engine.events() {
                    panic!("{}: {msg}", file.display());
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
