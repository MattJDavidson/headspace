//! The player's state, what each control does, and the poll loop that keeps the
//! seek bar, visualization and click-through current.

use crate::audio::{Engine, Event, Status};
use crate::chapters::{self, Chapter};
use crate::config::Config;
use crate::dsp::{Analyzer, FFT_SIZE};
use crate::layout::{self, Geo, Hit};
use crate::library::{self, ScanMsg, Track};
use crate::list::{List, Mode, Row};
use crate::macos::{Action, Phase};
use crate::media;
use crate::skin::Skin;
use crate::viz::{self, Viz};
use rune_core::{Key, KeyEvent, MediaKey, Waker};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

// Event handlers also need a current timestamp after an arbitrarily long
// idle period, when the window has no timer running.
pub fn now() -> f64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

const FRAME: f64 = 1.0 / 30.0;
const NOTICE_SECS: f64 = 4.0;

#[derive(PartialEq, Clone)]
pub struct Notice {
    pub title: String,
    pub detail: String,
    /// Clock time it fades; infinite for hints that stay until something plays.
    pub until: f64,
}

pub struct State {
    pub skin: Skin,
    pub painted: Option<crate::view::Painted>,
    pub cfg: Config,
    save_due: Option<f64>,
    pub engine: Engine,
    pub library: Arc<Vec<Track>>,
    scan: Option<Receiver<ScanMsg>>,
    pub scanning: Option<usize>,
    pub queue: Vec<usize>,
    /// Position in `queue`.
    pub current: Option<usize>,
    pub list: List,
    pub vis_open: bool,
    eq_closing: Option<f64>,
    pl_closing: Option<f64>,
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
    pub seek_preview: Option<f32>,
    pub position: f64,
    pub chapters: Vec<Chapter>,
    chapter_rx: Option<Receiver<Vec<Chapter>>>,
    pub viz: Viz,
    pub screen_dirty: bool,
    pub seek_dirty: bool,
    analyzer: Analyzer,
    wave: Vec<f32>,
    last_frame: f64,
    viz_dirty: bool,
    pub notice: Option<Notice>,
    waker: Option<Waker>,
    covers: Option<Receiver<Option<Vec<u8>>>>,
    wheel: f32,
    media: Option<media::Media>,
}

impl State {
    pub fn new(cfg: Config) -> Self {
        let skin = Skin::load();
        let viz = Viz::new(skin.screen);
        let library = cfg.music_dir.as_deref().map(library::load_cache).unwrap_or_default();
        let mut engine = Engine::new();
        engine.set_volume(cfg.volume / 100.0);
        engine.set_balance(cfg.balance / 100.0);
        engine.set_eq(&cfg.eq);
        let mut s = Self {
            skin,
            painted: None,
            cfg,
            save_due: None,
            engine,
            library: Arc::new(library),
            scan: None,
            scanning: None,
            queue: Vec::new(),
            current: None,
            list: List::new(),
            vis_open: false,
            eq_closing: None,
            pl_closing: None,
            hover: None,
            pressed: None,
            seek_preview: None,
            position: 0.0,
            chapters: Vec::new(),
            chapter_rx: None,
            screen_dirty: true,
            seek_dirty: true,
            viz,
            analyzer: Analyzer::new(),
            wave: vec![0.0; FFT_SIZE],
            last_frame: 0.0,
            viz_dirty: true,
            notice: None,
            waker: None,
            covers: None,
            wheel: 0.0,
            media: None,
        };
        s.list.rebuild(&s.library, &s.queue);
        s.hint();
        s
    }

    pub fn setup(&mut self, waker: Waker) {
        self.engine.set_waker(waker.clone());
        self.waker = Some(waker);
        self.rescan();
    }

    pub fn connect_media(&mut self) {
        self.media = self.waker.clone().and_then(media::Media::new);
    }

    pub fn scale(&self) -> f32 {
        self.cfg.scale
    }

    pub fn show_eq(&self) -> bool {
        self.cfg.eq_open || self.eq_closing.is_some()
    }

    pub fn show_playlist(&self) -> bool {
        self.cfg.pl_open || self.pl_closing.is_some()
    }

    pub fn geo(&self) -> Geo {
        Geo {
            eq_open: self.cfg.eq_open,
            pl_open: self.cfg.pl_open,
            vis_open: self.vis_open,
            playing: self.engine.status == Status::Playing,
        }
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        let k = self.scale();
        layout::hit_test(&self.skin, self.geo(), x / k, y / k)
    }

    pub fn current_track(&self) -> Option<&Track> {
        self.current.and_then(|q| self.queue.get(q)).and_then(|&i| self.library.get(i))
    }

    pub fn current_index(&self) -> Option<usize> {
        self.current.and_then(|q| self.queue.get(q).copied())
    }

    /// 0..=1 through the current track.
    pub fn progress(&self) -> f32 {
        match self.current_track() {
            Some(t) if t.secs > 0.0 => (self.position / t.secs as f64).clamp(0.0, 1.0) as f32,
            _ => 0.0,
        }
    }

    fn changed_settings(&mut self) {
        self.save_due = Some(now() + 1.0);
        if let Some(w) = &self.waker {
            w();
        }
    }

    fn hint(&mut self) {
        if self.current.is_some() {
            return;
        }
        let (title, detail) = match (self.library.is_empty(), self.scanning) {
            (_, Some(n)) => ("Scanning…".to_owned(), format!("{n} tracks found")),
            (true, None) => ("No music found".to_owned(), "Right-click to choose a folder".to_owned()),
            (false, None) => (format!("{} tracks", self.library.len()), "Press play".to_owned()),
        };
        self.notice = Some(Notice { title, detail, until: f64::INFINITY });
    }

    // Library.

    pub fn rescan(&mut self) {
        let (Some(dir), Some(waker)) = (self.cfg.music_dir.clone(), self.waker.clone()) else { return };
        self.scanning = Some(0);
        self.scan = Some(library::spawn_scan(dir, self.library.clone(), waker));
        self.hint();
    }

    pub fn set_music_dir(&mut self, dir: PathBuf) {
        if self.cfg.music_dir.as_ref() != Some(&dir) {
            self.stop();
            self.cfg.music_dir = Some(dir);
            self.library = Arc::default();
            self.queue.clear();
            self.current = None;
            self.list.set_mode(Mode::All);
            self.list.rebuild(&self.library, &self.queue);
            self.changed_settings();
        }
        self.rescan();
    }

    fn take_library(&mut self, mut tracks: Vec<Track>) {
        // A Resume selection or a file dropped during the initial scan may
        // be outside the music folder. Keep it playable across that scan.
        if let Some(track) = self.current_track()
            && self.cfg.music_dir.as_ref().is_some_and(|root| !track.path.starts_with(root))
            && !tracks.iter().any(|t| t.path == track.path)
        {
            tracks.push(track.clone());
        }
        if !self.queue.is_empty() {
            let index: std::collections::HashMap<&Path, usize> =
                tracks.iter().enumerate().map(|(i, t)| (t.path.as_path(), i)).collect();
            let current = self.current;
            self.current = None;
            let mut kept = 0;
            for pos in 0..self.queue.len() {
                let path = &self.library[self.queue[pos]].path;
                if let Some(&new) = index.get(path.as_path()) {
                    self.queue[kept] = new;
                    if current == Some(pos) {
                        self.current = Some(kept);
                    }
                    kept += 1;
                }
            }
            self.queue.truncate(kept);
        }
        self.library = Arc::new(tracks);
        self.list.rebuild(&self.library, &self.queue);
    }

    // Playback.

    fn remember_position(&mut self) {
        if self.engine.status != Status::Stopped
            && let Some(path) = self.engine.path()
            && self.cfg.remember(path, self.engine.position())
        {
            self.changed_settings();
        }
    }

    fn play_at(&mut self, queue_pos: usize) {
        let Some(&index) = self.queue.get(queue_pos) else { return };
        let Some(track) = self.library.get(index) else { return };
        // Save the destination before an eleventh file can evict it.
        let start = if self.engine.status != Status::Stopped && self.engine.path() == Some(&track.path) {
            self.engine.position()
        } else {
            self.cfg.resume_at(&track.path, track.secs as f64)
        };
        self.remember_position();
        let track = &self.library[index];
        self.current = Some(queue_pos);
        self.position = start;
        self.engine.open(&track.path, self.position);
        self.chapters = Vec::new();
        self.chapter_rx = chapters::load(track, self.waker.clone());
        self.notice =
            Some(Notice { title: track.title.clone(), detail: track.artist.to_string(), until: now() + NOTICE_SECS });
        if let Some(m) = self.media.as_mut() {
            m.set_track(track);
        }
        self.sync_media();
        self.load_cover();
        if self.list.mode == Mode::Queue {
            self.list.rebuild(&self.library, &self.queue);
        }
    }

    // Each request owns its receiver. Switching tracks or presets drops the
    // old receiver so a late image can never replace the new track's art.
    fn load_cover(&mut self) {
        self.covers = None;
        self.viz_dirty = true;
        self.viz.set_cover(None);
        if self.cfg.viz != viz::ALBUM_ART || self.engine.status == Status::Stopped {
            return;
        }
        let Some(track) = self.current_track() else { return };
        let path = track.path.clone();
        let (tx, rx) = channel();
        let waker = self.waker.clone();
        let screen = self.skin.screen;
        std::thread::spawn(move || {
            let cover = library::cover_art(&path, screen.w, screen.h);
            if tx.send(cover).is_ok()
                && let Some(w) = waker
            {
                w();
            }
        });
        self.covers = Some(rx);
    }

    fn set_viz(&mut self, preset: usize) {
        self.cfg.viz = preset;
        self.load_cover();
        self.changed_settings();
    }

    /// Queues what the list shows and plays from `row`.
    fn activate_row(&mut self, row: usize) {
        let Some(&target) = self.list.rows.get(row) else { return };
        match target {
            Row::Track(index) => {
                if self.list.mode != Mode::Queue {
                    self.queue = self.list.tracks();
                }
                if let Some(pos) = self.queue.iter().position(|&i| i == index) {
                    self.play_at(pos);
                }
            }
            Row::Album { first, .. } => {
                let key = self.library[first].album_key();
                self.list.set_mode(Mode::Album(key));
                self.list.rebuild(&self.library, &self.queue);
            }
        }
    }

    pub fn toggle_play(&mut self) {
        match self.engine.status {
            Status::Playing => self.pause(),
            Status::Paused => self.resume(),
            Status::Stopped => self.play(),
        }
    }

    fn play(&mut self) {
        match self.engine.status {
            Status::Paused => self.resume(),
            Status::Playing => {}
            Status::Stopped => {
                if let Some(q) = self.current {
                    self.play_at(q);
                } else if let Some(row) = self.list.selected {
                    self.activate_row(row);
                } else if !self.library.is_empty() {
                    if self.queue.is_empty() {
                        self.queue = (0..self.library.len()).collect();
                    }
                    self.play_at(0);
                }
            }
        }
    }

    fn pause(&mut self) {
        self.engine.pause();
        self.remember_position();
        self.sync_media();
    }

    fn resume(&mut self) {
        self.engine.resume();
        self.sync_media();
    }

    fn resume_file(&mut self, path: &Path) {
        if self.engine.path() == Some(path) && self.engine.status != Status::Stopped {
            self.resume();
        } else if !path.is_file() {
            self.notice = Some(Notice {
                title: "File unavailable".into(),
                detail: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                until: now() + NOTICE_SECS,
            });
        } else if let Some(pos) = self.queue.iter().position(|&i| self.library[i].path == path) {
            self.play_at(pos);
        } else {
            self.drop_files(&[path.to_owned()]);
        }
    }

    fn stop(&mut self) {
        self.remember_position();
        self.engine.stop();
        self.position = 0.0;
        self.chapters = Vec::new();
        self.chapter_rx = None;
        self.load_cover();
        self.sync_media();
    }

    fn next_track(&mut self) {
        match self.current {
            Some(q) if q + 1 < self.queue.len() => self.play_at(q + 1),
            _ => self.stop(),
        }
    }

    pub fn current_chapter(&self) -> Option<usize> {
        chapters::current(&self.chapters, self.position)
    }

    fn show_chapter(&mut self) {
        if let Some(i) = self.current_chapter() {
            let book = self.current_track().map_or("", |t| &t.title);
            self.notice = Some(Notice {
                title: self.chapters[i].title.clone(),
                detail: format!("{} / {}  ·  {book}", i + 1, self.chapters.len()),
                until: now() + NOTICE_SECS,
            });
        }
    }

    fn next(&mut self) {
        let next = self.current_chapter().map_or(0, |i| i + 1);
        if let Some(c) = self.chapters.get(next) {
            self.seek_to(c.start.as_secs_f64());
        } else {
            self.next_track();
        }
    }

    fn prev(&mut self) {
        if let Some(i) = self.current_chapter()
            && i > 0
        {
            self.seek_to(self.chapters[i - 1].start.as_secs_f64());
            return;
        }
        match self.current {
            Some(q) if self.position < 3.0 && q > 0 => self.play_at(q - 1),
            Some(_) => self.seek_to(0.0),
            None => {}
        }
    }

    fn seek_to(&mut self, secs: f64) {
        let Some(len) = self.current_track().map(|t| t.secs as f64) else { return };
        let secs = if len > 0.0 && secs >= len { (len - 0.5).max(0.0) } else { secs.max(0.0) };
        if self.engine.status == Status::Stopped
            && let Some(q) = self.current
        {
            self.play_at(q);
        }
        let old = self.current_chapter();
        self.engine.seek(secs);
        self.seek_dirty = true;
        self.position = secs;
        if self.current_chapter() != old {
            self.show_chapter();
        }
        if self.engine.status == Status::Paused || secs == 0.0 {
            self.remember_position();
        }
        self.sync_media();
    }

    fn sync_media(&mut self) {
        let (status, pos) = (self.engine.status, self.position);
        if let Some(m) = self.media.as_mut() {
            m.set_state(status, pos);
        }
    }

    // Equalizer drawer.

    fn slide(&mut self, hit: Hit, x: f32, y: f32) {
        let k = self.scale();
        let (x, y) = (x / k - self.geo().eq_x() - layout::EQ_VIEW.0, y / k - layout::EAR_Y - layout::EQ_VIEW.1);
        let h = |left: f32| layout::value_at(layout::H_SLIDER_W, 9.0, layout::SLIDER_BORDER, x - left);
        match hit {
            Hit::Balance => {
                let mut b = h(layout::BALANCE.0) * 200.0 - 100.0;
                if b.abs() < 6.0 {
                    b = 0.0;
                }
                self.cfg.balance = b;
                self.engine.set_balance(b / 100.0);
            }
            Hit::Volume => {
                self.cfg.volume = h(layout::VOLUME.0) * 100.0;
                self.engine.set_volume(self.cfg.volume / 100.0);
            }
            Hit::Band(band) => {
                let t = 1.0 - layout::value_at(layout::BAND_H, 11.0, layout::SLIDER_BORDER, y - layout::BAND0.1);
                let mut gain = t * 28.0 - 14.0;
                if gain.abs() < 0.8 {
                    gain = 0.0;
                }
                self.cfg.eq[band as usize] = gain;
                self.engine.set_eq(&self.cfg.eq);
            }
            _ => return,
        }
        self.changed_settings();
    }

    fn set_volume(&mut self, v: f32) {
        self.cfg.volume = v.clamp(0.0, 100.0);
        self.engine.set_volume(self.cfg.volume / 100.0);
        self.changed_settings();
    }

    // Input.

    fn activate(&mut self, hit: Hit) -> Action {
        match hit {
            Hit::Minimize => return Action::Minimize,
            Hit::Close => return Action::Quit,
            Hit::Prev => self.prev(),
            Hit::Play => self.play(),
            Hit::Pause => self.pause(),
            Hit::Stop => self.stop(),
            Hit::Next => self.next(),
            Hit::Vis | Hit::VizClose => self.vis_open = !self.vis_open && hit == Hit::Vis,
            Hit::VizPrev | Hit::VizNext => {
                let n = viz::PRESETS.len();
                self.set_viz(if hit == Hit::VizNext { (self.cfg.viz + 1) % n } else { (self.cfg.viz + n - 1) % n });
            }
            Hit::EqButton | Hit::EqHandle | Hit::EqClose => {
                self.cfg.eq_open = !self.cfg.eq_open;
                self.eq_closing = (!self.cfg.eq_open).then(|| now() + layout::SLIDE_SECS as f64);
                self.changed_settings();
            }
            Hit::PlButton | Hit::PlHandle | Hit::PlClose => {
                self.cfg.pl_open = !self.cfg.pl_open;
                self.pl_closing = (!self.cfg.pl_open).then(|| now() + layout::SLIDE_SECS as f64);
                self.changed_settings();
            }
            Hit::Theme => return Action::Folder,
            Hit::EqReset => {
                self.cfg.eq = [0.0; 10];
                self.engine.set_eq(&self.cfg.eq);
                self.changed_settings();
            }
            _ => {}
        }
        Action::None
    }

    pub fn drag(&mut self, phase: Phase, x: f32, y: f32, clicks: u32) -> Action {
        let hit = self.hit(x, y);
        let mut action = Action::None;
        let k = self.scale();
        match phase {
            Phase::Down => {
                self.pressed = hit;
                self.hover = hit;
                match hit {
                    Some(Hit::Drag) => {
                        self.pressed = None;
                        action = Action::Drag;
                    }
                    Some(Hit::Seek) => self.seek_preview = Some(self.seek_value(x / k)),
                    Some(h @ (Hit::Balance | Hit::Volume | Hit::Band(_))) => self.slide(h, x, y),
                    Some(Hit::Row(slot)) => {
                        let row = self.list.scroll + slot;
                        if row < self.list.rows.len() {
                            self.list.selected = Some(row);
                            if clicks >= 2 {
                                self.activate_row(row);
                            }
                        }
                    }
                    Some(Hit::ListHeader) => {
                        self.pressed = None;
                        action = Action::ListMenu;
                    }
                    _ => {}
                }
            }
            Phase::Move => match self.pressed {
                Some(Hit::Seek) => self.seek_preview = Some(self.seek_value(x / k)),
                Some(h @ (Hit::Balance | Hit::Volume | Hit::Band(_))) => self.slide(h, x, y),
                Some(_) => self.hover = hit,
                None => {}
            },
            Phase::Up => {
                match self.pressed.take() {
                    Some(Hit::Seek) => {
                        if let (Some(t), Some(len)) = (self.seek_preview.take(), self.current_track().map(|t| t.secs)) {
                            self.seek_to(t as f64 * len as f64);
                        }
                    }
                    Some(b) if b.is_button() && hit == Some(b) => action = self.activate(b),
                    _ => {}
                }
                self.seek_preview = None;
                self.hover = hit;
            }
        }
        action
    }

    fn seek_value(&self, x: f32) -> f32 {
        let w = self.skin.seek_back.w as f32;
        let thumb = self.skin.seek_thumb.normal.w as f32;
        layout::value_at(w, thumb, layout::SEEK_BORDER, x - layout::HEAD_X - layout::SEEK.0)
    }

    pub fn wheel(&mut self, dy: f32) -> bool {
        match self.hover {
            Some(Hit::Row(_) | Hit::List | Hit::ListHeader) => {
                self.wheel += dy / (layout::ROW_H * self.scale());
                let rows = self.wheel.trunc();
                if rows != 0.0 {
                    self.wheel -= rows;
                    self.list.scroll_by(-rows as isize);
                }
                true
            }
            Some(Hit::Volume) => {
                self.set_volume(self.cfg.volume + dy * 0.5);
                true
            }
            _ => false,
        }
    }

    pub fn drop_files(&mut self, paths: &[PathBuf]) {
        if let [dir] = paths
            && dir.is_dir()
        {
            return self.set_music_dir(dir.clone());
        }
        let start = self.queue.len();
        for p in paths.iter().filter(|p| library::is_audio(p)) {
            let index = match self.library.iter().position(|t| &t.path == p) {
                Some(i) => i,
                None => {
                    Arc::make_mut(&mut self.library).push(library::read_track(p));
                    self.library.len() - 1
                }
            };
            self.queue.push(index);
        }
        if self.queue.len() > start {
            self.play_at(start);
            self.list.rebuild(&self.library, &self.queue);
        }
    }

    pub fn menu(&mut self, id: &str) {
        match id {
            "rescan" => self.rescan(),
            "restart" => self.seek_to(0.0),
            "top" => {
                self.cfg.always_on_top = !self.cfg.always_on_top;
                self.changed_settings();
            }
            "queue" | "all" | "albums" => {
                self.list.set_mode(match id {
                    "queue" => Mode::Queue,
                    "albums" => Mode::Albums,
                    _ => Mode::All,
                });
                self.list.rebuild(&self.library, &self.queue);
            }
            _ => {
                if let Some(v) = id.strip_prefix("scale:").and_then(|v| v.parse().ok()) {
                    self.cfg.scale = v;
                    self.changed_settings();
                } else if let Some(i) = id.strip_prefix("viz:").and_then(|v| v.parse().ok()) {
                    self.set_viz(i);
                } else if let Some((generation, index)) = id.strip_prefix("chapter:").and_then(|v| v.split_once(':'))
                    && generation.parse().ok() == Some(self.engine.generation())
                    && let Ok(i) = index.parse::<usize>()
                    && let Some(chapter) = self.chapters.get(i)
                {
                    // The queue may have advanced while the menu was open.
                    self.seek_to(chapter.start.as_secs_f64());
                } else if let Some(path) = id.strip_prefix("resume:") {
                    self.resume_file(Path::new(path));
                }
            }
        }
    }

    fn media_key(&mut self, key: MediaKey) {
        match key {
            MediaKey::PlayPause => self.toggle_play(),
            MediaKey::Play => self.play(),
            MediaKey::Pause => self.pause(),
            MediaKey::Next => self.next(),
            MediaKey::Previous => self.prev(),
            MediaKey::Stop => self.stop(),
            MediaKey::FastForward => self.seek_to(self.position + 10.0),
            MediaKey::Rewind => self.seek_to(self.position - 10.0),
            _ => {}
        }
    }

    pub fn key(&mut self, ev: &KeyEvent) -> bool {
        let typing = self.cfg.pl_open && !self.list.search.is_empty();
        match &ev.key {
            Key::Media(m) => self.media_key(*m),
            Key::Command(_) => return false,
            Key::Text(t) if t == " " && !typing => self.toggle_play(),
            Key::Left if ev.mods.cmd => self.prev(),
            Key::Right if ev.mods.cmd => self.next(),
            Key::Left => self.seek_to(self.position - 5.0),
            Key::Right => self.seek_to(self.position + 5.0),
            Key::Up | Key::Down if self.cfg.pl_open => {
                let down = ev.key == Key::Down;
                let row = match (self.list.selected, down) {
                    (None, _) => self.list.scroll,
                    (Some(r), true) => r + 1,
                    (Some(r), false) => r.saturating_sub(1),
                };
                self.list.select(row);
            }
            Key::Up => self.set_volume(self.cfg.volume + 5.0),
            Key::Down => self.set_volume(self.cfg.volume - 5.0),
            Key::Enter if self.cfg.pl_open => {
                if let Some(row) = self.list.selected {
                    self.activate_row(row);
                }
            }
            Key::Escape if typing => {
                self.list.search.clear();
                self.list.rebuild(&self.library, &self.queue);
            }
            Key::Escape if matches!(self.list.mode, Mode::Album(_)) => {
                self.list.set_mode(Mode::Albums);
                self.list.rebuild(&self.library, &self.queue);
            }
            Key::Escape if self.vis_open => self.vis_open = false,
            Key::Backspace if typing => {
                self.list.search.pop();
                self.list.rebuild(&self.library, &self.queue);
            }
            Key::Text(t) if self.cfg.pl_open && !ev.mods.cmd && !ev.mods.ctrl => {
                self.list.search.push_str(t);
                self.list.scroll = 0;
                self.list.selected = None;
                self.list.rebuild(&self.library, &self.queue);
            }
            _ => return false,
        }
        true
    }

    pub fn moved_to(&mut self, (x, y): (f64, f64)) {
        if self.cfg.window_pos != Some([x, y]) {
            self.cfg.window_pos = Some([x, y]);
            self.changed_settings();
        }
    }

    // The frame loop.

    pub fn poll(&mut self, clock: f64, wake_at: &mut impl FnMut(f64)) -> bool {
        let mut changed = false;
        let dt = (clock - self.last_frame).clamp(0.0, 0.25) as f32;

        if let Some(rx) = &self.scan {
            for msg in rx.try_iter().collect::<Vec<_>>() {
                match msg {
                    ScanMsg::Progress(n) => self.scanning = Some(n),
                    ScanMsg::Unchanged => {
                        self.scanning = None;
                        self.scan = None;
                    }
                    ScanMsg::Done(tracks) => {
                        self.scanning = None;
                        self.scan = None;
                        self.take_library(tracks);
                    }
                }
                self.hint();
                changed = true;
            }
        }
        if let Some(rx) = &self.covers
            && let Ok(cover) = rx.try_recv()
        {
            self.viz.set_cover(cover);
            self.viz_dirty = true;
            self.covers = None;
        }
        for event in self.engine.events() {
            changed = true;
            match event {
                Event::Ended => {
                    if let Some(path) = self.engine.path()
                        && self.cfg.remember(path, 0.0)
                    {
                        self.changed_settings();
                    }
                    self.next_track();
                }
                Event::Error(msg) => {
                    let title = self.current_track().map(|t| t.title.clone()).unwrap_or_default();
                    self.notice = Some(Notice { title, detail: msg, until: clock + NOTICE_SECS });
                    self.next_track();
                }
            }
        }
        if let Some(rx) = &self.chapter_rx
            && let Ok(chapters) = rx.try_recv()
        {
            self.chapter_rx = None;
            self.chapters = chapters;
            self.show_chapter();
            changed = true;
        }
        let commands = self.media.as_ref().map(media::Media::events).unwrap_or_default();
        for command in commands {
            changed = true;
            match command {
                media::Command::Key(key) => self.media_key(key),
                media::Command::SeekTo(secs) => self.seek_to(secs),
            }
        }

        let playing = self.engine.status == Status::Playing;
        if self.engine.status != Status::Stopped {
            let pos = self.engine.position();
            let moved = (pos - self.position).abs() >= 0.5 || pos.floor() != self.position.floor();
            let old = self.current_chapter();
            self.position = pos;
            if self.current_chapter() != old {
                self.show_chapter();
                changed = true;
            }
            self.seek_dirty |= moved;
            if playing {
                wake_at(clock + 0.25);
            }
        }

        if let Some(n) = &self.notice {
            if n.until <= clock {
                self.notice = None;
                self.hint();
                changed = true;
            } else if n.until.is_finite() {
                wake_at(n.until);
            }
        }

        self.draw_viz(clock, dt, playing, wake_at);

        for deadline in [&mut self.eq_closing, &mut self.pl_closing] {
            if let Some(due) = *deadline {
                if due <= clock {
                    *deadline = None;
                    changed = true;
                } else {
                    wake_at(due);
                }
            }
        }
        if let Some(due) = self.save_due {
            if due <= clock {
                self.save_due = None;
                self.cfg.save();
            } else {
                wake_at(due);
            }
        }
        changed
    }

    fn draw_viz(&mut self, clock: f64, dt: f32, playing: bool, wake_at: &mut impl FnMut(f64)) {
        let preset = self.cfg.viz;
        let live = viz::animated(preset) && (playing || self.analyzer.bins.iter().any(|&b| b > 0.0));
        if live {
            if clock - self.last_frame >= FRAME * 0.9 {
                match self.engine.heard_samples(&mut self.wave) {
                    Some(rate) => self.analyzer.update(&self.wave, rate, dt),
                    None => self.analyzer.decay(dt),
                }
                self.viz.render(preset, &self.analyzer, dt);
                self.screen_dirty = true;
                self.last_frame = clock;
            }
            wake_at(self.last_frame + FRAME);
        } else if self.viz_dirty {
            if preset == viz::ALBUM_ART && self.engine.status != Status::Stopped {
                self.viz.render(preset, &self.analyzer, dt);
            } else {
                self.viz.clear();
            }
            self.screen_dirty = true;
        }
        self.viz_dirty = false;
    }

    pub fn save(&mut self) {
        self.remember_position();
        if self.save_due.is_some() {
            self.cfg.save();
            self.save_due = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_player() -> State {
        State::new(Config { music_dir: None, volume: 0.0, ..Config::default() })
    }

    #[test]
    fn chapter_controls_seek_in_place_and_ignore_old_menu_items() {
        let mut p = empty_player();
        let mut track = library::read_track(Path::new("book.m4b"));
        track.secs = 120.0;
        p.take_library(vec![track]);
        p.queue = vec![0];
        p.current = Some(0);
        p.engine.status = Status::Paused;
        p.chapters = [0, 20, 42].map(|s| Chapter::new(std::time::Duration::from_secs(s), format!("Part {s}"))).into();
        p.activate(Hit::Next);
        assert_eq!(p.position, 20.0);
        p.menu("chapter:0:2");
        assert_eq!(p.position, 42.0);
        p.media_key(MediaKey::Previous);
        assert_eq!(p.position, 20.0);
        p.menu("chapter:1:0");
        p.menu("chapter:0:99");
        assert_eq!(p.position, 20.0);
        assert_eq!(p.notice.as_ref().unwrap().title, "Part 20");
        assert_eq!(p.engine.status, Status::Paused);
        p.menu("restart");
        assert_eq!(p.position, 0.0);
        p.menu("chapter:0:2");
        p.next();
        assert_eq!(p.engine.status, Status::Stopped);
        assert!(p.chapters.is_empty());
    }

    #[test]
    #[ignore = "set HEADSPACE_TEST_BOOK to an M4B with at least three chapters"]
    fn chapter_seek_and_resume_on_real_output() {
        use std::time::{Duration, Instant};
        let path = PathBuf::from(std::env::var_os("HEADSPACE_TEST_BOOK").expect("HEADSPACE_TEST_BOOK"));
        let mut p = empty_player();
        p.drop_files(std::slice::from_ref(&path));
        let start = Instant::now();
        while p.chapter_rx.is_some() || p.engine.position() < 0.1 {
            assert!(start.elapsed() < Duration::from_secs(5));
            p.poll(now(), &mut |_| {});
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(p.chapters.len() >= 3);
        println!("{:?}", &p.chapters[..3]);
        let jump = p.chapters[2].start.as_secs_f64();
        p.pause();
        p.next();
        p.next();
        assert_eq!(p.engine.position(), jump);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(p.engine.position(), jump);
        p.stop();
        let cfg = serde_json::from_slice(&serde_json::to_vec(&p.cfg).unwrap()).unwrap();
        drop(p);
        let mut p = State::new(cfg);
        p.menu(&format!("resume:{}", path.display()));
        std::thread::sleep(Duration::from_millis(600));
        let pos = p.engine.position();
        assert!(pos > jump && pos < jump + 1.0, "resumed at {pos} instead of {jump}");
        p.pause();
        p.menu("restart");
        assert_eq!(p.engine.position(), 0.0);
        assert!(p.cfg.recent.is_empty());
    }

    #[test]
    fn skin_clicks_and_drawer_lifetimes_follow_the_selected_scale() {
        for scale in [1.0, 1.5, 2.0] {
            let mut player = empty_player();
            player.cfg.scale = scale;
            assert_eq!(player.hit(0.0, 0.0), None);
            assert_eq!(player.hit(346.0 * scale, 43.0 * scale), Some(Hit::Play));
            let (x, y) = (285.0 * scale, 225.0 * scale);
            assert_eq!(player.hit(x, y), Some(Hit::EqButton));
            for open in [true, false] {
                player.drag(Phase::Down, x, y, 1);
                player.drag(Phase::Up, x, y, 1);
                assert_eq!(player.cfg.eq_open, open);
                assert!(player.show_eq());
                assert!(!player.show_playlist());
            }
            // Simulate the end of the slide, without writing any settings.
            player.save_due = None;
            player.poll(now() + 0.2, &mut |_| {});
            assert!(!player.show_eq());
        }
    }

    #[test]
    fn rescan_keeps_a_resumed_book_outside_the_library() {
        let mut p = empty_player();
        p.cfg.music_dir = Some("Music".into());
        p.take_library(vec![library::read_track(Path::new("Books/one.m4b"))]);
        p.queue = vec![0];
        p.current = Some(0);
        p.take_library(vec![library::read_track(Path::new("Music/song.mp3"))]);
        assert_eq!(p.current_track().unwrap().path, Path::new("Books/one.m4b"));
        p.menu("resume:/missing/book.m4b");
        assert_eq!(p.notice.unwrap().title, "File unavailable");
        assert_eq!(p.queue, [1]);
    }

    #[test]
    fn rescan_keeps_the_playing_occurrence_and_removes_missing_tracks() {
        let mut player = empty_player();
        let track = |name: &str| library::read_track(Path::new(name));
        player.take_library(vec![track("a.mp3"), track("b.mp3"), track("c.mp3")]);
        player.queue = vec![1, 0, 1, 2];
        player.current = Some(2);
        player.take_library(vec![track("c.mp3"), track("b.mp3")]);
        assert_eq!(player.queue, [1, 1, 0]);
        assert_eq!(player.current, Some(1));
        assert_eq!(player.current_track().unwrap().title, "b");
    }
}
