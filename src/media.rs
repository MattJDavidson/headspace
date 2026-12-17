//! MediaPlayer delivers remote commands on the AppKit thread.
use crate::audio::Status;
use crate::library::Track;
use std::ffi::{CString, c_char};

pub enum MediaKey {
    Play,
    Pause,
    PlayPause,
    Next,
    Previous,
    Stop,
    Seek(f64),
    Skip(f64),
}

unsafe extern "C" {
    fn hs_track(title: *const c_char, artist: *const c_char, album: *const c_char, duration: f32);
    fn hs_playback(playing: bool, stopped: bool, position: f64);
}

pub struct Media;

impl Media {
    pub fn set_track(&mut self, t: &Track) {
        let text = |s: &str| CString::new(s).unwrap_or_default();
        unsafe { hs_track(text(&t.title).as_ptr(), text(&t.artist).as_ptr(), text(&t.album).as_ptr(), t.secs) };
    }

    pub fn set_state(&mut self, status: Status, position: f64) {
        unsafe { hs_playback(status == Status::Playing, status == Status::Stopped, position) };
    }
}
