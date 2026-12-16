use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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
        }
    }
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// ~/Library/Application Support/Headspace
pub fn data_dir() -> PathBuf {
    home()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Library/Application Support/Headspace")
}

/// Writes via a temporary file so a crash never leaves half a file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)
}

impl Config {
    fn path() -> PathBuf {
        data_dir().join("config.json")
    }

    pub fn load() -> Self {
        std::fs::read(Self::path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let json = serde_json::to_vec_pretty(self).expect("config serializes");
        if let Err(e) = write_atomic(&Self::path(), &json) {
            eprintln!("could not save settings: {e}");
        }
    }
}
