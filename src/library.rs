//! Finds audio files under the music folder and reads their tags, reusing a
//! cache so later launches only re-read files that changed.

use crate::config::{data_dir, filename};
use crate::task::{Task, Waker};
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
    tracks.push(Track {
        path: text(path).into(),
        title: text(title),
        artist: text(artist),
        album: text(album),
        disc,
        number,
        secs,
        mtime,
    });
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
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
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
    fn hs_next_file(walk: *mut c_void) -> *const c_char;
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
    for (slot, value) in [(&mut t.title, title), (&mut t.artist, artist), (&mut t.album, album)] {
        if !value.is_null() {
            let text = unsafe { CStr::from_ptr(value) }.to_string_lossy();
            if !text.trim().is_empty() {
                *slot = text.trim().to_owned();
            }
        }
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
    if let Ok(file) = CString::new(path.as_os_str().as_encoded_bytes())
        && !unsafe { hs_read_tags(file.as_ptr(), (&raw mut track).cast()) }
        && is_ogg(path)
    {
        vorbis_tags(&mut track);
    }
    track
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
    tracks.sort_by_cached_key(|t| (lowercase(&t.artist), lowercase(&t.album), t.disc, t.number, lowercase(&t.title)));
}

pub struct Files(*mut c_void);

impl Files {
    pub fn open(root: &Path) -> Option<Self> {
        let name = CString::new(root.as_os_str().as_bytes()).ok()?;
        let walk = unsafe { hs_walk(name.as_ptr()) };
        (!walk.is_null()).then(|| Self(walk))
    }

    pub fn next_audio(&mut self) -> Option<&Path> {
        loop {
            let name = unsafe { hs_next_file(self.0) };
            if name.is_null() {
                return None;
            }
            // The mutable borrow prevents advancing or closing the walk
            // while any path still refers to the traversal buffer.
            let bytes = unsafe { CStr::from_ptr(name) }.to_bytes();
            let path = Path::new(std::ffi::OsStr::from_bytes(bytes));
            if is_audio(path) {
                return Some(path);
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
        let mut known: HashMap<&Path, &Track> = cached.iter().map(|t| (t.path.as_path(), t)).collect();
        let mut unchanged = Vec::new();
        let mut tracks = Vec::new();
        let mut files = Files::open(&root);
        while let Some(path) = files.as_mut().and_then(Files::next_audio) {
            match known.remove(path) {
                Some(t) if t.mtime == mtime(path) => unchanged.push(t),
                _ => tracks.push(read_track(path)),
            }
            let count = unchanged.len() + tracks.len();
            if count.is_multiple_of(200) && !send(ScanMsg::Progress(count)) {
                return;
            }
        }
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
            assert_eq!(track.artist, "Headspace");
            assert_eq!(track.album, "Test Album");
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
