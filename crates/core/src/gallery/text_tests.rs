use std::collections::HashMap;
use std::io::Write;

use super::text::{Store, Text, clean, fold};
use super::words;

fn store(name: &str) -> Store {
    let dir = std::env::temp_dir().join(format!("glint-text-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    Store::at(dir.join("text.jsonl"))
}

fn remove(store: &Store) {
    let _ = std::fs::remove_dir_all(store.file().parent().unwrap());
}

#[test]
fn text_is_kept_lowercase_on_one_line() {
    assert_eq!(clean("Invoice  No.\r\n 4471\n\nTotal: 90 EUR "), "invoice no. 4471 total: 90 eur");
    assert_eq!(clean("   \n "), "");
    assert_eq!(clean("ÀÉ Straße"), "àé straße");
    assert_eq!(clean(&"word ".repeat(10_000)).chars().count(), 20_000);
}

#[test]
fn recognition_mix_ups_still_match() {
    let text = Text::new(clean("Password: l0gin 5ecret\nПароль"));
    assert!(text.has("login") && text.has("secret") && text.has("1ogin"));
    assert!(text.has("password:") && text.has("passw"));
    assert!(text.has("пароль"));
    assert!(!text.has("logout"));
    assert_eq!(fold("a0b1c"), "aoblc");
}

#[test]
fn an_excerpt_centres_the_first_match_and_marks_the_cuts() {
    let text = Text::new(clean("the quick brown fox jumps over the lazy dog and keeps running far away from here"));
    assert_eq!(text.excerpt(&words("fox"), 20).as_deref(), Some("…ck brown fox jumps o…"));
    assert_eq!(text.excerpt(&words("the"), 12).as_deref(), Some("the quick br…"));
    assert_eq!(text.excerpt(&words("here"), 12).as_deref(), Some("…ay from here"));
    assert_eq!(text.excerpt(&words("zebra"), 20), None);
    assert_eq!(text.excerpt(&words("lazy quick"), 400).as_deref(), Some(text.excerpt(&words("quick"), 400).unwrap().as_str()));
    assert_eq!(Text::new(clean("short")).excerpt(&words("ort"), 40).as_deref(), Some("short"));
}

#[test]
fn lines_append_across_processes_and_the_last_one_wins() {
    let store = store("append");
    assert!(store.load().is_empty() && store.stamp().is_none());
    store.append(1, 10, "first read").unwrap();
    store.append(2, 20, "").unwrap();
    store.append(1, 11, "after the file changed").unwrap();
    let mut file = std::fs::OpenOptions::new().append(true).open(store.file()).unwrap();
    file.write_all(b"{\"id\":9,\"key\":9,\"te\n").unwrap();
    store.append(3, 30, "after a crash").unwrap();

    let reads = store.load();
    assert_eq!(reads.len(), 3);
    assert!(reads.get(1, 10).is_none());
    assert!(reads.get(1, 11).unwrap().has("changed"));
    assert!(reads.get(2, 20).unwrap().is_empty());
    assert!(reads.get(3, 30).is_some());
    remove(&store);
}

#[test]
fn compaction_drops_what_changed_or_went_and_leaves_the_rest() {
    let store = store("compact");
    store.append(1, 10, "kept").unwrap();
    store.append(2, 20, "changed since").unwrap();
    store.append(3, 30, "deleted since").unwrap();
    store.append(1, 10, "kept").unwrap();
    let reads = store.load();
    let live: HashMap<u64, u64> = [(1, 10), (2, 21)].into_iter().collect();

    let compacted = store.compact(&reads, &live);

    assert_eq!(compacted, Ok(true));
    let after = store.load();
    assert_eq!(after.len(), 1);
    assert!(after.get(1, 10).unwrap().has("kept"));
    assert_eq!(std::fs::read_to_string(store.file()).unwrap().lines().count(), 1);
    assert_eq!(store.compact(&after, &live), Ok(false));
    assert_eq!(std::fs::read_dir(store.file().parent().unwrap()).unwrap().count(), 1);

    store.append(4, 40, "added by another process meanwhile").unwrap();
    assert_eq!(store.compact(&after, &HashMap::new()), Ok(false));
    assert_eq!(store.load().len(), 2);
    remove(&store);
}

#[test]
fn clearing_forgets_everything_and_is_fine_twice() {
    let store = store("clear");
    store.append(1, 1, "x").unwrap();
    store.clear();
    store.clear();
    assert!(store.load().is_empty());
    remove(&store);
}
