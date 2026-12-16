//! Headspace: a local music player wearing the 2000 Windows Media Player skin.

mod audio;
mod chapters;
mod config;
mod dsp;
mod layout;
mod library;
mod list;
mod macos;
mod media;
mod player;
mod skin;
mod task;
mod view;
mod viz;

fn main() {
    macos::run();
}
