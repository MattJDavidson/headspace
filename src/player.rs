//! The player's state, what each control does, and the poll loop that keeps the
//! seek bar, visualization and click-through current.

use crate::audio::{Engine, Event, Status};
use crate::config::Config;
use crate::dsp::{Analyzer, FFT_SIZE};
use crate::layout::{self, Geo, Hit};
use crate::library::{self, ScanMsg, Track};
use crate::list::{List, Mode, Target};
use crate::skin::Skin;
use crate::viz::{self, Viz};
use crate::{macos, media};
use rune::{Drag, FileDialogOptions, Key, KeyEvent, MediaKey, Phase, Pixels, PopupItem, PopupMenu, Tx, Waker, WheelEvent};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};

const FRAME: f64 = 1.0 / 30.0;
const NOTICE_SECS: f64 = 4.0;

pub struct Notice {
    pub title: String,
    pub detail: String,
    /// Clock time it fades; infinite for hints that stay until something plays.
    pub until: f64,
}

pub struct State {
    pub skin: Rc<Skin>,
    pub cfg: Config,
    save_due: Option<f64>,
    pub engine: Engine,
    pub library: Vec<Track>,
    scan: Option<Receiver<ScanMsg>>,
    pub scanning: Option<usize>,
    pub queue: Vec<usize>,
    /// Position in `queue`.
    pub current: Option<usize>,
    pub list: List,
    pub vis_open: bool,
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
    pub seek_preview: Option<f32>,
    pub position: f64,
    pub screen: Pixels,
    viz: Viz,
    analyzer: Analyzer,
    wave: Vec<f32>,
    last_frame: f64,
    viz_dirty: bool,
    pub notice: Option<Notice>,
    waker: Option<Waker>,
    through: bool,
    covers: Option<Receiver<(u64, Option<image::RgbaImage>)>>,
    plays: u64,
    wheel: f32,
    clock: f64,
    media: Option<media::Media>,
}

impl State {
    pub fn new(cfg: Config) -> Self {
        let skin = Rc::new(Skin::load());
        let viz = Viz::new(skin.screen_w, skin.screen_h, skin.screen_mask.clone());
        let (w, h) = viz.size();
        let screen = Pixels::from_rgba(w, h, viz.rgba().to_vec());
        let library = cfg.music_dir.as_deref().map(library::load_cache).unwrap_or_default();
        let mut engine = Engine::new();
        engine.set_volume(cfg.volume / 100.0);
        engine.set_balance(cfg.balance / 100.0);
        engine.set_eq(&cfg.eq);
        let mut s = Self {
            skin,
            cfg,
            save_due: None,
            engine,
            library,
            scan: None,
            scanning: None,
            queue: Vec::new(),
            current: None,
            list: List::new(),
            vis_open: false,
            hover: None,
            pressed: None,
            seek_preview: None,
            position: 0.0,
            screen,
            viz,
            analyzer: Analyzer::new(),
            wave: vec![0.0; FFT_SIZE],
            last_frame: 0.0,
            viz_dirty: true,
            notice: None,
            waker: None,
            through: false,
            covers: None,
            plays: 0,
            wheel: 0.0,
            clock: 0.0,
            media: None,
        };
        s.list.rebuild(&s.library, &s.queue);
        s.hint();
        s
    }

    pub fn setup(&mut self, waker: Waker) {
        self.engine.set_waker(waker.clone());
        self.media = media::Media::new(waker.clone());
        self.waker = Some(waker);
        self.rescan();
    }

    pub fn scale(&self) -> f32 {
        self.cfg.scale
    }

    pub fn geo(&self) -> Geo {
        Geo {
            eq_open: self.cfg.eq_open,
            pl_open: self.cfg.pl_open,
            vis_open: self.vis_open,
            playing: self.engine.status == Status::Playing,
        }
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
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
        self.save_due = Some(self.clock + 1.0);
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
            self.cfg.music_dir = Some(dir);
            self.library.clear();
            self.queue.clear();
            self.current = None;
            self.engine.stop();
            self.list.set_mode(Mode::All);
            self.list.rebuild(&self.library, &self.queue);
            self.changed_settings();
        }
        self.rescan();
    }

    fn take_library(&mut self, tracks: Vec<Track>) {
        let path_of = |i: usize| self.library.get(i).map(|t| t.path.clone());
        let queued: Vec<PathBuf> = self.queue.iter().filter_map(|&i| path_of(i)).collect();
        let playing = self.current_index().and_then(path_of);
        self.library = tracks;
        let index: std::collections::HashMap<&Path, usize> =
            self.library.iter().enumerate().map(|(i, t)| (t.path.as_path(), i)).collect();
        self.queue = queued.iter().filter_map(|p| index.get(p.as_path()).copied()).collect();
        self.current = playing
            .and_then(|p| index.get(p.as_path()).copied())
            .and_then(|i| self.queue.iter().position(|&q| q == i));
        self.list.rebuild(&self.library, &self.queue);
    }

    // Playback.

    fn play_at(&mut self, queue_pos: usize) {
        let Some(&index) = self.queue.get(queue_pos) else { return };
        let Some(track) = self.library.get(index) else { return };
        let path = track.path.clone();
        self.current = Some(queue_pos);
        self.position = 0.0;
        self.engine.open(&path, 0.0);
        self.notice = Some(Notice {
            title: track.title.clone(),
            detail: track.artist.clone(),
            until: self.clock + NOTICE_SECS,
        });
        if let Some(m) = self.media.as_mut() {
            m.set_track(track);
        }
        self.plays += 1;
        let (tx, rx) = channel();
        let (plays, waker) = (self.plays, self.waker.clone());
        std::thread::spawn(move || {
            let _ = tx.send((plays, library::cover_art(&path)));
            if let Some(w) = waker {
                w();
            }
        });
        self.covers = Some(rx);
        if self.list.mode == Mode::Queue {
            self.list.rebuild(&self.library, &self.queue);
        }
    }

    /// Queues what the list shows and plays from `row`.
    fn activate_row(&mut self, row: usize) {
        let Some(target) = self.list.rows.get(row).map(|r| r.target.clone()) else { return };
        match target {
            Target::Track(index) => {
                if self.list.mode != Mode::Queue {
                    self.queue = self.list.tracks();
                }
                if let Some(pos) = self.queue.iter().position(|&i| i == index) {
                    self.play_at(pos);
                }
            }
            Target::Album(key) => {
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
        self.sync_media();
    }

    fn resume(&mut self) {
        self.engine.resume();
        self.sync_media();
    }

    fn stop(&mut self) {
        self.engine.stop();
        self.position = 0.0;
        self.viz_dirty = true;
        self.sync_media();
    }

    fn next(&mut self) {
        match self.current {
            Some(q) if q + 1 < self.queue.len() => self.play_at(q + 1),
            _ => self.stop(),
        }
    }

    fn prev(&mut self) {
        match self.current {
            Some(q) if self.position < 3.0 && q > 0 => self.play_at(q - 1),
            Some(q) => self.play_at(q),
            None => {}
        }
    }

    fn seek_to(&mut self, secs: f64) {
        let Some(len) = self.current_track().map(|t| t.secs as f64) else { return };
        let secs = secs.clamp(0.0, (len - 0.5).max(0.0));
        if self.engine.status == Status::Stopped {
            if let Some(q) = self.current {
                self.play_at(q);
            }
        }
        self.engine.seek(secs);
        self.position = secs;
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

    fn activate(&mut self, hit: Hit, tx: &mut Tx) {
        match hit {
            Hit::Minimize => tx.minimize(),
            Hit::Close => tx.quit(),
            Hit::Prev => self.prev(),
            Hit::Play => self.play(),
            Hit::Pause => self.pause(),
            Hit::Stop => self.stop(),
            Hit::Next => self.next(),
            Hit::Vis | Hit::VizClose => self.vis_open = !self.vis_open && hit == Hit::Vis,
            Hit::VizPrev | Hit::VizNext => {
                let n = viz::PRESETS.len();
                self.cfg.viz = if hit == Hit::VizNext { (self.cfg.viz + 1) % n } else { (self.cfg.viz + n - 1) % n };
                self.viz_dirty = true;
                self.changed_settings();
            }
            Hit::EqButton | Hit::EqHandle | Hit::EqClose => {
                self.cfg.eq_open = !self.cfg.eq_open;
                self.changed_settings();
            }
            Hit::PlButton | Hit::PlHandle | Hit::PlClose => {
                self.cfg.pl_open = !self.cfg.pl_open;
                self.changed_settings();
            }
            Hit::Theme => self.choose_folder(tx),
            Hit::EqReset => {
                self.cfg.eq = [0.0; 10];
                self.engine.set_eq(&self.cfg.eq);
                self.changed_settings();
            }
            _ => {}
        }
    }

    pub fn pointer_moved(&mut self, x: f32, y: f32, tx: &mut Tx) {
        let hit = self.hit(x, y);
        if hit.is_none() && self.pressed.is_none() {
            self.through = macos::set_click_through(true);
            tx.request_poll();
        }
        if hit == self.hover {
            tx.live_only();
        }
        self.hover = hit;
    }

    pub fn pointer_left(&mut self) {
        self.hover = None;
    }

    pub fn drag(&mut self, d: &mut Drag, tx: &mut Tx) {
        let hit = self.hit(d.x, d.y);
        let k = self.scale();
        match d.phase {
            Phase::Down => {
                self.pressed = hit;
                self.hover = hit;
                match hit {
                    Some(Hit::Drag) => {
                        self.pressed = None;
                        tx.drag_window();
                    }
                    Some(Hit::Seek) => self.seek_preview = Some(self.seek_value(d.x / k)),
                    Some(h @ (Hit::Balance | Hit::Volume | Hit::Band(_))) => self.slide(h, d.x, d.y),
                    Some(Hit::Row(slot)) => {
                        let row = self.list.scroll + slot;
                        if row < self.list.rows.len() {
                            self.list.selected = Some(row);
                            if d.clicks >= 2 {
                                self.activate_row(row);
                            }
                        }
                    }
                    Some(Hit::ListHeader) => self.list_menu(tx),
                    _ => {}
                }
            }
            Phase::Move => match self.pressed {
                Some(Hit::Seek) => self.seek_preview = Some(self.seek_value(d.x / k)),
                Some(h @ (Hit::Balance | Hit::Volume | Hit::Band(_))) => self.slide(h, d.x, d.y),
                Some(_) => self.hover = hit,
                None => tx.live_only(),
            },
            Phase::Up => {
                match self.pressed.take() {
                    Some(Hit::Seek) => {
                        if let (Some(t), Some(len)) = (self.seek_preview.take(), self.current_track().map(|t| t.secs)) {
                            self.seek_to(t as f64 * len as f64);
                        }
                    }
                    Some(b) if b.is_button() && hit == Some(b) => self.activate(b, tx),
                    _ => {}
                }
                self.seek_preview = None;
                self.hover = hit;
            }
        }
    }

    fn seek_value(&self, x: f32) -> f32 {
        let w = self.skin.seek_back.w as f32;
        let thumb = self.skin.seek_thumb.normal.w as f32;
        layout::value_at(w, thumb, layout::SEEK_BORDER, x - layout::HEAD_X - layout::SEEK.0)
    }

    pub fn wheel(&mut self, e: WheelEvent, tx: &mut Tx) -> bool {
        match self.hover {
            Some(Hit::Row(_) | Hit::List | Hit::ListHeader) => {
                self.wheel += e.dy / (layout::ROW_H * self.scale());
                let rows = self.wheel.trunc();
                if rows != 0.0 {
                    self.wheel -= rows;
                    self.list.scroll_by(-rows as isize);
                } else {
                    tx.live_only();
                }
                true
            }
            Some(Hit::Volume) => {
                self.set_volume(self.cfg.volume + e.dy * 0.5);
                true
            }
            _ => false,
        }
    }

    pub fn drop_files(&mut self, paths: &[PathBuf]) {
        if let [dir] = paths {
            if dir.is_dir() {
                return self.set_music_dir(dir.clone());
            }
        }
        let start = self.queue.len();
        for p in paths.iter().filter(|p| library::is_audio(p)) {
            let index = match self.library.iter().position(|t| &t.path == p) {
                Some(i) => i,
                None => {
                    self.library.push(library::read_track(p));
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

    fn choose_folder(&mut self, tx: &mut Tx) {
        let mut options = FileDialogOptions::default();
        options.title = "Choose your music folder".into();
        options.directory = self.cfg.music_dir.clone();
        tx.open_folder(options, |s: &mut State, result, _tx: &mut Tx| {
            if let Ok(Some(dir)) = result {
                s.set_music_dir(dir);
            }
        });
    }

    fn list_menu(&mut self, tx: &mut Tx) {
        let mode = self.list.mode.clone();
        let item = |id: &str, title: &str, on: bool| PopupItem::new(id, title).checked(on);
        let menu = PopupMenu::new()
            .item(item("queue", "Now Playing", mode == Mode::Queue))
            .item(item("all", "All Music", mode == Mode::All))
            .item(item("albums", "Albums", matches!(mode, Mode::Albums | Mode::Album(_))));
        let k = self.scale();
        let x = (layout::PL_OPEN + layout::PL_VIEW.0 + layout::LIST_X) * k;
        let y = (layout::EAR_Y + layout::PL_VIEW.1 + layout::HEADER_Y + layout::HEADER_H) * k;
        tx.popup_menu(menu, (x, y), |s: &mut State, picked: Option<&str>, _tx: &mut Tx| {
            let mode = match picked {
                Some("queue") => Mode::Queue,
                Some("all") => Mode::All,
                Some("albums") => Mode::Albums,
                _ => return,
            };
            s.list.set_mode(mode);
            s.list.rebuild(&s.library, &s.queue);
        });
    }

    pub fn context_menu(&mut self, x: f32, y: f32, tx: &mut Tx) {
        let scale = |v: f32| PopupItem::new(format!("scale:{v}"), format!("{v}×")).checked(self.cfg.scale == v);
        let mut viz_menu = PopupMenu::new();
        for (i, name) in viz::PRESETS.iter().enumerate() {
            viz_menu = viz_menu.item(PopupItem::new(format!("viz:{i}"), *name).checked(self.cfg.viz == i));
        }
        let menu = PopupMenu::new()
            .item(PopupItem::new("folder", "Choose Music Folder…"))
            .item(PopupItem::new("rescan", "Rescan Library").enabled(self.scanning.is_none()))
            .separator()
            .submenu("Visualization", viz_menu)
            .submenu("Size", PopupMenu::new().item(scale(1.0)).item(scale(1.5)).item(scale(2.0)))
            .item(PopupItem::new("top", "Always on Top").checked(self.cfg.always_on_top))
            .separator()
            .item(PopupItem::new("quit", "Quit Headspace"));
        tx.popup_menu(menu, (x, y), |s: &mut State, picked: Option<&str>, tx: &mut Tx| {
            let Some(id) = picked else { return };
            match id {
                "folder" => s.choose_folder(tx),
                "rescan" => s.rescan(),
                "top" => {
                    s.cfg.always_on_top = !s.cfg.always_on_top;
                    macos::set_floating(s.cfg.always_on_top);
                    s.changed_settings();
                }
                "quit" => tx.quit(),
                _ => {
                    if let Some(v) = id.strip_prefix("scale:").and_then(|v| v.parse::<f32>().ok()) {
                        s.cfg.scale = v;
                        tx.resize_window_instant((layout::VIEW_W * v, layout::VIEW_H * v));
                        s.changed_settings();
                    } else if let Some(i) = id.strip_prefix("viz:").and_then(|v| v.parse().ok()) {
                        s.cfg.viz = i;
                        s.viz_dirty = true;
                        s.changed_settings();
                    }
                }
            }
        });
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

    pub fn key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let typing = self.cfg.pl_open && !self.list.search.is_empty();
        match &ev.key {
            Key::Media(m) => self.media_key(*m),
            _ if ev.is_command('o') => self.choose_folder(tx),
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

    pub fn poll(&mut self, clock: f64, tx: &mut Tx) -> bool {
        let mut changed = false;
        let dt = (clock - self.clock).clamp(0.0, 0.25) as f32;
        self.clock = clock;

        if let Some(rx) = &self.scan {
            for msg in rx.try_iter().collect::<Vec<_>>() {
                match msg {
                    ScanMsg::Progress(n) => self.scanning = Some(n),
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
        if let Some(rx) = &self.covers {
            if let Ok((plays, cover)) = rx.try_recv() {
                if plays == self.plays {
                    self.viz.set_cover(cover.as_ref());
                    self.viz_dirty = true;
                }
                self.covers = None;
            }
        }
        for event in self.engine.events() {
            changed = true;
            match event {
                Event::Ended => self.next(),
                Event::Error(msg) => {
                    let title = self.current_track().map(|t| t.title.clone()).unwrap_or_default();
                    self.notice = Some(Notice { title, detail: msg, until: clock + NOTICE_SECS });
                    self.next();
                }
            }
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
            self.position = pos;
            changed |= moved;
            if playing {
                tx.wake_at(clock + 0.25);
            }
        }

        if let Some(n) = &self.notice {
            if n.until <= clock {
                self.notice = None;
                self.hint();
                changed = true;
            } else if n.until.is_finite() {
                tx.wake_at(n.until);
            }
        }

        self.draw_viz(clock, dt, playing, tx);

        if self.through {
            match macos::pointer() {
                Some((x, y, true)) if self.hit(x, y).is_none() => tx.wake_at(clock + 1.0 / 60.0),
                _ => {
                    self.through = macos::set_click_through(false);
                }
            }
        }

        if let Some(due) = self.save_due {
            if due <= clock {
                self.save_due = None;
                let cfg = self.cfg.clone();
                std::thread::spawn(move || cfg.save());
            } else {
                tx.wake_at(due);
            }
        }
        changed
    }

    fn draw_viz(&mut self, clock: f64, dt: f32, playing: bool, tx: &mut Tx) {
        let preset = self.cfg.viz;
        let live = viz::animated(preset) && (playing || self.analyzer.bins.iter().any(|&b| b > 0.0));
        if live {
            if clock - self.last_frame >= FRAME * 0.9 {
                match self.engine.heard_samples(&mut self.wave) {
                    Some(rate) => self.analyzer.update(&self.wave, rate, dt),
                    None => self.analyzer.decay(dt),
                }
                self.viz.render(preset, &self.analyzer, dt);
                self.publish_screen();
                self.last_frame = clock;
            }
            tx.wake_at(self.last_frame + FRAME);
        } else if self.viz_dirty {
            if preset == viz::ALBUM_ART && self.engine.status != Status::Stopped {
                self.viz.render(preset, &self.analyzer, dt);
            } else {
                self.viz.clear();
            }
            self.publish_screen();
        }
        self.viz_dirty = false;
    }

    fn publish_screen(&self) {
        let (w, h) = self.viz.size();
        self.screen.update_rects(w, h, self.viz.rgba(), &[[0, 0, w, h]]);
    }
}
