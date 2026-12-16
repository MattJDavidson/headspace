//! Finds audio files under the music folder and reads their tags, reusing a
//! cache so later launches only re-read files that changed.

use crate::config::{data_dir, write_atomic};
use lofty::config::ParseOptions;
use lofty::prelude::*;
use lofty::probe::Probe;
use rune_core::Waker;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::UNIX_EPOCH;

pub const EXTENSIONS: &[&str] = &["mp3", "flac", "m4a", "m4b", "mp4", "aac", "wav", "aif", "aiff", "ogg", "oga", "caf"];

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Track {
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub disc: u32,
    pub number: u32,
    pub secs: f32,
    pub mtime: u64,
}

impl Track {
    pub fn album_key(&self) -> String {
        format!("{} — {}", self.artist, self.album)
    }
}

pub enum ScanMsg {
    Progress(usize),
    Unchanged,
    Done(Vec<Track>),
}

#[derive(Serialize, Deserialize)]
struct Cache<P, T> {
    root: P,
    tracks: T,
}

fn cache_path() -> PathBuf {
    data_dir().join("library.json")
}

pub fn load_cache(root: &Path) -> Vec<Track> {
    std::fs::File::open(cache_path())
        .ok()
        .and_then(|file| serde_json::from_reader::<_, Cache<PathBuf, Vec<Track>>>(BufReader::new(file)).ok())
        .filter(|c| c.root == root)
        .map(|c| c.tracks)
        .unwrap_or_default()
}

fn save_cache(root: &Path, tracks: &[Track]) {
    if let Err(e) = write_atomic(&cache_path(), &Cache { root, tracks }) {
        eprintln!("could not save library cache: {e}");
    }
}

pub fn is_audio(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

fn mtime(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

pub fn read_track(path: &Path) -> Track {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut track = Track {
        path: path.to_owned(),
        title: stem,
        artist: String::from("Unknown Artist"),
        album: path.parent().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
        disc: 0,
        number: 0,
        secs: 0.0,
        mtime: mtime(path),
    };
    let parsed = Probe::open(path).map(|p| p.options(ParseOptions::new().read_cover_art(false))).and_then(|p| p.read());
    if let Ok(file) = parsed {
        track.secs = file.properties().duration().as_secs_f32();
        if let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) {
            let set = |field: &mut String, v: Option<std::borrow::Cow<'_, str>>| {
                if let Some(v) = v.filter(|v| !v.trim().is_empty()) {
                    *field = v.trim().to_owned();
                }
            };
            set(&mut track.title, tag.title());
            set(&mut track.artist, tag.artist());
            set(&mut track.album, tag.album());
            track.disc = tag.disk().unwrap_or(0);
            track.number = tag.track().unwrap_or(0);
        }
    }
    track
}

pub fn sort(tracks: &mut [Track]) {
    tracks.sort_by_cached_key(|t| {
        (t.artist.to_lowercase(), t.album.to_lowercase(), t.disc, t.number, t.title.to_lowercase())
    });
}

/// Scans `root` on a background thread.
pub fn spawn_scan(root: PathBuf, cached: Arc<Vec<Track>>, wake: Waker) -> Receiver<ScanMsg> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        // Most scans find no changes. Retain references until a new library
        // is actually needed, avoiding a second owned copy on warm launches.
        let mut known: HashMap<&Path, &Track> = cached.iter().map(|t| (t.path.as_path(), t)).collect();
        let mut unchanged = Vec::new();
        let mut tracks = Vec::new();
        for entry in walkdir::WalkDir::new(&root).follow_links(true) {
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            if !entry.file_type().is_file() || !is_audio(path) {
                continue;
            }
            match known.remove(path) {
                Some(t) if t.mtime == mtime(path) => unchanged.push(t),
                _ => tracks.push(read_track(path)),
            }
            let count = unchanged.len() + tracks.len();
            if count % 200 == 0 {
                if tx.send(ScanMsg::Progress(count)).is_err() {
                    return;
                }
                wake();
            }
        }
        if tracks.is_empty() && known.is_empty() && unchanged.len() == cached.len() {
            let _ = tx.send(ScanMsg::Unchanged);
            wake();
            return;
        }
        drop(known);
        tracks.extend(unchanged.into_iter().cloned());
        drop(cached);
        sort(&mut tracks);
        save_cache(&root, &tracks);
        let _ = tx.send(ScanMsg::Done(tracks));
        wake();
    });
    rx
}

/// Embedded artwork, or a cover image beside the file.
pub fn cover_art(path: &Path, w: usize, h: usize) -> Option<Vec<u8>> {
    if let Ok(file) = lofty::read_from_path(path)
        && let Some(tag) = file.primary_tag().or_else(|| file.first_tag())
        && let Some(pic) = tag.pictures().first()
        && let Some(cover) = crate::macos::thumbnail(pic.data(), w, h)
    {
        return Some(cover);
    }
    let dir = path.parent()?;
    for name in ["cover", "folder", "front", "Cover", "Folder", "Front"] {
        for ext in ["jpg", "jpeg", "png"] {
            if let Ok(bytes) = std::fs::read(dir.join(format!("{name}.{ext}")))
                && let Some(cover) = crate::macos::thumbnail(&bytes, w, h)
            {
                return Some(cover);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_m4b_audiobooks_by_extension() {
        assert!(is_audio(Path::new("Books/Volume 1.m4b")));
        assert!(is_audio(Path::new("Volume 2.M4B")));
        assert!(!is_audio(Path::new("Volume 2.m4b.part")));
    }
}
