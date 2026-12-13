//! The text read in saved screenshots, so the gallery's search finds a picture by what it shows.
//! One line a picture in `text.jsonl` (its path's id, a key of its size and last write, the path
//! and its text), appended by whichever process read it under a lock file; the last line for a
//! path wins, and a line whose key isn't the file's any more says nothing. [`Store::compact`]
//! drops what's superseded, changed or gone, through a temporary file and a rename.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use super::{fnv, normalized};
use crate::config::Config;
use crate::log::log;
use crate::paths::local_dir_for;

pub const FILE: &str = "text.jsonl";
/// The most characters kept of one picture's text.
const MOST: usize = 20_000;
/// Words shorter than this are matched as typed, never allowing for look-alikes.
const FOLDED_FROM: usize = 3;

#[derive(Serialize, Deserialize)]
struct Line {
    id: u64,
    key: u64,
    #[serde(default)]
    path: String,
    text: String,
}

/// What a picture's file is, for the index: its path, size and last write in nanoseconds, so a
/// changed file is read again.
pub fn key(path: &Path, size: u64, modified: u64) -> u64 {
    fnv(normalized(path).into_bytes().into_iter().chain(size.to_le_bytes()).chain(modified.to_le_bytes()))
}

/// Whether finding text is on in glint's settings (it is until they say otherwise).
pub fn enabled() -> bool {
    #[derive(Deserialize)]
    #[serde(default)]
    struct Switch {
        find_text: bool,
    }
    impl Default for Switch {
        fn default() -> Switch {
            Switch { find_text: true }
        }
    }
    let text = std::fs::read_to_string(Config::path()).unwrap_or_default();
    toml::from_str::<Switch>(&text).unwrap_or_default().find_text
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

/// A word of the search: as typed, and with its look-alikes folded when it has letters and enough
/// of them that folding can't make `10` match `lo`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Needle {
    word: String,
    folded: Option<String>,
}

impl Needle {
    pub fn new(word: &str) -> Needle {
        let foldable = word.chars().count() >= FOLDED_FROM && word.chars().any(char::is_alphabetic);
        Needle { folded: foldable.then(|| fold(word)), word: word.to_string() }
    }

    pub fn all(words: &[String]) -> Vec<Needle> {
        words.iter().map(|w| Needle::new(w)).collect()
    }

    pub fn word(&self) -> &str {
        &self.word
    }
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

    /// The picture shows `needle`.
    pub fn has(&self, needle: &Needle) -> bool {
        self.find(needle).is_some()
    }

    /// Where in characters the picture first shows `needle`, and how long it is.
    fn find(&self, needle: &Needle) -> Option<(usize, usize)> {
        let (text, word) = match &needle.folded {
            Some(folded) => (self.folded.as_str(), folded.as_str()),
            None => (self.plain.as_str(), needle.word.as_str()),
        };
        let byte = text.find(word)?;
        Some((text[..byte].chars().count(), word.chars().count()))
    }

    /// About `width` characters of the text around the first of `needles` it shows.
    pub fn excerpt(&self, needles: &[Needle], width: usize) -> Option<Excerpt> {
        let (at, len) = needles.iter().filter_map(|n| self.find(n)).min()?;
        let total = self.plain.chars().count();
        let from = (at + len / 2).saturating_sub(width / 2).min(total.saturating_sub(width));
        let to = (from + width).min(total);
        let part = |a: usize, b: usize| self.plain.chars().skip(a).take(b - a).collect::<String>();
        Some(Excerpt {
            before: part(from, at),
            hit: part(at, (at + len).min(to)),
            after: part((at + len).min(to), to),
            cut_before: from > 0,
            cut_after: to < total,
        })
    }
}

/// A piece of a picture's text with the match marked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Excerpt {
    pub before: String,
    pub hit: String,
    pub after: String,
    pub cut_before: bool,
    pub cut_after: bool,
}

impl Excerpt {
    /// The same, cut down to about `width` characters around the match.
    pub fn fit(&self, width: usize) -> Excerpt {
        let budget = width.saturating_sub(self.hit.chars().count());
        let (before, after) = (self.before.chars().count(), self.after.chars().count());
        let side = budget / 2;
        let take_before = before.min(side.max(budget.saturating_sub(after)));
        let take_after = after.min(budget - take_before);
        Excerpt {
            before: self.before.chars().skip(before - take_before).collect(),
            hit: self.hit.clone(),
            after: self.after.chars().take(take_after).collect(),
            cut_before: self.cut_before || take_before < before,
            cut_after: self.cut_after || take_after < after,
        }
    }

    pub fn text(&self) -> String {
        let (lead, tail) = (if self.cut_before { "…" } else { "" }, if self.cut_after { "…" } else { "" });
        format!("{lead}{}{}{}{tail}", self.before, self.hit, self.after)
    }
}

/// Every picture's text as the index holds it, by [`Item::id`](super::Item::id).
#[derive(Clone, Debug, Default)]
pub struct Reads {
    by_id: HashMap<u64, (u64, Arc<Text>)>,
    bytes: u64,
}

impl Reads {
    /// How many bytes of the file these were read from.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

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

    fn failed(&self, e: std::io::Error) -> String {
        format!("{}: {e}", self.file.display())
    }

    /// Runs `work` while this process holds the lock every writer of the file takes.
    fn locked<T>(&self, work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| self.failed(e))?;
        }
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(self.file.with_extension("lock"))
            .map_err(|e| self.failed(e))?;
        lock.lock().map_err(|e| self.failed(e))?;
        work()
    }

    /// Deletes the file and any temporary file a compaction left.
    fn remove(&self) {
        if let Err(e) = std::fs::remove_file(&self.file)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            log(&format!("gallery: can't clear {}: {e}", self.file.display()));
        }
        let Some(dir) = self.file.parent() else { return };
        let stem = self.file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(&format!("{stem}.")) && name.ends_with(".tmp") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// Adds what was read in the picture `id` at `path`, whose file has `key`; the bytes written.
    /// `wanted` is asked right before and right after: when it says no (finding text was turned
    /// off) the index is deleted instead and this is `None`.
    pub fn append(&self, id: u64, key: u64, path: &Path, kept: &str, wanted: impl Fn() -> bool) -> Result<Option<u64>, String> {
        let line = Line { id, key, path: path.to_string_lossy().into_owned(), text: kept.to_string() };
        let mut bytes = serde_json::to_string(&line).map_err(|e| e.to_string())?;
        bytes.push('\n');
        self.locked(|| {
            if !wanted() {
                self.remove();
                return Ok(None);
            }
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .read(true)
                .append(true)
                .open(&self.file)
                .map_err(|e| self.failed(e))?;
            let len = file.metadata().map_err(|e| self.failed(e))?.len();
            if len > 0 {
                let mut last = [0u8; 1];
                file.seek(SeekFrom::Start(len - 1)).and_then(|_| file.read_exact(&mut last)).map_err(|e| self.failed(e))?;
                if last[0] != b'\n' {
                    bytes.insert(0, '\n');
                }
            }
            file.write_all(bytes.as_bytes()).map_err(|e| self.failed(e))?;
            drop(file);
            if !wanted() {
                self.remove();
                return Ok(None);
            }
            Ok(Some(bytes.len() as u64))
        })
    }

    /// Everything in the file; a line that isn't one (a write cut short) is skipped.
    pub fn load(&self) -> Reads {
        let Ok(bytes) = std::fs::read(&self.file) else { return Reads::default() };
        let mut reads = Reads { bytes: bytes.len() as u64, ..Reads::default() };
        for line in String::from_utf8_lossy(&bytes).lines() {
            if let Ok(line) = serde_json::from_str::<Line>(line) {
                reads.insert(line.id, line.key, Arc::new(Text::new(line.text)));
            }
        }
        reads
    }

    /// How many lines the file has.
    pub fn lines(&self) -> usize {
        std::fs::read(&self.file).map_or(0, |bytes| bytes.iter().filter(|&&b| b == b'\n').count())
    }

    /// How many different pictures the file holds lines of.
    pub fn pictures(&self) -> usize {
        #[derive(Deserialize)]
        struct Id {
            id: u64,
        }
        let Ok(bytes) = std::fs::read(&self.file) else { return 0 };
        let ids: HashSet<u64> = String::from_utf8_lossy(&bytes).lines().filter_map(|l| serde_json::from_str::<Id>(l).ok()).map(|i| i.id).collect();
        ids.len()
    }

    /// Looks at the files of the pictures read, without holding the lock (a drive can be slow):
    /// which lines to drop are those superseded, whose file changed since, and whose file is gone
    /// from a drive that is there. A picture on a drive that's away stays.
    pub fn judge(&self) -> Verdicts {
        let mut roots: HashMap<PathBuf, bool> = HashMap::new();
        self.judge_with(|path| *roots.entry(volume(path)).or_insert_with_key(|root| root.exists()))
    }

    /// [`Store::judge`] with `present` saying whether the drive a path is on is there.
    pub fn judge_with(&self, mut present: impl FnMut(&Path) -> bool) -> Verdicts {
        let Ok(bytes) = std::fs::read(&self.file) else { return Verdicts::default() };
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<Line> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        let last: HashMap<u64, &Line> = lines.iter().map(|l| (l.id, l)).collect();
        let dead = last.values().filter(|l| !still_there(l, &mut present)).map(|l| (l.id, l.key)).collect();
        Verdicts { dead }
    }

    /// Rewrites the file without what `verdicts` found dead and what's superseded; a line added
    /// since they were made is kept. How many lines went.
    pub fn apply(&self, verdicts: &Verdicts) -> Result<usize, String> {
        self.locked(|| {
            let Ok(bytes) = std::fs::read(&self.file) else { return Ok(0) };
            let text = String::from_utf8_lossy(&bytes);
            let total = text.lines().count();
            let lines: Vec<Line> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
            let last: HashMap<u64, usize> = lines.iter().enumerate().map(|(i, l)| (l.id, i)).collect();
            let mut keep: Vec<usize> = last.into_values().filter(|&i| !verdicts.dead.contains(&(lines[i].id, lines[i].key))).collect();
            if keep.len() == total {
                return Ok(0);
            }
            keep.sort_unstable();
            let mut out = String::new();
            for &i in &keep {
                out += &serde_json::to_string(&lines[i]).map_err(|e| e.to_string())?;
                out.push('\n');
            }
            let tmp = self.file.with_extension(format!("{}.tmp", std::process::id()));
            if let Err(e) = std::fs::write(&tmp, out).and_then(|()| std::fs::rename(&tmp, &self.file)) {
                let _ = std::fs::remove_file(&tmp);
                return Err(self.failed(e));
            }
            Ok(total - keep.len())
        })
    }

    /// Tidies the file: [`Store::judge`], then [`Store::apply`].
    pub fn compact(&self) -> Result<usize, String> {
        self.apply(&self.judge())
    }

    /// Forgets everything read.
    pub fn clear(&self) {
        if let Err(e) = self.locked(|| {
            self.remove();
            Ok(())
        }) {
            log(&format!("gallery: can't clear the text index: {e}"));
        }
    }

    /// When the file last changed and how long it is: another process added to it if it differs.
    pub fn stamp(&self) -> Option<(std::time::SystemTime, u64)> {
        let meta = std::fs::metadata(&self.file).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    }
}

/// Which lines of the file (by picture id and key) hold nothing worth keeping.
#[derive(Debug, Default)]
pub struct Verdicts {
    dead: HashSet<(u64, u64)>,
}

/// The line's picture is as it was read, or is on a drive that's away.
fn still_there(line: &Line, present: &mut impl FnMut(&Path) -> bool) -> bool {
    if line.path.is_empty() {
        return false;
    }
    let path = Path::new(&line.path);
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => {
            let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64);
            key(path, meta.len(), modified) == line.key
        }
        Ok(_) => false,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => !present(path),
        Err(_) => true,
    }
}

/// The drive or share a path is on.
fn volume(path: &Path) -> PathBuf {
    path.components().take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir)).collect()
}
