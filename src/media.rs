//! Now Playing and the media keys while another app is in front, through macOS's
//! remote command centre.

use crate::audio::Status;
use crate::library::Track;
use rune_core::{MediaKey, Waker};
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

pub enum Command {
    Key(MediaKey),
    SeekTo(f64),
}

pub struct Media {
    controls: MediaControls,
    events: Receiver<MediaControlEvent>,
}

impl Media {
    pub fn new(waker: Waker) -> Option<Self> {
        let config = PlatformConfig { display_name: "Headspace", dbus_name: "headspace", hwnd: None };
        let mut controls = MediaControls::new(config).ok()?;
        let (tx, rx) = channel();
        controls
            .attach(move |event| {
                let _ = tx.send(event);
                waker();
            })
            .ok()?;
        Some(Self { controls, events: rx })
    }

    pub fn events(&self) -> Vec<Command> {
        self.events
            .try_iter()
            .filter_map(|e| {
                Some(match e {
                    MediaControlEvent::Play => Command::Key(MediaKey::Play),
                    MediaControlEvent::Pause => Command::Key(MediaKey::Pause),
                    MediaControlEvent::Toggle => Command::Key(MediaKey::PlayPause),
                    MediaControlEvent::Next => Command::Key(MediaKey::Next),
                    MediaControlEvent::Previous => Command::Key(MediaKey::Previous),
                    MediaControlEvent::Stop => Command::Key(MediaKey::Stop),
                    MediaControlEvent::SetPosition(MediaPosition(p)) => Command::SeekTo(p.as_secs_f64()),
                    _ => return None,
                })
            })
            .collect()
    }

    pub fn set_track(&mut self, t: &Track) {
        let _ = self.controls.set_metadata(MediaMetadata {
            title: Some(&t.title),
            artist: Some(&t.artist),
            album: Some(&t.album),
            cover_url: None,
            duration: (t.secs > 0.0).then(|| Duration::from_secs_f32(t.secs)),
        });
    }

    pub fn set_state(&mut self, status: Status, position: f64) {
        let progress = Some(MediaPosition(Duration::from_secs_f64(position.max(0.0))));
        let _ = self.controls.set_playback(match status {
            Status::Playing => MediaPlayback::Playing { progress },
            Status::Paused => MediaPlayback::Paused { progress },
            Status::Stopped => MediaPlayback::Stopped,
        });
    }
}
