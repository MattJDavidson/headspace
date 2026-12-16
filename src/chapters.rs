//! Only the active audiobook needs its chapter table. Skip artwork, audio
//! properties and general tags, which the library already handles.
use crate::library::Track;
use mp4ameta::{ReadConfig, Tag};
use rune_core::Waker;
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};

pub use mp4ameta::Chapter;

pub fn load(track: &Track, wake: Option<Waker>) -> Option<Receiver<Vec<Chapter>>> {
    if !track.path.extension()?.eq_ignore_ascii_case("m4b") {
        return None;
    }
    let path = track.path.clone();
    let length = track.secs as f64;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        if tx.send(read(&path, length)).is_ok()
            && let Some(wake) = wake
        {
            wake();
        }
    });
    Some(rx)
}

fn read(path: &Path, length: f64) -> Vec<Chapter> {
    // Prefer QuickTime (no 255-entry limit). Only retry independently if
    // malformed data in one representation prevents reading the other.
    for (track, list) in [(true, true), (true, false), (false, true)] {
        let config = ReadConfig { read_chapter_track: track, read_chapter_list: list, ..ReadConfig::NONE };
        if let Ok(mut tag) = Tag::read_with_path(path, &config) {
            for mut chapters in [tag.take_chapter_track(), tag.take_chapter_list()] {
                normalize(&mut chapters, length);
                if !chapters.is_empty() {
                    return chapters;
                }
            }
            if list {
                break;
            }
        }
    }
    Vec::new()
}

fn normalize(chapters: &mut Vec<Chapter>, length: f64) {
    chapters.retain(|c| length <= 0.0 || c.start.as_secs_f64() < length);
    chapters.dedup_by_key(|c| c.start);
    for (i, chapter) in chapters.iter_mut().enumerate() {
        let title = chapter.title.replace(char::is_control, " ");
        chapter.title = match title.trim() {
            "" => format!("Chapter {}", i + 1),
            name => name.to_owned(),
        };
    }
}

pub fn current(chapters: &[Chapter], position: f64) -> Option<usize> {
    chapters.partition_point(|c| c.start.as_secs_f64() <= position).checked_sub(1)
}

pub fn menu_label(chapter: &Chapter) -> String {
    let time = crate::list::clock(chapter.start.as_secs_f64());
    format!("{time}   {}", chapter.title)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn chapter_boundaries_and_menu_labels() {
        let mut chapters = vec![
            Chapter::new(Duration::from_millis(1500), "Intro"),
            Chapter::new(Duration::from_secs(61), " \0 "),
            Chapter::new(Duration::from_secs(61), "Duplicate"),
            Chapter::new(Duration::from_secs(3723), " Part\n三 "),
            Chapter::new(Duration::from_secs(4000), "End"),
        ];
        normalize(&mut chapters, 4000.0);
        assert_eq!(chapters.len(), 3);
        assert_eq!(current(&chapters, 1.49), None);
        assert_eq!(current(&chapters, 1.5), Some(0));
        assert_eq!(current(&chapters, 60.999), Some(0));
        assert_eq!(current(&chapters, 61.0), Some(1));
        assert_eq!(current(&chapters, 3900.0), Some(2));
        assert_eq!(menu_label(&chapters[1]), "1:01   Chapter 2");
        assert_eq!(menu_label(&chapters[2]), "1:02:03   Part 三");
    }
}
