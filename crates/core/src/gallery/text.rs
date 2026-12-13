//! The text read in saved screenshots, so the gallery's search finds a picture by what it shows.
//! One line a picture in `text.jsonl` (its path's id, the thumbnail cache's key of its size and
//! last write, and its text), appended by whichever process read it; the last line for a path
//! wins, and a line whose key isn't the file's any more says nothing. [`Store::compact`] drops
//! what's superseded, changed or gone, through a temporary file and a rename.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::Item;
use crate::log::log;
use crate::paths::local_dir_for;

pub const FILE: &str = "text.jsonl";
/// The most characters kept of one picture's text.
const MOST: usize = 20_000;
/// Characters of context each side of a match in an excerpt.
const AROUND: usize = 28;

#[derive(Serialize, Deserialize)]
struct Line {
    id: u64,
    key: u64,
    text: String,
}

/// Recognized `raw` text as it's kept: lowercase, every run of white space (line breaks too) one
/// space, at most [`MOST`] characters.
pub fn clean(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MOST));
    for word in raw.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.extend(word.chars().flat_map(char::to_lowercase));
        if out.chars().count() >= MOST {
            break;
        }
    }
    out.chars().take(MOST).collect()
}

/// `text` with the characters recognition mistakes for each other made one: `0` and `o`, `1`, `l`,
/// `i` and `|`, `5` and `s`, and Cyrillic letters that look Latin. One character for one.
pub fn fold(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '0' | 'о' => 'o',
            '1' | 'i' | '|' | '!' | 'ı' | 'і' => 'l',
            '5' => 's',
            'а' => 'a',
            'е' => 'e',
            'р' => 'p',
            'с' => 'c',
            'х' => 'x',
            'у' => 'y',
            c => c,
        })
        .collect()
}

/// What was read in one picture.
#[derive(Debug, PartialEq, Eq)]
pub struct Text {
    plain: String,
    folded: String,
}

impl Text {
    /// `kept` is text as [`clean`] makes it.
    pub fn new(kept: String) -> Text {
        Text { folded: fold(&kept), plain: kept }
    }

    pub fn is_empty(&self) -> bool {
        self.plain.is_empty()
    }

    /// The picture shows `word` (lowercase), allowing for what recognition mixes up.
    pub fn has(&self, word: &str) -> bool {
        self.folded.contains(&fold(word))
    }

    /// The first of `words` the picture shows, with a little of what's around it.
    pub fn excerpt(&self, words: &[String]) -> Option<String> {
        let (at, len) = words
            .iter()
            .filter_map(|w| {
                let w = fold(w);
                let byte = self.folded.find(&w)?;
                Some((self.folded[..byte].chars().count(), w.chars().count()))
            })
            .min()?;
        let total = self.plain.chars().count();
        let (from, to) = (at.saturating_sub(AROUND), (at + len + AROUND).min(total));
        let piece: String = self.plain.chars().skip(from).take(to - from).collect();
        let lead = if from > 0 { "…" } else { "" };
        let tail = if to < total { "…" } else { "" };
        Some(format!("{lead}{piece}{tail}"))
    }
}

/// Every picture's text as the index holds it, by [`Item::id`].
#[derive(Clone, Debug, Default)]
pub struct Reads {
    by_id: HashMap<u64, (u64, Arc<Text>)>,
    lines: usize,
    bytes: u64,
}

impl Reads {
    /// How many pictures were read.
    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    /// What was read in the picture `id` whose file now has `key`.
    pub fn get(&self, id: u64, key: u64) -> Option<&Arc<Text>> {
        self.by_id.get(&id).filter(|(k, _)| *k == key).map(|(_, text)| text)
    }

    pub fn insert(&mut self, id: u64, key: u64, text: Arc<Text>) {
        self.by_id.insert(id, (key, text));
    }

    /// For each of `items`, what was read in it.
    pub fn of(&self, items: &[Item]) -> Vec<Option<Arc<Text>>> {
        items.iter().map(|i| self.get(i.id, i.key()).cloned()).collect()
    }

    /// The lines kept (`live` maps ids to their files' keys), or `None` if they're all in use.
    fn kept(&self, live: &HashMap<u64, u64>) -> Option<Vec<Line>> {
        let kept: Vec<Line> = self
            .by_id
            .iter()
            .filter(|(id, (key, _))| live.get(id) == Some(key))
            .map(|(&id, (key, text))| Line { id, key: *key, text: text.plain.clone() })
            .collect();
        (kept.len() != self.lines).then_some(kept)
    }
}

/// The index file.
#[derive(Clone, Debug)]
pub struct Store {
    file: PathBuf,
}

impl Store {
    pub fn at(file: PathBuf) -> Store {
        Store { file }
    }

    /// glint's, in its local data: what's read in its screenshots is for every gallery.
    pub fn glint() -> Store {
        Store::at(local_dir_for("glint").join(FILE))
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    /// Adds what was read in the picture `id`, whose file has `key`.
    pub fn append(&self, id: u64, key: u64, kept: &str) -> Result<(), String> {
        let mut line = serde_json::to_string(&Line { id, key, text: kept.to_string() }).map_err(|e| e.to_string())?;
        line.push('\n');
        let failed = |e: std::io::Error| format!("{}: {e}", self.file.display());
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir).map_err(failed)?;
        }
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&self.file).map_err(failed)?;
        file.write_all(line.as_bytes()).map_err(failed)
    }

    /// Everything in the file; a line that isn't one (a write cut short) is skipped.
    pub fn load(&self) -> Reads {
        let Ok(bytes) = std::fs::read(&self.file) else { return Reads::default() };
        let mut reads = Reads { bytes: bytes.len() as u64, ..Reads::default() };
        for line in String::from_utf8_lossy(&bytes).lines() {
            let Ok(line) = serde_json::from_str::<Line>(line) else { continue };
            reads.lines += 1;
            reads.by_id.insert(line.id, (line.key, Arc::new(Text::new(line.text))));
        }
        reads
    }

    /// Rewrites the file with only the lines of `reads` that `live` (ids to keys) still has, unless
    /// that's all of them or another process added a line since `reads` was loaded.
    pub fn compact(&self, reads: &Reads, live: &HashMap<u64, u64>) -> Result<bool, String> {
        let Some(kept) = reads.kept(live) else { return Ok(false) };
        if std::fs::metadata(&self.file).map(|m| m.len()).ok() != Some(reads.bytes) {
            return Ok(false);
        }
        let mut text = String::new();
        for line in &kept {
            text += &serde_json::to_string(line).map_err(|e| e.to_string())?;
            text.push('\n');
        }
        let tmp = self.file.with_extension(format!("{}.tmp", std::process::id()));
        let written = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &self.file));
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("{}: {e}", self.file.display()));
        }
        Ok(true)
    }

    /// Forgets everything read.
    pub fn clear(&self) {
        if let Err(e) = std::fs::remove_file(&self.file)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            log(&format!("gallery: can't clear {}: {e}", self.file.display()));
        }
    }

    /// When the file last changed and how long it is: another process added to it if it differs.
    pub fn stamp(&self) -> Option<(std::time::SystemTime, u64)> {
        let meta = std::fs::metadata(&self.file).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    }
}
