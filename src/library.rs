//! Finds audio files under the music folder and reads their tags, reusing a
//! cache so later launches only re-read files that changed.

use crate::config::{data_dir, filename};
use crate::task::{Task, Waker};
use dispatch::{Queue, QueuePriority};
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

pub const EXTENSIONS: &[&str] = &["mp3", "flac", "m4a", "m4b", "mp4", "aac", "wav", "aif", "aiff", "ogg", "oga", "caf"];

#[derive(Clone, Debug, PartialEq)]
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

unsafe extern "C" {
    fn hs_load_cache(path: *const c_char, root: *const c_char, tracks: *mut c_void);
    fn hs_save_cache(path: *const c_char, root: *const c_char, tracks: *const c_void, count: usize);
    fn hs_cache_row(
        file: *mut c_void,
        path: *const c_char,
        title: *const c_char,
        artist: *const c_char,
        album: *const c_char,
        disc: u32,
        number: u32,
        secs: f32,
        mtime: u64,
    ) -> bool;
}

#[unsafe(no_mangle)]
unsafe extern "C" fn hs_cached(
    tracks: *mut c_void,
    path: *const c_char,
    title: *const c_char,
    artist: *const c_char,
    album: *const c_char,
    disc: u32,
    number: u32,
    secs: f32,
    mtime: u64,
) {
    let text = |s| unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned();
    let tracks = unsafe { &mut *tracks.cast::<Vec<Track>>() };
    let mut row = Track {
        path: text(path).into(),
        title: text(title),
        artist: unsafe { CStr::from_ptr(artist) }.to_string_lossy().into(),
        album: unsafe { CStr::from_ptr(album) }.to_string_lossy().into(),
        disc,
        number,
        secs,
        mtime,
    };
    if let Some(previous) = tracks.last() {
        row.share_tags(previous);
    }
    tracks.push(row);
}

#[unsafe(no_mangle)]
unsafe extern "C" fn hs_write_track(file: *mut c_void, tracks: *const c_void, index: usize) -> bool {
    // hs_save_cache calls once for each index in the borrowed slice.
    let t = unsafe { &*tracks.cast::<Track>().add(index) };
    let text = |s: &str| CString::new(s).unwrap_or_default();
    unsafe {
        hs_cache_row(
            file,
            filename(&t.path).as_ptr(),
            text(&t.title).as_ptr(),
            text(&t.artist).as_ptr(),
            text(&t.album).as_ptr(),
            t.disc,
            t.number,
            t.secs,
            t.mtime,
        )
    }
}

pub fn load_cache(root: &Path) -> Vec<Track> {
    read_cache(&data_dir().join("library.json"), root)
}

fn read_cache(path: &Path, root: &Path) -> Vec<Track> {
    let mut tracks = Vec::new();
    unsafe { hs_load_cache(filename(path).as_ptr(), filename(root).as_ptr(), (&raw mut tracks).cast()) };
    tracks
}

fn write_cache(path: &Path, root: &Path, tracks: &[Track]) {
    unsafe { hs_save_cache(filename(path).as_ptr(), filename(root).as_ptr(), tracks.as_ptr().cast(), tracks.len()) };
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

unsafe extern "C" {
    fn hs_walk(root: *const c_char) -> *mut c_void;
    fn hs_next_file(walk: *mut c_void, modified: &mut u64) -> *const c_char;
    fn hs_end_walk(walk: *mut c_void);
    fn hs_read_tags(path: *const c_char, track: *mut c_void) -> bool;
    fn hs_vorbis_art(text: *const u8, len: usize, pixels: *mut u8, w: usize, h: usize) -> bool;
    fn hs_art(path: *const c_char, pixels: *mut u8, w: usize, h: usize) -> bool;
}

#[unsafe(no_mangle)]
unsafe extern "C" fn hs_tags(
    track: *mut c_void,
    title: *const c_char,
    artist: *const c_char,
    album: *const c_char,
    disc: u32,
    number: u32,
    secs: f64,
) {
    // hs_read_tags borrows this Track and keeps the C strings alive.
    let t = unsafe { &mut *track.cast::<Track>() };
    let set = |value: *const c_char| {
        if value.is_null() {
            return None;
        }
        let text = unsafe { CStr::from_ptr(value) }.to_string_lossy();
        (!text.trim().is_empty()).then_some(text)
    };
    if let Some(text) = set(title) {
        t.title = text.trim().to_owned();
    }
    if let Some(text) = set(artist) {
        t.artist = text.trim().into();
    }
    if let Some(text) = set(album) {
        t.album = text.trim().into();
    }
    t.number = number;
    t.disc = disc;
    if secs.is_finite() && secs > 0.0 {
        t.secs = secs as f32;
    }
}

fn is_ogg(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("ogg") || e.eq_ignore_ascii_case("oga"))
}

fn vorbis_tags(t: &mut Track) {
    if let Ok(mut decoder) = rustb_vorbis::Vorbis::open_filename(&t.path) {
        t.secs = decoder.stream_length_in_seconds();
        for (key, value) in decoder.comment_tags() {
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            let number = || value.split('/').next().unwrap_or_default().parse().unwrap_or(0);
            match key.to_ascii_uppercase().as_str() {
                "TITLE" => t.title = value.into(),
                "ALBUM" => t.album = value.into(),
                "ARTIST" => t.artist = value.into(),
                "TRACKNUMBER" => t.number = number(),
                "DISCNUMBER" => t.disc = number(),
                _ => {}
            }
        }
    }
}

pub fn read_track(path: &Path) -> Track {
    let mut track = untagged(path, mtime(path));
    read_tags(&mut track);
    track
}

fn untagged(path: &Path, modified: u64) -> Track {
    Track {
        path: path.to_owned(),
        title: path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
        artist: "Unknown Artist".into(),
        album: path.parent().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().into()).unwrap_or_default(),
        disc: 0,
        number: 0,
        secs: 0.0,
        mtime: modified,
    }
}

fn read_tags(track: &mut Track) {
    if let Ok(file) = CString::new(track.path.as_os_str().as_encoded_bytes())
        && !unsafe { hs_read_tags(file.as_ptr(), (&raw mut *track).cast()) }
        && is_ogg(&track.path)
    {
        vorbis_tags(track);
    }
}

// Keep traversal order for stable sort ties. At most eight readers work
// on disjoint slices. Small scans avoid dispatch overhead entirely.
fn parse_batch(tracks: &mut [Track]) {
    if tracks.len() < 16 {
        tracks.iter_mut().for_each(read_tags);
    } else {
        let chunk_size = tracks.len().div_ceil(8);
        let mut chunks: Vec<_> = tracks.chunks_mut(chunk_size).collect();
        Queue::global(QueuePriority::Default).for_each(&mut chunks, |chunk| chunk.iter_mut().for_each(read_tags));
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn hs_string(result: *mut c_void, text: *const c_char) {
    if !text.is_null() {
        let value = unsafe { CStr::from_ptr(text) }.to_string_lossy();
        unsafe { &mut *result.cast::<String>() }.push_str(&value);
    }
}

pub fn lowercase(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    unsafe extern "C" {
        fn hs_lowercase(bytes: *const u8, len: usize, result: *mut c_void);
    }
    let mut result = String::with_capacity(text.len());
    unsafe { hs_lowercase(text.as_ptr(), text.len(), (&raw mut result).cast()) };
    result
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
        tracks
            .sort_by_cached_key(|t| (lowercase(&t.artist), lowercase(&t.album), t.disc, t.number, lowercase(&t.title)));
    }
    for i in 1..tracks.len() {
        let (before, after) = tracks.split_at_mut(i);
        after[0].share_tags(&before[i - 1]);
    }
}

pub struct Files(*mut c_void);

impl Files {
    pub fn open(root: &Path) -> Option<Self> {
        let name = CString::new(root.as_os_str().as_bytes()).ok()?;
        let walk = unsafe { hs_walk(name.as_ptr()) };
        (!walk.is_null()).then(|| Self(walk))
    }

    #[cfg(test)]
    pub fn next_audio(&mut self) -> Option<&Path> {
        self.next_entry().map(|(path, _)| path)
    }

    fn next_entry(&mut self) -> Option<(&Path, u64)> {
        let mut modified = 0;
        loop {
            let name = unsafe { hs_next_file(self.0, &mut modified) };
            if name.is_null() {
                return None;
            }
            // The mutable borrow prevents advancing or closing the walk
            // while any path still refers to the traversal buffer.
            let bytes = unsafe { CStr::from_ptr(name) }.to_bytes();
            let path = Path::new(std::ffi::OsStr::from_bytes(bytes));
            if is_audio(path) {
                return Some((path, modified));
            }
        }
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        unsafe { hs_end_walk(self.0) }
    }
}

/// Scans `root` on a background thread.
pub fn spawn_scan(root: PathBuf, cached: Arc<Vec<Track>>, wake: Waker) -> Task<ScanMsg> {
    scan_into(root, cached, wake, data_dir().join("library.json"))
}

fn scan_into(root: PathBuf, cached: Arc<Vec<Track>>, wake: Waker, cache: PathBuf) -> Task<ScanMsg> {
    Task::start(Some(wake), move |send| {
        // Most scans find no changes. Retain references until a new library
        // is actually needed, avoiding a second owned copy on warm launches.
        let mut known: HashMap<_, _> = cached.iter().map(|t| (t.path.as_os_str(), t)).collect();
        let mut unchanged = Vec::new();
        let mut tracks = Vec::new();
        let mut parsed = 0;
        let mut files = Files::open(&root);
        while let Some((path, modified)) = files.as_mut().and_then(Files::next_entry) {
            match known.remove(path.as_os_str()) {
                Some(t) if t.mtime == modified => unchanged.push(t),
                _ => tracks.push(untagged(path, modified)),
            }
            let count = unchanged.len() + tracks.len();
            if count.is_multiple_of(200) {
                parse_batch(&mut tracks[parsed..]);
                parsed = tracks.len();
                if !send(ScanMsg::Progress(count)) {
                    return;
                }
            }
        }
        parse_batch(&mut tracks[parsed..]);
        if tracks.is_empty() && known.is_empty() && unchanged.len() == cached.len() {
            send(ScanMsg::Unchanged);
            return;
        }
        drop(known);
        tracks.extend(unchanged.into_iter().cloned());
        drop(cached);
        sort(&mut tracks);
        if let Some(dir) = cache.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        write_cache(&cache, &root, &tracks);
        send(ScanMsg::Done(tracks));
    })
}

/// Embedded artwork, or a cover image beside the file.
pub fn cover_art(path: &Path, w: usize, h: usize) -> Option<Vec<u8>> {
    if let Ok(file) = CString::new(path.as_os_str().as_encoded_bytes()) {
        let mut pixels = vec![0; w * h * 4];
        if unsafe { hs_art(file.as_ptr(), pixels.as_mut_ptr(), w, h) } {
            return Some(pixels);
        }
        if is_ogg(path)
            && let Ok(decoder) = rustb_vorbis::Vorbis::open_filename(path)
            && let Some((_, text)) =
                decoder.comment_tags().find(|(k, _)| k.eq_ignore_ascii_case("METADATA_BLOCK_PICTURE"))
            && unsafe { hs_vorbis_art(text.as_ptr(), text.len(), pixels.as_mut_ptr(), w, h) }
        {
            return Some(pixels);
        }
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
    fn adjacent_tags_are_shared_after_sort_and_cache_reload() {
        let file = std::env::temp_dir().join(format!("hs-tags-{}.json", std::process::id()));
        let root = Path::new("album");
        let mut tracks = [untagged(&root.join("b.mp3"), 0), untagged(&root.join("a.mp3"), 0)];
        sort(&mut tracks);
        write_cache(&file, root, &tracks);
        let loaded = read_cache(&file, root);
        std::fs::remove_file(file).unwrap();
        assert_eq!(loaded, tracks);
        for rows in [tracks.as_slice(), loaded.as_slice()] {
            assert!(Arc::ptr_eq(&rows[0].artist, &rows[1].artist));
            assert!(Arc::ptr_eq(&rows[0].album, &rows[1].album));
        }
    }

    #[test]
    fn scan_follows_links_skips_cycles_and_reuses_unchanged_cache() {
        use std::fs;
        use std::os::unix::fs::symlink;
        use std::time::{Duration, Instant};
        let base = std::env::temp_dir().join(format!("hs-scan-{}", std::process::id()));
        let root = base.join("music");
        let cache = base.join("library.json");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir(base.join("books")).unwrap();
        symlink("../books", root.join("linked")).unwrap();
        symlink("../music", base.join("books/cycle")).unwrap();
        fs::write(base.join("books/book.M4B"), []).unwrap();
        fs::write(root.join("ignored.txt"), []).unwrap();
        let scan = |cached| {
            let task = scan_into(root.clone(), Arc::new(cached), || {}, cache.clone());
            let start = Instant::now();
            loop {
                if let Some(msg) = task.take() {
                    break msg;
                }
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let ScanMsg::Done(tracks) = scan(Vec::new()) else { panic!("no scan result") };
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].path, root.join("linked/book.M4B"));
        assert_eq!(read_cache(&cache, &root), tracks);
        fs::remove_file(&cache).unwrap();
        assert!(matches!(scan(tracks), ScanMsg::Unchanged));
        assert!(!cache.exists());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn unicode_and_cache_round_trip() {
        assert_eq!(lowercase("Été Καφές"), "été καφές");
        let root = Path::new("/Library/Músiç");
        let tracks = vec![Track {
            path: root.join("a/b.m4a"),
            title: "β \"test\"".into(),
            album: "三".into(),
            artist: "Z".into(),
            number: 12,
            disc: 3,
            secs: 15.125,
            mtime: 1_798_888_888,
        }];
        let file = std::env::temp_dir().join(format!("hs-library-{}.json", std::process::id()));
        write_cache(&file, root, &tracks);
        assert_eq!(read_cache(&file, root), tracks);
        assert!(read_cache(&file, Path::new("/wrong")).is_empty());
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    #[ignore = "generated by scripts/test-playback.sh"]
    fn fixture_tags_and_artwork() {
        let root = PathBuf::from(std::env::var_os("HEADSPACE_FIXTURES").unwrap());
        for file in ["art/cover.flac", "art/cover.mp3", "art/cover.m4a", "music/m4b.m4b", "music/ogg.ogg"] {
            let path = root.join(file);
            let mut track = read_track(&path);
            assert_eq!((track.disc, track.number), (2, 4), "{file}");
            assert_eq!(track.title, "Chapter test");
            assert_eq!(&*track.artist, "Headspace");
            assert_eq!(&*track.album, "Test Album");
            if is_ogg(&path) {
                track.title.clear();
                vorbis_tags(&mut track);
                assert_eq!(track.title, "Chapter test");
                assert!((track.secs - 12.0).abs() < 0.1);
            } else if file.starts_with("art/") {
                assert!(cover_art(&path, 216, 159).is_some(), "{file}");
            }
        }
    }

    #[test]
    fn recognizes_m4b_audiobooks_by_extension() {
        assert!(is_audio(Path::new("Books/Volume 1.m4b")));
        assert!(is_audio(Path::new("Volume 2.M4B")));
        assert!(!is_audio(Path::new("Volume 2.m4b.part")));
    }
}
