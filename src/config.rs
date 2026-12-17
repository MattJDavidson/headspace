use std::ffi::{CStr, CString, c_char, c_void};
use std::path::{Path, PathBuf};

const RESUME_LIMIT: usize = 10;

#[derive(Clone, PartialEq)]
pub struct Resume {
    pub path: PathBuf,
    pub seconds: f64,
}

#[derive(Clone, PartialEq)]
pub struct Config {
    pub music_dir: Option<PathBuf>,
    /// 0..=100, as on the skin's slider.
    pub volume: f32,
    /// -100..=100.
    pub balance: f32,
    /// dB, -14..=14 per band.
    pub eq: [f32; 10],
    pub viz: usize,
    pub scale: f32,
    pub eq_open: bool,
    pub pl_open: bool,
    pub window_pos: Option<[f64; 2]>,
    pub always_on_top: bool,
    pub recent: Vec<Resume>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            music_dir: home().map(|h| h.join("Music")),
            volume: 80.0,
            balance: 0.0,
            eq: [0.0; 10],
            viz: 0,
            scale: 1.0,
            eq_open: false,
            pl_open: false,
            window_pos: None,
            always_on_top: false,
            recent: Vec::new(),
        }
    }
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// ~/Library/Application Support/Headspace
pub fn data_dir() -> PathBuf {
    home().unwrap_or_else(|| PathBuf::from(".")).join("Library/Application Support/Headspace")
}

#[repr(C)]
struct Settings {
    volume: f32,
    balance: f32,
    scale: f32,
    eq: [f32; 10],
    viz: u32,
    eq_open: bool,
    pl_open: bool,
    top: bool,
    x: f64,
    y: f64,
}

unsafe extern "C" {
    fn hs_load_settings(path: *const c_char, values: &mut Settings, config: *mut c_void);
    fn hs_save_settings(
        path: *const c_char,
        values: &Settings,
        music: *const c_char,
        files: *const *const c_char,
        seconds: *const f64,
        count: usize,
    );
}

pub fn filename(path: &Path) -> CString {
    CString::new(path.to_string_lossy().as_bytes()).unwrap_or_default()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn hs_music(config: *mut c_void, music: *const c_char) {
    let cfg = unsafe { &mut *config.cast::<Config>() };
    cfg.music_dir =
        (!music.is_null()).then(|| PathBuf::from(unsafe { CStr::from_ptr(music) }.to_string_lossy().as_ref()));
}

#[unsafe(no_mangle)]
unsafe extern "C" fn hs_recent(config: *mut c_void, file: *const c_char, seconds: f64) {
    let cfg = unsafe { &mut *config.cast::<Config>() };
    if cfg.recent.len() < RESUME_LIMIT && seconds > 0.0 && seconds.is_finite() {
        let path = PathBuf::from(unsafe { CStr::from_ptr(file) }.to_string_lossy().as_ref());
        cfg.recent.push(Resume { path, seconds });
    }
}

impl Config {
    fn settings(&self) -> Settings {
        let [x, y] = self.window_pos.unwrap_or([f64::NAN; 2]);
        Settings {
            volume: self.volume,
            balance: self.balance,
            scale: self.scale,
            eq: self.eq,
            viz: self.viz as u32,
            eq_open: self.eq_open,
            pl_open: self.pl_open,
            top: self.always_on_top,
            x,
            y,
        }
    }

    pub fn load() -> Self {
        Self::read(&data_dir().join("config.json"))
    }

    fn read(path: &Path) -> Self {
        let mut cfg = Self::default();
        let mut s = cfg.settings();
        unsafe { hs_load_settings(filename(path).as_ptr(), &mut s, (&raw mut cfg).cast()) };
        cfg.volume = s.volume.clamp(0.0, 100.0);
        cfg.balance = s.balance.clamp(-100.0, 100.0);
        cfg.eq = s.eq.map(|gain| gain.clamp(-14.0, 14.0));
        if matches!(s.scale, 1.0 | 1.5 | 2.0) {
            cfg.scale = s.scale;
        }
        if (s.viz as usize) < crate::viz::PRESETS.len() {
            cfg.viz = s.viz as usize;
        }
        cfg.eq_open = s.eq_open;
        cfg.pl_open = s.pl_open;
        cfg.always_on_top = s.top;
        cfg.window_pos = s.x.is_finite().then_some([s.x, s.y]);
        cfg
    }

    fn write(&self, path: &Path) {
        let music = self.music_dir.as_deref().map(filename);
        let files: Vec<_> = self.recent.iter().map(|r| filename(&r.path)).collect();
        let names: Vec<_> = files.iter().map(|f| f.as_ptr()).collect();
        let seconds: Vec<_> = self.recent.iter().map(|r| r.seconds).collect();
        unsafe {
            hs_save_settings(
                filename(path).as_ptr(),
                &self.settings(),
                music.as_ref().map_or(std::ptr::null(), |m| m.as_ptr()),
                names.as_ptr(),
                seconds.as_ptr(),
                names.len(),
            );
        }
    }

    #[cfg(test)]
    pub fn round_trip(&self) -> Self {
        let path =
            std::env::temp_dir().join(format!("hs-{}-{:?}.json", std::process::id(), std::thread::current().id()));
        self.write(&path);
        let loaded = Self::read(&path);
        std::fs::remove_file(path).unwrap();
        assert!(&loaded == self);
        loaded
    }

    pub fn resume_at(&self, path: &Path, length: f64) -> f64 {
        self.recent
            .iter()
            .find(|r| r.path == path)
            .map(|r| r.seconds)
            .filter(|&s| s > 0.0 && (length <= 0.0 || s < length))
            .unwrap_or(0.0)
    }

    /// A zero position forgets a finished or restarted file.
    pub fn remember(&mut self, path: &Path, seconds: f64) -> bool {
        if self.recent.first().is_some_and(|r| r.path == path && r.seconds == seconds) {
            return false;
        }
        let count = self.recent.len();
        self.recent.retain(|r| r.path != path);
        if seconds <= 0.0 || !seconds.is_finite() {
            return count != self.recent.len();
        }
        self.recent.insert(0, Resume { path: path.to_owned(), seconds });
        self.recent.truncate(RESUME_LIMIT);
        true
    }

    pub fn save(&self) {
        let dir = data_dir();
        let _ = std::fs::create_dir_all(&dir);
        self.write(&dir.join("config.json"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_and_optional_fields_survive_a_restart() {
        let cfg = Config {
            volume: 69.125,
            balance: -24.5,
            eq: [2.25; 10],
            viz: 3,
            scale: 1.5,
            eq_open: true,
            pl_open: true,
            window_pos: Some([-110.25, 25.75]),
            always_on_top: true,
            music_dir: Some("/音楽".into()),
            recent: vec![],
        };
        cfg.round_trip();
    }

    #[test]
    fn resume_keeps_ten_unique_paths_across_launches() {
        let path = std::env::temp_dir().join(format!("hs-default-{}.json", std::process::id()));
        std::fs::write(&path, r#"{"volume":42}"#).unwrap();
        let mut cfg = Config::read(&path);
        std::fs::remove_file(path).unwrap();
        assert_eq!(cfg.volume, 42.0);
        assert_eq!(cfg.scale, 1.0);
        let file = |i| PathBuf::from(format!("/{i}/book.m4b"));
        for i in 0..10 {
            cfg.remember(&file(i), i as f64 + 1.0);
        }
        cfg.remember(&file(0), 42.25);
        cfg.remember(&file(10), 5.0);
        let mut cfg = cfg.round_trip();
        assert_eq!(cfg.recent.len(), 10);
        assert_eq!(cfg.recent[0].path, file(10));
        assert_eq!(cfg.resume_at(&file(1), 60.0), 0.0);
        assert_eq!(cfg.resume_at(&file(0), 60.0), 42.25);
        assert_eq!(cfg.resume_at(&file(0), 40.0), 0.0);
        assert!(cfg.remember(&file(0), 0.0));
        assert_eq!(cfg.resume_at(&file(0), 60.0), 0.0);
        assert_eq!(cfg.recent.len(), 9);
    }
}
