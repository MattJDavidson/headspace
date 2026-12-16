use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const RESUME_LIMIT: usize = 10;

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Resume {
    pub path: PathBuf,
    pub seconds: f64,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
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

/// Writes via a temporary file so a crash never leaves half a file.
pub fn write_atomic(path: &Path, value: &impl Serialize, capacity: usize) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    // Serialize directly into a single write for settings and typical
    // caches. Bound the extra buffer for very large music libraries.
    if capacity <= 1024 * 1024 {
        let mut bytes = Vec::with_capacity(capacity);
        serde_json::to_writer(&mut bytes, value)?;
        std::fs::write(&tmp, bytes)?;
    } else {
        use std::io::{BufWriter, Write};
        let mut writer = BufWriter::with_capacity(256 * 1024, std::fs::File::create(&tmp)?);
        serde_json::to_writer(&mut writer, value)?;
        writer.flush()?;
    }
    std::fs::rename(tmp, path)
}

impl Config {
    fn path() -> PathBuf {
        data_dir().join("config.json")
    }

    pub fn load() -> Self {
        let mut cfg: Self =
            std::fs::read(Self::path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        cfg.recent.truncate(RESUME_LIMIT);
        cfg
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
        if let Err(e) = write_atomic(&Self::path(), self, 4096) {
            eprintln!("could not save settings: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_writers_replace_only_complete_json() {
        let dir = std::env::temp_dir().join(format!("headspace-json-{}", std::process::id()));
        let path = dir.join("test.json");
        let invalid = std::collections::HashMap::from([((1, 2), 3)]);
        for capacity in [4096, 2 * 1024 * 1024] {
            write_atomic(&path, &capacity, capacity).unwrap();
            assert!(write_atomic(&path, &invalid, capacity).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), capacity.to_string());
        }
        std::fs::remove_file(path.with_extension("tmp")).unwrap();
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn resume_keeps_ten_unique_paths_across_launches() {
        let mut cfg: Config = serde_json::from_str(r#"{"volume":42}"#).unwrap();
        let file = |i| PathBuf::from(format!("/{i}/book.m4b"));
        for i in 0..10 {
            cfg.remember(&file(i), i as f64 + 1.0);
        }
        cfg.remember(&file(0), 42.25);
        cfg.remember(&file(10), 5.0);
        let mut cfg: Config = serde_json::from_slice(&serde_json::to_vec(&cfg).unwrap()).unwrap();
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
