//! Finds audio files under the music folder and reads their tags, reusing a
//! cache so later launches only re-read files that changed.

use crate::config::{data_dir, write_atomic};
use lofty::config::ParseOptions;
use lofty::prelude::*;
use lofty::probe::Probe;
use rune_core::Waker;
use serde::de::{Deserializer, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::UNIX_EPOCH;

pub const EXTENSIONS: &[&str] = &["mp3", "flac", "m4a", "m4b", "mp4", "aac", "wav", "aif", "aiff", "ogg", "oga", "caf"];

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Track {
    pub path: PathBuf,
    pub title: String,
    pub artist: Arc<str>,
    pub album: Arc<str>,
    pub disc: u32,
    pub number: u32,
    pub secs: f32,
    pub mtime: u64,
}

impl Track {
    // Both the cache and the live index are sorted by artist and album.
    fn share_tags(&mut self, previous: &Track) {
        if self.artist == previous.artist {
            self.artist = previous.artist.clone();
        }
        if self.album == previous.album {
            self.album = previous.album.clone();
        }
    }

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

// Coalesce repeated strings while reading. Waiting until the whole JSON
// array is decoded would still allocate two strings per track at peak.
struct CachedTracks(Vec<Track>);

impl<'de> Deserialize<'de> for CachedTracks {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Tracks;

        impl<'de> Visitor<'de> for Tracks {
            type Value = CachedTracks;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an array of cached tracks")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<CachedTracks, A::Error> {
                let mut tracks = Vec::new();
                while let Some(mut track) = seq.next_element::<Track>()? {
                    if let Some(previous) = tracks.last() {
                        track.share_tags(previous);
                    }
                    tracks.push(track);
                }
                Ok(CachedTracks(tracks))
            }
        }

        deserializer.deserialize_seq(Tracks)
    }
}

fn cache_path() -> PathBuf {
    data_dir().join("library.json")
}

pub fn load_cache(root: &Path) -> Vec<Track> {
    std::fs::read(cache_path())
        .ok()
        .and_then(|file| serde_json::from_slice::<Cache<PathBuf, CachedTracks>>(&file).ok())
        .filter(|c| c.root == root)
        .map(|c| c.tracks.0)
        .unwrap_or_default()
}

fn save_cache(root: &Path, tracks: &[Track]) {
    if let Err(e) = write_atomic(&cache_path(), &Cache { root, tracks }, 256 * tracks.len()) {
        eprintln!("could not save library cache: {e}");
    }
}

pub fn is_audio(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.iter().any(|ext| e.eq_ignore_ascii_case(ext)))
}

fn mtime(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

// Lofty seeks back to headers and skips forward one frame at a time
// (especially ADTS). BufReader::seek discards the buffer on *every* seek.
// Track the logical position so nearby seeks can use seek_relative instead.
struct TagReader {
    file: BufReader<File>,
    pos: u64,
}

impl Read for TagReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(buf)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for TagReader {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let dest = match from {
            SeekFrom::Start(pos) => Some(pos),
            SeekFrom::Current(delta) => self.pos.checked_add_signed(delta),
            SeekFrom::End(_) => None,
        };
        if let Some(pos) = dest
            && let Ok(delta) = i64::try_from(pos as i128 - self.pos as i128)
        {
            self.file.seek_relative(delta)?;
            self.pos = pos;
        } else {
            self.pos = self.file.seek(from)?;
        }
        Ok(self.pos)
    }
}

pub fn read_track(path: &Path) -> Track {
    read_at(path, mtime(path))
}

fn read_at(path: &Path, modified: u64) -> Track {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut track = Track {
        path: path.to_owned(),
        title: stem,
        artist: "Unknown Artist".into(),
        album: path.parent().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().into()).unwrap_or_default(),
        disc: 0,
        number: 0,
        secs: 0.0,
        mtime: modified,
    };
    if let Some(kind) = lofty::file::FileType::from_path(path)
        && let Ok(source) = File::open(path)
        && let Ok(file) = Probe::with_file_type(TagReader { file: BufReader::new(source), pos: 0 }, kind)
            .options(ParseOptions::new().read_cover_art(false))
            .read()
    {
        track.secs = file.properties().duration().as_secs_f32();
        if let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) {
            if let Some(v) = tag.title().filter(|s| !s.trim().is_empty()) {
                track.title = v.trim().to_owned();
            }
            if let Some(v) = tag.artist().filter(|s| !s.trim().is_empty()) {
                track.artist = v.trim().into();
            }
            if let Some(v) = tag.album().filter(|s| !s.trim().is_empty()) {
                track.album = v.trim().into();
            }
            track.disc = tag.disk().unwrap_or(0);
            track.number = tag.track().unwrap_or(0);
        }
    }
    track
}

pub fn sort(tracks: &mut [Track]) {
    // Store short ASCII keys inline. Fall back to the Unicode ordering for
    // the whole slice if any field needs more space or case mapping.
    if tracks.iter().all(|t| {
        [t.artist.as_ref(), &t.album, &t.title]
            .iter()
            .all(|s| s.len() <= 16 && s.is_ascii() && !s.as_bytes().contains(&0))
    }) {
        let key = |s: &str| {
            let mut bytes = [0; 16];
            bytes[..s.len()].copy_from_slice(s.as_bytes());
            bytes.make_ascii_lowercase();
            u128::from_be_bytes(bytes)
        };
        tracks.sort_by_cached_key(|t| (key(&t.artist), key(&t.album), t.disc, t.number, key(&t.title)));
    } else {
        tracks.sort_by_cached_key(|t| {
            (t.artist.to_lowercase(), t.album.to_lowercase(), t.disc, t.number, t.title.to_lowercase())
        });
    }
    for i in 1..tracks.len() {
        let (before, after) = tracks.split_at_mut(i);
        after[0].share_tags(&before[i - 1]);
    }
}

// Parse only cache misses, in bounded batches. Joining in traversal order
// keeps the stable sort's tie-breaking and limits work after cancellation.
fn parse_batch(pending: &mut Vec<(PathBuf, u64)>, tracks: &mut Vec<Track>) {
    if pending.is_empty() {
        return;
    }
    let workers = std::thread::available_parallelism().map_or(1, usize::from).min(8);
    let parse = |batch: &[(PathBuf, u64)]| batch.iter().map(|(p, mtime)| read_at(p, *mtime)).collect::<Vec<_>>();
    if pending.len() < 16 || workers == 1 {
        tracks.extend(parse(pending));
    } else {
        std::thread::scope(|scope| {
            let jobs: Vec<_> = pending
                .chunks(pending.len().div_ceil(workers))
                .map(|chunk| scope.spawn(move || parse(chunk)))
                .collect();
            for job in jobs {
                tracks.extend(job.join().unwrap());
            }
        });
    }
    pending.clear();
}

/// Scans `root` on a background thread.
pub fn spawn_scan(root: PathBuf, cached: Arc<Vec<Track>>, wake: Waker) -> Receiver<ScanMsg> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        // Most scans find no changes. Retain references until a new library
        // is actually needed, avoiding a second owned copy on warm launches.
        // Directory paths come from the same walk on both scans. Compare
        // their exact bytes, avoiding component normalization on each hit.
        let mut known: HashMap<_, _> = cached.iter().map(|t| (t.path.as_os_str(), t)).collect();
        let mut unchanged = Vec::new();
        let mut tracks = Vec::new();
        let mut pending = Vec::new();
        for entry in walkdir::WalkDir::new(&root).follow_links(true) {
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            if !entry.file_type().is_file() || !is_audio(path) {
                continue;
            }
            let modified = mtime(path);
            match known.remove(path.as_os_str()) {
                Some(t) if t.mtime == modified => unchanged.push(t),
                _ => pending.push((entry.into_path(), modified)),
            }
            let count = unchanged.len() + tracks.len() + pending.len();
            if count % 200 == 0 {
                parse_batch(&mut pending, &mut tracks);
                if tx.send(ScanMsg::Progress(count)).is_err() {
                    return;
                }
                wake();
            }
        }
        parse_batch(&mut pending, &mut tracks);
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
    fn short_keys_and_unicode_fallback_preserve_order_and_ties() {
        for extra in ["sixteen asciis!!", "Älbum", "longer than sixteen", "nul\0byte"] {
            let mut tracks: Vec<_> = ["Ab", "ab", "AB", "a", "", "aB", "abc", extra]
                .into_iter()
                .enumerate()
                .map(|(i, title)| Track {
                    path: i.to_string().into(),
                    title: title.into(),
                    artist: if i % 2 == 0 { "Alice" } else { "ALICE" }.into(),
                    album: "One".into(),
                    disc: 1,
                    number: (i % 3) as u32,
                    secs: 1.,
                    mtime: 0,
                })
                .collect();
            let mut reference = tracks.clone();
            reference.sort_by_cached_key(|t| {
                (t.artist.to_lowercase(), t.album.to_lowercase(), t.disc, t.number, t.title.to_lowercase())
            });
            sort(&mut tracks);
            assert!(tracks.iter().zip(reference).all(|(a, b)| a.path == b.path));
        }
    }

    #[test]
    fn buffered_tag_reader_tracks_relative_and_absolute_position() {
        let data = include_bytes!("../skin/head.bmp");
        let file = File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/skin/head.bmp")).unwrap();
        let mut reader = TagReader { file: BufReader::with_capacity(64, file), pos: 0 };
        for (seek, pos) in [
            (SeekFrom::Start(12), 12),
            (SeekFrom::Current(-3), 13),
            (SeekFrom::Start(512), 512),
            (SeekFrom::End(-4), data.len() - 4),
        ] {
            assert_eq!(reader.seek(seek).unwrap(), pos as u64);
            let mut bytes = [0; 4];
            reader.read_exact(&mut bytes).unwrap();
            assert_eq!(bytes, data[pos..pos + 4]);
            assert_eq!(reader.stream_position().unwrap(), (pos + 4) as u64);
        }
    }

    #[test]
    fn adjacent_tags_are_shared_without_changing_cache_data() {
        let tracks = [read_track(Path::new("album/a.mp3")), read_track(Path::new("album/b.mp3"))];
        let json = serde_json::to_vec(&tracks).unwrap();
        let CachedTracks(loaded) = serde_json::from_slice(&json).unwrap();
        assert!(Arc::ptr_eq(&loaded[0].artist, &loaded[1].artist));
        assert!(Arc::ptr_eq(&loaded[0].album, &loaded[1].album));
        assert_eq!(json, serde_json::to_vec(&loaded).unwrap());
    }

    #[test]
    fn recognizes_m4b_audiobooks_by_extension() {
        assert!(is_audio(Path::new("Books/Volume 1.m4b")));
        assert!(is_audio(Path::new("Volume 2.M4B")));
        assert!(!is_audio(Path::new("Volume 2.m4b.part")));
    }
}
