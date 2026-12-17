//! What the playlist drawer lists: the queue, the whole library, albums, or one album,
//! narrowed by whatever was typed.

use crate::library::{Track, lowercase};
use std::borrow::Cow;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Mode {
    Queue,
    All,
    Albums,
    Album(String),
}

/// Store indices, not a duplicate of every track's display strings.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Row {
    Track(usize),
    Album { first: usize, count: usize },
}

impl Row {
    /// Format just the visible rows.
    pub fn labels(self, library: &[Track]) -> (Cow<'_, str>, String) {
        match self {
            Self::Track(i) => (Cow::Borrowed(&library[i].title), clock(library[i].secs as f64)),
            Self::Album { first, count } => (Cow::Owned(library[first].album_key()), count.to_string()),
        }
    }
}

pub struct List {
    pub mode: Mode,
    pub search: String,
    pub rows: Vec<Row>,
    pub revision: u64,
    pub scroll: usize,
    pub selected: Option<usize>,
}

pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn matches(t: &Track, needle: &str) -> bool {
    needle.is_empty() || [t.title.as_str(), &t.artist, &t.album].iter().any(|f| lowercase(f).contains(needle))
}

impl List {
    pub fn new() -> Self {
        Self { revision: 0, mode: Mode::All, search: String::new(), rows: Vec::new(), scroll: 0, selected: None }
    }

    pub fn title(&self) -> String {
        let name = match &self.mode {
            Mode::Queue => "Now Playing",
            Mode::All => "All Music",
            Mode::Albums => "Albums",
            Mode::Album(key) => key.rsplit(" — ").next().unwrap_or(key),
        };
        if self.search.is_empty() { name.to_owned() } else { format!("{name}: {}", self.search) }
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.search.clear();
        self.scroll = 0;
        self.selected = None;
    }

    pub fn rebuild(&mut self, library: &[Track], queue: &[usize]) {
        self.revision += 1;
        let needle = lowercase(&self.search);
        self.rows = match &self.mode {
            Mode::Queue => queue
                .iter()
                .copied()
                .filter(|&i| i < library.len() && matches(&library[i], &needle))
                .map(Row::Track)
                .collect(),
            Mode::All => (0..library.len()).filter(|&i| matches(&library[i], &needle)).map(Row::Track).collect(),
            Mode::Album(key) => (0..library.len())
                .filter(|&i| &library[i].album_key() == key && matches(&library[i], &needle))
                .map(Row::Track)
                .collect(),
            Mode::Albums => {
                // The library is sorted by artist then album, so an album's tracks are adjacent.
                let mut albums = Vec::new();
                let mut first = 0;
                for group in library.chunk_by(|a, b| a.artist == b.artist && a.album == b.album) {
                    if needle.is_empty() || lowercase(&group[0].album_key()).contains(&needle) {
                        albums.push(Row::Album { first, count: group.len() });
                    }
                    first += group.len();
                }
                albums
            }
        };
        let max = self.rows.len().saturating_sub(1);
        self.selected = self.selected.map(|s| s.min(max)).filter(|_| !self.rows.is_empty());
        self.scroll = self.scroll.min(self.rows.len().saturating_sub(crate::layout::ROWS));
    }

    /// Library indices of every track row, for queueing what is shown.
    pub fn tracks(&self) -> Vec<usize> {
        self.rows
            .iter()
            .filter_map(|r| match *r {
                Row::Track(i) => Some(i),
                Row::Album { .. } => None,
            })
            .collect()
    }

    pub fn scroll_by(&mut self, rows: isize) {
        let max = self.rows.len().saturating_sub(crate::layout::ROWS);
        self.scroll = (self.scroll as isize + rows).clamp(0, max as isize) as usize;
    }

    /// Moves the selection and keeps it in view.
    pub fn select(&mut self, row: usize) {
        if self.rows.is_empty() {
            return;
        }
        let row = row.min(self.rows.len() - 1);
        self.selected = Some(row);
        if row < self.scroll {
            self.scroll = row;
        } else if row >= self.scroll + crate::layout::ROWS {
            self.scroll = row + 1 - crate::layout::ROWS;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn track(title: &str, artist: &str, album: &str) -> Track {
        Track {
            path: PathBuf::from(format!("/m/{title}.mp3")),
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            disc: 0,
            number: 0,
            secs: 125.0,
            mtime: 0,
        }
    }

    #[test]
    fn albums_group_consecutive_tracks_and_count_them() {
        let lib = vec![track("a", "X", "One"), track("b", "X", "One"), track("c", "Y", "Two")];
        let mut list = List::new();
        list.set_mode(Mode::Albums);
        list.rebuild(&lib, &[]);
        let got: Vec<_> = list.rows.iter().map(|r| r.labels(&lib)).collect();
        assert_eq!(got, [("X — One".into(), "2".into()), ("Y — Two".into(), "1".into())]);
    }

    #[test]
    fn search_narrows_by_title_artist_or_album() {
        let lib = vec![track("Teardrop", "Massive Attack", "Mezzanine"), track("Windowlicker", "Aphex", "Single")];
        let mut list = List::new();
        list.search = "mezz".into();
        list.rebuild(&lib, &[]);
        assert_eq!(list.tracks(), [0]);
        assert_eq!(list.rows[0].labels(&lib).1, "2:05");
    }

    #[test]
    fn selection_scrolls_into_view() {
        let lib: Vec<_> = (0..30).map(|i| track(&i.to_string(), "A", "B")).collect();
        let mut list = List::new();
        list.rebuild(&lib, &[]);
        list.select(20);
        assert_eq!(list.scroll, 20 + 1 - crate::layout::ROWS);
        list.select(2);
        assert_eq!(list.scroll, 2);
    }
}
