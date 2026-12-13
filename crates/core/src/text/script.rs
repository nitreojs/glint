//! Telling a good reading from a bad one. An engine made for one language reads another script as
//! look-alike letters of its own ("coxpaHeHbl" for "сохранены"), and one made for Cyrillic slips
//! look-alikes into Latin words ("Ьу" for "by"). [`tidy`] puts look-alikes back in the script the
//! line is written in, [`doubt`] says how unlikely a line reads, and [`pick`] keeps the likelier
//! reading of each line among several engines'.

use super::{Line, Page, Word};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Script {
    Latin,
    Cyrillic,
    Other,
}

pub fn script(c: char) -> Option<Script> {
    if !c.is_alphabetic() {
        return None;
    }
    Some(match c as u32 {
        0x41..=0x5A | 0x61..=0x7A | 0xC0..=0x24F => Script::Latin,
        0x400..=0x4FF => Script::Cyrillic,
        _ => Script::Other,

    })
}

/// Cyrillic letters that look like Latin ones, and those.
const LOOKALIKES: [(char, char); 26] = [
    ('А', 'A'),
    ('В', 'B'),
    ('Е', 'E'),
    ('К', 'K'),
    ('М', 'M'),
    ('Н', 'H'),
    ('О', 'O'),
    ('Р', 'P'),
    ('С', 'C'),
    ('Т', 'T'),
    ('Х', 'X'),
    ('У', 'Y'),
    ('а', 'a'),
    ('е', 'e'),
    ('о', 'o'),
    ('р', 'p'),
    ('с', 'c'),
    ('у', 'y'),
    ('х', 'x'),
    ('к', 'k'),
    ('Ь', 'b'),
    ('і', 'i'),
    ('ј', 'j'),
    ('ѕ', 's'),
    ('І', 'I'),
    ('Ј', 'J'),
];

fn to_latin(c: char) -> Option<char> {
    LOOKALIKES.iter().find(|(cy, _)| *cy == c).map(|(_, la)| *la)
}

fn to_cyrillic(c: char) -> Option<char> {
    LOOKALIKES.iter().find(|(_, la)| *la == c).map(|(cy, _)| *cy)
}

fn letters(text: &str, of: Script) -> usize {
    text.chars().filter(|c| script(*c) == Some(of)).count()
}

/// `run` (letters only) with the look-alikes of its fewer script in the other's letters, when
/// they all have one: "invоice" with a Cyrillic о is Latin, "Telegram" and "канал" stay apart.
fn mend(run: &str) -> Option<String> {
    let (latin, cyrillic) = (letters(run, Script::Latin), letters(run, Script::Cyrillic));
    if latin == 0 || cyrillic == 0 {
        return None;
    }
    let (fewer, fix): (Script, fn(char) -> Option<char>) =
        if latin >= cyrillic { (Script::Cyrillic, to_latin) } else { (Script::Latin, to_cyrillic) };
    let strays = || run.chars().filter(move |c| script(*c) == Some(fewer));
    if !strays().all(|c| fix(c).is_some()) {
        return None;
    }

    Some(run.chars().map(|c| if script(c) == Some(fewer) { fix(c).unwrap_or(c) } else { c }).collect())
}

/// `text` with each run of letters [`mend`]ed.
fn mend_runs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        out.push_str(&mend(run).unwrap_or_else(|| run.clone()));
        run.clear();
    };
    for c in text.chars() {
        if c.is_alphabetic() {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);

    out
}

/// Puts look-alike letters back into the script around them: a run of letters mostly of one
/// script takes this one's letters for the other's look-alikes, and in a line mostly Latin a word
/// of two or more letters made only of Cyrillic look-alikes is Latin.
pub fn tidy(line: &mut Line) {
    for word in &mut line.words {
        word.text = mend_runs(&word.text);
    }
    let text: String = line.words.iter().map(|w| w.text.as_str()).collect();
    let (latin, cyrillic) = (letters(&text, Script::Latin), letters(&text, Script::Cyrillic));
    if latin < 3 * cyrillic.max(1) / 2 {
        return;
    }
    for word in &mut line.words {
        let cyrillic = letters(&word.text, Script::Cyrillic);
        let only = cyrillic >= 2 && letters(&word.text, Script::Latin) == 0;
        if only && word.text.chars().all(|c| script(c) != Some(Script::Cyrillic) || to_latin(c).is_some()) {
            word.text = word.text.chars().map(|c| to_latin(c).unwrap_or(c)).collect();
        }
    }
}

/// How unlikely `word` reads, 0 for not at all: letters of two scripts, a capital right after a
/// small letter, digits or odd marks inside a run of letters (an apostrophe is English).
fn word_doubt(word: &Word) -> f32 {
    let chars: Vec<char> = word.text.chars().collect();
    let has = |of: Script| chars.iter().any(|c| script(*c) == Some(of));
    let mut doubt = if has(Script::Latin) && has(Script::Cyrillic) { 1.0 } else { 0.0 };
    let flips = chars.windows(2).filter(|p| p[0].is_lowercase() && p[1].is_uppercase()).count();
    doubt += 0.5 * flips as f32;
    let odd = |c: char| c.is_ascii_digit() || matches!(c, '"' | '`' | '<' | '>' | ';' | '|');
    let inside = chars.windows(3).filter(|p| p[0].is_alphabetic() && odd(p[1]) && p[2].is_alphabetic()).count();
    doubt += 0.5 * inside as f32;

    doubt.min(2.0)
}

/// How unlikely `line` reads, per word: about 0 for a sentence, 1 and more for look-alike soup.
pub fn doubt(line: &Line) -> f32 {
    let words: Vec<&Word> = line.words.iter().filter(|w| w.text.chars().any(char::is_alphabetic)).collect();
    if words.is_empty() {
        return 0.0;
    }

    words.iter().map(|w| word_doubt(w)).sum::<f32>() / words.len() as f32
}

/// A line reads this unlikely or worse: another engine is worth asking.
pub const DOUBTFUL: f32 = 0.3;

/// Some line of `page` reads doubtfully.
pub fn doubtful(page: &Page) -> bool {
    page.lines.iter().any(|l| doubt(l) >= DOUBTFUL)
}

fn overlap(a: &Line, b: &Line) -> f32 {
    let (a, b) = (a.rect(), b.rect());
    let Some(i) = a.intersect(&b) else { return 0.0 };
    let area = |r: crate::geom::rect::Rect| r.w as f32 * r.h as f32;

    area(i) / area(a).min(area(b)).max(1.0)
}

/// The likelier reading of each line among `readings` (the first engine's first): a line another
/// engine read with less doubt replaces the first engine's, and lines only another engine found
/// join in where they sit.
pub fn pick(mut readings: Vec<Page>) -> Page {
    if readings.is_empty() {
        return Page::default();
    }
    for page in &mut readings {
        page.lines.iter_mut().for_each(tidy);
    }
    let mut out = readings.remove(0);
    for other in readings {
        let mut taken = vec![false; other.lines.len()];
        for line in &mut out.lines {
            let best = other
                .lines
                .iter()
                .enumerate()
                .filter(|(_, o)| overlap(line, o) >= 0.5)
                .min_by(|(_, a), (_, b)| doubt(a).total_cmp(&doubt(b)));
            if let Some((i, o)) = best {
                taken[i] = true;
                if doubt(o) + 0.05 < doubt(line) {
                    *line = o.clone();
                }
            }
        }
        for (line, _) in other.lines.into_iter().zip(taken).filter(|(l, t)| !t && doubt(l) < DOUBTFUL) {
            if out.lines.iter().all(|o| overlap(o, &line) < 0.2) {
                let y = line.rect().y;
                let at = out.lines.iter().position(|o| o.rect().y > y).unwrap_or(out.lines.len());
                out.lines.insert(at, line);
            }
        }
    }

    out
}
