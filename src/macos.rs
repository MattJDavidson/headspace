//! AppKit calls these functions on the main thread. The window never owns a
//! pointer to State. Workers only enqueue a wake-up on the main dispatch queue.

use crate::config::Config;
use crate::layout;
use crate::list::Mode;
use crate::media::MediaKey;
use crate::player::State;
use crate::{chapters, list, view, viz};
use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

thread_local! {
    static PLAYER: RefCell<State> = RefCell::new(State::new(Config::load()));
}

#[derive(PartialEq)]
pub enum Key {
    Left,
    Right,
    Down,
    Up,
    Enter,
    Escape,
    Backspace,
    Text(String),
}

#[unsafe(no_mangle)]
extern "C" fn hs_remote(code: u32, position: f64) {
    let key = match code {
        0 => MediaKey::Play,
        1 => MediaKey::Pause,
        2 => MediaKey::PlayPause,
        3 => MediaKey::Next,
        4 => MediaKey::Previous,
        5 => MediaKey::Stop,
        6 if position.is_finite() => MediaKey::Seek(position),
        7 => MediaKey::Skip(10.0),
        8 => MediaKey::Skip(-10.0),
        _ => return,
    };
    PLAYER.with_borrow_mut(|s| s.media_key(key));
}

pub enum Phase {
    Down,
    Move,
    Up,
}

#[repr(u32)]
pub enum Action {
    None,
    Minimize,
    Quit,
    Drag,
    ListMenu,
    Folder,
}

#[repr(C)]
struct Options {
    scale: f32,
    top: bool,
    scanning: bool,
    mode: u32,
    viz: usize,
}

unsafe extern "C" {
    fn hs_run(width: f32, height: f32, x: f64, y: f64, duration: f32);
    fn hs_wake();
    fn hs_set_directory(path: *const c_char);
    fn hs_add_preset(name: *const c_char);
    fn hs_add_item(menu: *mut c_void, label: *const c_char, id: *const c_char, checked: bool);
    fn hs_thumbnail(data: *const u8, len: usize, pixels: *mut u8, w: usize, h: usize) -> bool;
}

pub fn run() {
    let [x, y] = PLAYER.with_borrow(|s| s.cfg.window_pos.unwrap_or([f64::NAN; 2]));
    unsafe { hs_run(layout::VIEW_W, layout::VIEW_H, x, y, layout::SLIDE_SECS) }
}

pub fn thumbnail(data: &[u8], w: usize, h: usize) -> Option<Vec<u8>> {
    let mut pixels = vec![0; w * h * 4];
    // ImageIO finishes decoding before returning and retains neither slice.
    unsafe { hs_thumbnail(data.as_ptr(), data.len(), pixels.as_mut_ptr(), w, h) }.then_some(pixels)
}

#[unsafe(no_mangle)]
extern "C" fn hs_start() {
    for name in viz::PRESETS {
        let name = CString::new(name).unwrap();
        unsafe { hs_add_preset(name.as_ptr()) }
    }
    PLAYER.with_borrow_mut(|s| s.setup(|| unsafe { hs_wake() }));
}

#[unsafe(no_mangle)]
extern "C" fn hs_options() -> Options {
    PLAYER.with_borrow(|s| Options {
        scale: s.scale(),
        top: s.cfg.always_on_top,
        scanning: s.scanning.is_some(),
        mode: match s.list.mode {
            Mode::Queue => 0,
            Mode::All => 1,
            _ => 2,
        },
        viz: s.cfg.viz,
    })
}

#[unsafe(no_mangle)]
extern "C" fn hs_directory() {
    PLAYER.with_borrow(|s| {
        if let Some(path) = &s.cfg.music_dir
            && let Ok(path) = CString::new(path.as_os_str().as_bytes())
        {
            unsafe { hs_set_directory(path.as_ptr()) }
        }
    });
}

#[unsafe(no_mangle)]
extern "C" fn hs_tick(repaint: bool) -> f64 {
    PLAYER.with_borrow_mut(|s| {
        let clock = crate::player::now();
        let mut next = f64::INFINITY;
        let changed = s.poll(clock, &mut |deadline| next = next.min(deadline));
        view::draw(s, changed || repaint);
        next - crate::player::now()
    })
}

#[unsafe(no_mangle)]
extern "C" fn hs_move(x: f64, y: f64) {
    PLAYER.with_borrow_mut(|s| s.moved_to((x, y)));
}

#[unsafe(no_mangle)]
extern "C" fn hs_save() {
    PLAYER.with_borrow_mut(State::save);
}

// Build native menu items only when requested. AppKit copies both strings
// before returning, and owns the menus throughout this call.
#[unsafe(no_mangle)]
extern "C" fn hs_playback_menus(book: *mut c_void, recent: *mut c_void) -> bool {
    let add = |menu, label: String, id: String, checked| {
        if let (Ok(label), Ok(id)) = (CString::new(label), CString::new(id)) {
            unsafe { hs_add_item(menu, label.as_ptr(), id.as_ptr(), checked) };
        }
    };
    PLAYER.with_borrow(|s| {
        let current = s.current_chapter();
        for (i, chapter) in s.chapters.iter().enumerate() {
            let id = format!("chapter:{}:{i}", s.engine.generation());
            add(book, chapters::menu_label(chapter), id, current == Some(i));
        }
        for entry in &s.cfg.recent {
            if s.engine.status == crate::audio::Status::Playing && s.engine.path() == Some(&entry.path) {
                continue;
            }
            let Some(path) = entry.path.to_str() else { continue };
            let name = entry.path.file_name().unwrap_or_default().to_string_lossy();
            let name =
                if s.cfg.recent.iter().any(|r| r.path != entry.path && r.path.file_name() == entry.path.file_name()) {
                    path
                } else {
                    &name
                };
            let label = format!("{}   {name}", list::clock(entry.seconds));
            add(recent, label, format!("resume:{path}"), false);
        }
        s.current.is_some()
    })
}

#[unsafe(no_mangle)]
extern "C" fn hs_hover(x: f32, y: f32, changed: &mut bool) -> bool {
    PLAYER.with_borrow_mut(|s| {
        let hit = s.hit(x, y);
        *changed = hit != s.hover;
        s.hover = hit;
        hit.is_some() || s.pressed.is_some()
    })
}

#[unsafe(no_mangle)]
extern "C" fn hs_drag(phase: u32, x: f32, y: f32, clicks: u32) -> Action {
    let phase = match phase {
        0 => Phase::Down,
        1 => Phase::Move,
        2 => Phase::Up,
        _ => return Action::None,
    };
    PLAYER.with_borrow_mut(|s| s.drag(phase, x, y, clicks))
}

#[unsafe(no_mangle)]
extern "C" fn hs_scroll(dy: f32) -> bool {
    PLAYER.with_borrow_mut(|s| s.wheel(dy))
}

#[unsafe(no_mangle)]
extern "C" fn hs_key(code: u16, text: *const c_char, cmd: bool, ctrl: bool) -> bool {
    let key = match code {
        123 => Key::Left,
        124 => Key::Right,
        125 => Key::Down,
        126 => Key::Up,
        36 | 76 => Key::Enter,
        53 => Key::Escape,
        51 => Key::Backspace,
        _ if text.is_null() => return false,
        _ => Key::Text(unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()),
    };
    PLAYER.with_borrow_mut(|s| s.key(key, cmd, ctrl))
}

#[unsafe(no_mangle)]
extern "C" fn hs_menu(id: *const c_char) {
    let id = unsafe { CStr::from_ptr(id) }.to_string_lossy();
    PLAYER.with_borrow_mut(|s| s.menu(&id));
}

#[unsafe(no_mangle)]
extern "C" fn hs_drop(paths: *const *const c_char, count: usize) {
    // The sending NSArray holds these file-system representations for this call.
    let paths: Vec<PathBuf> = unsafe { std::slice::from_raw_parts(paths, count) }
        .iter()
        .map(|p| std::ffi::OsStr::from_bytes(unsafe { CStr::from_ptr(*p) }.to_bytes()).into())
        .collect();
    PLAYER.with_borrow_mut(|s| s.drop_files(&paths));
}

#[cfg(test)]
mod tests {
    #[test]
    fn image_io_returns_a_screen_sized_thumbnail() {
        let cover = super::thumbnail(include_bytes!("../skin/head.bmp"), 216, 159).unwrap();
        assert_eq!(cover.len(), 216 * 159 * 4);
        assert_eq!(&cover[..4], &[0; 4]); // Letterbox
        assert!(cover.iter().any(|v| *v != 0));
    }
}
