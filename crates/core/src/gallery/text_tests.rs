use std::io::Write;
use std::path::{Path, PathBuf};

use super::text::{Needle, Store, Text, clean, fold, key};
use super::words;

fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("glint-text-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn store(dir: &Path) -> Store {
    Store::at(dir.join("index").join("text.jsonl"))
}

fn needles(query: &str) -> Vec<Needle> {
    Needle::all(&words(query))
}

fn has(text: &Text, query: &str) -> bool {
    needles(query).iter().all(|n| text.has(n))
}

fn picture(dir: &Path, name: &str, body: &[u8]) -> (PathBuf, u64) {
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    let meta = std::fs::metadata(&path).unwrap();
    let modified = meta.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64;
    let k = key(&path, meta.len(), modified);
    (path, k)
}

fn yes() -> bool {
    true
}

#[test]
fn text_is_kept_lowercase_on_one_line() {
    assert_eq!(clean("Invoice  No.\r\n 4471\n\nTotal: 90 EUR "), "invoice no. 4471 total: 90 eur");
    assert_eq!(clean("   \n "), "");
    assert_eq!(clean("ÀÉ Straße"), "àé straße");
    assert_eq!(clean(&"word ".repeat(10_000)).chars().count(), 20_000);
}

#[test]
fn look_alikes_match_in_words_with_letters_only() {
    let text = Text::new(clean("Password: l0gin 5ecret\nПароль"));
    assert!(has(&text, "login") && has(&text, "secret") && has(&text, "1ogin"));
    assert!(has(&text, "password:") && has(&text, "passw") && has(&text, "пароль"));
    assert!(!has(&text, "logout"));
    assert_eq!(fold("a0b1c"), "aoblc");

    let invoice = Text::new(clean("Invoice 4471 total"));
    assert!(has(&invoice, "lnv0ice"));
    let hello = Text::new(clean("hello world, since fifteen at three pm"));
    for query in ["10", "50", "1", "0", "5", "2015", "ol"] {
        assert!(!has(&hello, query), "{query}");
    }
    let year = Text::new(clean("since 2015 at 3 pm"));
    assert!(has(&year, "2015") && has(&year, "3") && has(&year, "20"));
    assert!(!has(&year, "1o") && !has(&year, "zo15"));
}

#[test]
fn an_excerpt_centres_the_first_match_and_marks_the_cuts() {
    let text = Text::new(clean("the quick brown fox jumps over the lazy dog and keeps running far away from here"));
    let fox = text.excerpt(&needles("fox"), 20).unwrap();
    assert_eq!((fox.before.as_str(), fox.hit.as_str(), fox.after.as_str()), ("ck brown ", "fox", " jumps o"));
    assert_eq!(fox.text(), "…ck brown fox jumps o…");
    assert_eq!(text.excerpt(&needles("the"), 12).unwrap().text(), "the quick br…");
    assert_eq!(text.excerpt(&needles("here"), 12).unwrap().text(), "…ay from here");
    assert!(text.excerpt(&needles("zebra"), 20).is_none());
    assert_eq!(text.excerpt(&needles("lazy quick"), 400).unwrap().hit, "quick");
    assert_eq!(Text::new(clean("short")).excerpt(&needles("ort"), 40).unwrap().text(), "short");
}

#[test]
fn an_excerpt_is_cut_down_around_its_match() {
    let text = Text::new(clean("the quick brown fox jumps over the lazy dog and keeps running far away from here"));
    let wide = text.excerpt(&needles("fox"), 60).unwrap();
    assert_eq!(wide.fit(20).text(), "…k brown fox jumps ov…");
    assert_eq!(wide.fit(3).text(), "…fox…");
    assert_eq!(wide.fit(400), wide);
    let start = text.excerpt(&needles("quick"), 60).unwrap();
    assert_eq!(start.fit(14).text(), "the quick brow…");
}

#[test]
fn lines_append_across_processes_and_the_last_one_wins() {
    let dir = dir("append");
    let store = store(&dir);
    let path = dir.join("a.png");
    assert!(store.load().is_empty() && store.stamp().is_none());
    store.append(1, 10, &path, "first read", yes).unwrap();
    store.append(2, 20, &path, "", yes).unwrap();
    store.append(1, 11, &path, "after the file changed", yes).unwrap();
    std::fs::OpenOptions::new().append(true).open(store.file()).unwrap().write_all(b"{\"id\":9,\"key\":9,\"te").unwrap();
    store.append(3, 30, &path, "after a crash", yes).unwrap();
    store.append(4, 40, &path, "and after it again", yes).unwrap();

    let reads = store.load();
    assert_eq!(reads.len(), 4);
    assert!(reads.get(1, 10).is_none());
    assert!(reads.get(1, 11).unwrap().has(&Needle::new("changed")));
    assert!(reads.get(2, 20).unwrap().is_empty());
    assert!(reads.get(3, 30).is_some() && reads.get(4, 40).is_some());
    assert_eq!(store.pictures(), 4);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn turning_it_off_deletes_the_index_instead_of_writing() {
    let dir = dir("off");
    let store = store(&dir);
    let path = dir.join("a.png");
    store.append(1, 1, &path, "kept", yes).unwrap();
    std::fs::write(dir.join("index").join("text.4242.tmp"), "left over").unwrap();

    let before = store.append(2, 2, &path, "never", || false).unwrap();

    assert_eq!(before, None);
    assert!(store.stamp().is_none());
    assert!(!dir.join("index").join("text.4242.tmp").exists());
    let calls = std::cell::Cell::new(0);
    let after = store.append(3, 3, &path, "turned off meanwhile", || {
        calls.set(calls.get() + 1);
        calls.get() < 2
    });
    assert_eq!(after, Ok(None));
    assert!(store.stamp().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn compaction_drops_what_changed_or_went_and_leaves_the_rest() {
    let dir = dir("compact");
    let store = store(&dir);
    let (kept, kept_key) = picture(&dir, "kept.png", b"one");
    let (changed, changed_key) = picture(&dir, "changed.png", b"two");
    let (gone, gone_key) = picture(&dir, "gone.png", b"three");
    store.append(1, kept_key, &kept, "kept", yes).unwrap();
    store.append(2, changed_key, &changed, "changed since", yes).unwrap();
    store.append(3, gone_key, &gone, "deleted since", yes).unwrap();
    store.append(1, kept_key, &kept, "kept", yes).unwrap();
    store.append(5, 5, Path::new(""), "from before paths were kept", yes).unwrap();
    std::fs::write(&changed, b"edited and longer").unwrap();
    std::fs::remove_file(&gone).unwrap();

    let dropped = store.compact();

    assert_eq!(dropped, Ok(4));
    let after = store.load();
    assert_eq!(after.len(), 1);
    assert!(after.get(1, kept_key).unwrap().has(&Needle::new("kept")));
    assert_eq!(store.compact(), Ok(0));
    assert_eq!(std::fs::read_dir(dir.join("index")).unwrap().count(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_drive_that_is_away_keeps_its_entries() {
    let dir = dir("away");
    let store = store(&dir);
    let away = dir.join("unplugged");
    store.append(1, 1, &away.join("a.png"), "on a drive that is unplugged", yes).unwrap();
    store.append(2, 2, &dir.join("nowhere").join("b.png"), "in a folder that went", yes).unwrap();

    let verdicts = store.judge_with(|path| !path.starts_with(&away));
    let dropped = store.apply(&verdicts);

    assert_eq!(dropped, Ok(1));
    let after = store.load();
    assert!(after.get(1, 1).is_some() && after.get(2, 2).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn verdicts_leave_what_was_added_while_they_were_made() {
    let dir = dir("grew");
    let store = store(&dir);
    let (gone, gone_key) = picture(&dir, "gone.png", b"one");
    let (kept, kept_key) = picture(&dir, "kept.png", b"two");
    let (again, again_key) = picture(&dir, "again.png", b"three");
    store.append(1, gone_key, &gone, "deleted", yes).unwrap();
    store.append(2, kept_key, &kept, "kept", yes).unwrap();
    store.append(3, again_key, &again, "read before", yes).unwrap();
    std::fs::remove_file(&gone).unwrap();
    std::fs::remove_file(&again).unwrap();
    let verdicts = store.judge();

    store.append(4, 4, &kept, "read while judging", yes).unwrap();
    store.append(3, 99, &again, "read again meanwhile", yes).unwrap();
    let dropped = store.apply(&verdicts);

    assert_eq!(dropped, Ok(2));
    let after = store.load();
    assert!(after.get(1, gone_key).is_none() && after.get(3, again_key).is_none());
    assert!(after.get(2, kept_key).is_some() && after.get(4, 4).is_some() && after.get(3, 99).is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_load_says_how_much_of_the_file_it_read() {
    let dir = dir("bytes");
    let store = store(&dir);
    store.append(1, 1, &dir, "first", yes).unwrap();
    let first = store.load();
    store.append(2, 2, &dir, "second", yes).unwrap();

    assert!(first.bytes() > 0);
    assert_eq!(store.load().bytes(), store.stamp().unwrap().1);
    assert!(first.bytes() < store.stamp().unwrap().1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pictures_are_counted_once_however_often_they_were_read() {
    let dir = dir("count");
    let store = store(&dir);
    assert_eq!(store.pictures(), 0);
    for (id, key) in [(1, 1), (2, 2), (1, 3), (1, 4)] {
        store.append(id, key, &dir, "x", yes).unwrap();
    }
    assert_eq!(store.pictures(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clearing_forgets_everything_and_is_fine_twice() {
    let dir = dir("clear");
    let store = store(&dir);
    store.append(1, 1, &dir, "x", yes).unwrap();
    std::fs::write(dir.join("index").join("text.99.tmp"), "x").unwrap();
    store.clear();
    store.clear();
    assert!(store.load().is_empty());
    assert!(!dir.join("index").join("text.99.tmp").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_key_follows_the_file_and_not_the_thumbnails() {
    let p = Path::new(r"C:\caps\a.png");
    let k = key(p, 1000, 55);
    #[cfg(not(target_os = "linux"))]
    assert_eq!(k, key(Path::new("c:/CAPS/A.png"), 1000, 55));
    assert_ne!(k, key(p, 1001, 55));
    assert_ne!(k, key(p, 1000, 56));
}
