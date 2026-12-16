//! Headspace: a local music player wearing the 2000 Windows Media Player skin.

mod audio;
mod config;
mod dsp;
mod layout;
mod library;
mod list;
mod macos;
mod media;
mod player;
mod skin;
mod view;
mod viz;

use layout::{VIEW_H, VIEW_W};
use player::State;
use rune::{App, AppSpec, PointerDispatch, WindowOptions};

fn main() {
    let cfg = config::Config::load();
    let k = cfg.scale;
    let position = cfg.window_pos;

    let mut options = WindowOptions::default();
    options.transparent = true;
    options.borderless = true;
    options.resizable = false;
    options.always_on_top = cfg.always_on_top;

    let spec = AppSpec {
        min_size: Some((VIEW_W * 0.5, VIEW_H * 0.5)),
        setup: Some(|s: &mut State, waker| s.setup(waker)),
        poll: Some(|s: &mut State, clock, tx| s.poll(clock, tx)),
        on_key: Some(|s: &mut State, ev, tx| s.key(ev, tx)),
        ..AppSpec::without_init("Headspace", (VIEW_W * k, VIEW_H * k), view::view)
    };
    let mut app = App::new(spec)
        .init(move || State::new(cfg))
        .window_options(options)
        // Window drags must start inside the press that begins them.
        .pointer_dispatch(PointerDispatch::Immediate)
        .media_keys()
        .on_window(|handle| macos::attach(handle))
        .on_window_released(|_| macos::detach())
        .on_placement(|s: &mut State, placement, _| {
            s.moved_to(placement.logical_position());
            false
        });
    if let Some([x, y]) = position {
        app = app.logical_position((x, y));
    }
    app.run();
}
