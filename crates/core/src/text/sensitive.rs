//! What in a page of recognized text is worth hiding before a picture is shared: email addresses,
//! phone numbers, IP addresses, usernames, local paths and likely tokens. [`find`] reads each line
//! across its words (an address an engine split in two is still one match) and says where to
//! put a mask over each. It errs on covering: a false mask is one click to take off, a missed
//! secret is out in the world.

use std::ops::Range;
use std::sync::LazyLock;

use regex_lite::Regex;

use super::{Line, Page, TAB_GAP, Word};
use crate::geom::rect::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Email,
    Phone,
    Ip,
    Username,
    Path,
    Token,
}

impl Kind {
    pub const ALL: [Kind; 6] = [Kind::Email, Kind::Phone, Kind::Ip, Kind::Username, Kind::Path, Kind::Token];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Email => "email",
            Kind::Phone => "phone number",
            Kind::Ip => "ip address",
            Kind::Username => "username",
            Kind::Path => "path",
            Kind::Token => "token",
        }
    }

    fn plural(self) -> &'static str {
        match self {
            Kind::Email => "emails",
            Kind::Phone => "phone numbers",
            Kind::Ip => "ip addresses",
            Kind::Username => "usernames",
            Kind::Path => "paths",
            Kind::Token => "tokens",
        }
    }

    fn article(self) -> &'static str {
        if matches!(self, Kind::Email | Kind::Ip) { "an" } else { "a" }
    }

    /// Which of two kinds wins where matches overlap: the one that says more about what it hides.
    fn rank(self) -> u8 {
        match self {
            Kind::Token => 0,
            Kind::Username => 1,
            Kind::Email => 2,
            Kind::Path => 3,
            Kind::Ip => 4,
            Kind::Phone => 5,
        }
    }
}

/// `kinds` in words: "2 emails and a token", "an ip address, 3 paths and a username".
pub fn summary(kinds: &[Kind]) -> String {
    let parts: Vec<String> = Kind::ALL
        .iter()
        .filter_map(|&kind| match kinds.iter().filter(|k| **k == kind).count() {
            0 => None,
            1 => Some(format!("{} {}", kind.article(), kind.name())),
            n => Some(format!("{n} {}", kind.plural())),
        })
        .collect();
    match parts.as_slice() {
        [] => String::new(),
        [only] => only.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub kind: Kind,
    /// What was matched, as the words read.
    pub text: String,
    /// Where to put a mask, in the picture's pixels.
    pub rect: Rect,
}

#[derive(Clone, Debug)]
struct Hit {
    range: Range<usize>,
    kind: Kind,
}

fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("a valid pattern")
}

/// A match this few characters from the end of a word is taken to run to it.
const EDGE_CHARS: usize = 3;

/// How far, per character in the rest of a word, a mask reaches past where equal-width letters
/// would put the edge of a match: letters differ in width a good deal.
const SLACK: f32 = 0.6;

static EMAIL: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"[A-Za-z0-9._%+\-]+(?:@ ?| ?@)[A-Za-z0-9\-]+(?:\.[A-Za-z0-9\-]+)+"));
static PROMPT: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?:^|[^A-Za-z0-9_.\-@/:])([A-Za-z_][A-Za-z0-9_.\-]*@[A-Za-z0-9][A-Za-z0-9\-]*(?:\.[A-Za-z0-9\-]+)*)"));
static REMOTE: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?:^|\s)(?:ssh|scp|sftp|mosh|rsync)\s+(?:-\S+\s+(?:[0-9]+\s+)?)*$"));
static HANDLE: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?:^|[^A-Za-z0-9_@./\-])(@[A-Za-z0-9_]{2,30})"));
static IPV4: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?:^|[^0-9A-Za-z.])((?:[0-9]{1,3}\.){3}[0-9]{1,3}(?::[0-9]{1,5})?(?:/[0-9]{1,2})?)"));
static IPV6: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?:^|[^0-9A-Za-z:.])(\[?)([0-9A-Fa-f]{0,4}(?::[0-9A-Fa-f]{0,4}){2,8})(\]?(?::[0-9]{1,5})?)"));
static PLUS_PHONE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?:^|[^A-Za-z0-9+])(\+[0-9][0-9 ().\-]{6,26}[0-9])"));
static PHONE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?:^|[^A-Za-z0-9+$€£¥#.,/\-])(\(?[0-9][0-9 ().\-]{6,28}[0-9])"));
static DRIVE: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?:^|[^A-Za-z0-9])([A-Za-z]:[\\/])"));
static UNC: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?:^|[^A-Za-z0-9\\])(\\\\[A-Za-z0-9_.\-]+\\)"));
static HOME: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?:^|[^A-Za-z0-9_.\-/~])(/(?:home|Users|root)/|~[/\\])"));
static PROFILE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#"(?i)(?:^|[^A-Za-z0-9])(?:[A-Za-z]:)?[\\/](?:users|home)[\\/]([^\\/\s:*?"<>|]+)"#));
static PREFIXED: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?:^|[^A-Za-z0-9_\-])((?:gh[pousr]_[A-Za-z0-9]{10,}|github_pat_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_\-]{16,}|xox[abprs]-[A-Za-z0-9\-]{10,}|sk-[A-Za-z0-9_\-]{20,}|[spr]k_(?:live|test)_[A-Za-z0-9]{16,}|(?:AKIA|ASIA)[A-Z0-9]{16}|AIza[A-Za-z0-9_\-]{35}|npm_[A-Za-z0-9]{30,}|hf_[A-Za-z0-9]{30,}|whsec_[A-Za-z0-9]{24,}|SG\.[A-Za-z0-9_\-]{16,}\.[A-Za-z0-9_\-]{16,}))",
    )
});
static JWT: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?:^|[^A-Za-z0-9_\-])(eyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,})"));
static BASIC: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#"(?i)authorization\s*[:=]\s*["']?basic\s+([A-Za-z0-9+/]{8,}={0,2})"#));
static VERSIONED: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)(?:^|[^a-z])(?:version|ver|build|release|rev|v)\.?:?\s*$"));
static BEARER: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)\bbearer\s+([A-Za-z0-9._~+/=\-]{16,})"));
static KEYED: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"(?i)[A-Za-z0-9_\-.]*(?:secret|token|passw(?:or)?d|apikey|api[_\-]key|private[_\-]key|access[_\-]key|credential)[A-Za-z0-9_\-.]*["']?\s{0,2}[:=]\s{0,2}["']?([^\s"',;&]{6,})"#,
    )
});
static LONG: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?:^|[^A-Za-z0-9+_\-/.])([A-Za-z0-9+_\-]{32,}={0,2})"));

/// Extensions a lookalike domain ends in ("icon@2x.png").
const FILE_EXTENSIONS: [&str; 24] = [
    "png", "jpg", "jpeg", "gif", "svg", "webp", "ico", "bmp", "avif", "css", "js", "json", "txt", "pdf", "exe", "dll", "zip", "html", "htm",
    "xml", "log", "lock", "tsx", "jsx",
];
/// What follows an @ in code and docs, not a person.
const AT_WORDS: [&str; 27] = [
    "media", "import", "charset", "supports", "keyframes", "font", "page", "layer", "apply", "tailwind", "param", "return", "returns", "throws", "see",
    "since", "author", "version", "override", "deprecated", "example", "property", "types", "component", "injectable", "input", "output",
];
/// Profile folders every account has.
const SHARED_PROFILES: [&str; 8] = ["public", "default", "shared", "all", "username", "yourname", "name", "user"];

fn alnum(c: char) -> bool {
    c.is_ascii_alphanumeric()
}

fn group(caps: &regex_lite::Captures, n: usize) -> Range<usize> {
    caps.get(n).map_or(0..0, |m| m.range())
}

fn hit(hits: &mut Vec<Hit>, range: Range<usize>, kind: Kind) {
    if !range.is_empty() {
        hits.push(Hit { range, kind });
    }
}

fn email(text: &str, hits: &mut Vec<Hit>) {
    for m in EMAIL.find_iter(text) {
        let domain = m.as_str().rsplit('@').next().unwrap_or("").trim_start();
        let tld = domain.rsplit('.').next().unwrap_or("");
        let genuine = (2..=24).contains(&tld.len()) && tld.chars().all(|c| c.is_ascii_alphabetic());
        if genuine && !FILE_EXTENSIONS.contains(&tld.to_ascii_lowercase().as_str()) {
            hit(hits, m.range(), Kind::Email);
        }
    }
}

fn prompt(text: &str, hits: &mut Vec<Hit>) {
    for caps in PROMPT.captures_iter(text) {
        let range = group(&caps, 1);
        let after = &text[range.end..];
        let at_prompt = after.strip_prefix(':').is_some_and(|rest| rest.starts_with(['~', '/', '\\']))
            || after.strip_prefix(' ').is_some_and(|rest| rest.starts_with(['~', '/']));
        if at_prompt || REMOTE.is_match(&text[..range.start]) {
            hit(hits, range, Kind::Username);
        }
    }
}

fn handle(text: &str, hits: &mut Vec<Hit>) {
    for caps in HANDLE.captures_iter(text) {
        let range = group(&caps, 1);
        let name = &text[range.start + 1..range.end];
        let next = text[range.end..].chars().next();
        let continues = next.is_some_and(|c| alnum(c) || matches!(c, '_' | '@' | '/'));
        let code = AT_WORDS.contains(&name.to_ascii_lowercase().as_str());
        if !continues && !code && name.chars().any(|c| c.is_ascii_alphabetic()) {
            hit(hits, range, Kind::Username);
        }
    }
}

fn ipv4(text: &str, hits: &mut Vec<Hit>) {
    for caps in IPV4.captures_iter(text) {
        let mut range = group(&caps, 1);
        let all = &text[range.clone()];
        let address_len = all.find([':', '/']).unwrap_or(all.len());
        let (address, rest) = all.split_at(address_len);
        let octets: Vec<u32> = address.split('.').filter_map(|o| o.parse().ok()).collect();
        let valid = octets.len() == 4 && octets.iter().all(|o| *o <= 255);
        let local = octets.first() == Some(&127) || octets == [0, 0, 0, 0] || octets == [255, 255, 255, 255];
        let version = VERSIONED.is_match(&text[..range.start]);
        if !valid || local || version {
            continue;
        }
        if let Some(port) = rest.strip_prefix(':')
            && port.split('/').next().and_then(|p| p.parse::<u32>().ok()).is_none_or(|p| p > 65_535)
        {
            range.end = range.start + address_len;
        }
        let after = &text[range.end..];
        let mut next = after.chars();
        let spills = match (next.next(), next.next()) {
            (Some(c), _) if alnum(c) => true,
            (Some('.'), Some(d)) => d.is_ascii_digit(),
            (Some('-' | '+'), Some(d)) => d.is_ascii_alphabetic(),
            _ => false,
        };
        if !spills {
            hit(hits, range, Kind::Ip);
        }
    }
}

fn hex_groups(part: &str) -> Option<Vec<&str>> {
    if part.is_empty() {
        return Some(Vec::new());
    }
    let groups: Vec<&str> = part.split(':').collect();
    groups.iter().all(|g| (1..=4).contains(&g.len())).then_some(groups)
}

fn ipv6_valid(run: &str) -> bool {
    let (left, right) = match run.split_once("::") {
        Some((l, r)) if !r.contains("::") && !l.ends_with(':') && !r.starts_with(':') => (hex_groups(l), hex_groups(r)),
        Some(_) => return false,
        None => return hex_groups(run).is_some_and(|g| g.len() == 8),
    };
    let (Some(left), Some(right)) = (left, right) else { return false };
    let all: Vec<&str> = left.into_iter().chain(right).collect();
    let (digits, unspecified) = (all.iter().map(|g| g.len()).sum::<usize>(), all.is_empty());
    all.len() <= 7 && !unspecified && (all.iter().any(|g| g.len() >= 3) || all.len() >= 3) && digits > 1
}

fn ipv6(text: &str, hits: &mut Vec<Hit>) {
    for caps in IPV6.captures_iter(text) {
        let run = group(&caps, 2);
        let (open, close) = (group(&caps, 1), group(&caps, 3));
        let next = text[close.end..].chars().next();
        if next.is_some_and(alnum) || !ipv6_valid(&text[run.clone()]) {
            continue;
        }
        let bracketed = !open.is_empty() && text[close.clone()].starts_with(']');
        let range = if bracketed { open.start..close.end } else { run.start..run.end };
        hit(hits, range, Kind::Ip);
    }
}

/// The digit groups in `s` with where each sits.
fn digit_groups(s: &str) -> Vec<Range<usize>> {
    let mut groups = Vec::new();
    let mut start = None;
    for (i, c) in s.char_indices() {
        match (c.is_ascii_digit(), start) {
            (true, None) => start = Some(i),
            (false, Some(from)) => {
                groups.push(from..i);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(from) = start {
        groups.push(from..s.len());
    }

    groups
}

fn plus_phone(text: &str, hits: &mut Vec<Hit>) {
    for caps in PLUS_PHONE.captures_iter(text) {
        let range = group(&caps, 1);
        let s = &text[range.clone()];
        let groups = digit_groups(s);
        let digits: usize = groups.iter().map(|g| g.len()).sum();
        let balanced = s.matches('(').count() == s.matches(')').count();
        let shaped = groups.len() <= 7 && groups.iter().skip(1).all(|g| g.len() >= 2 || groups.len() == 1);
        let ends = !text[range.end..].chars().next().is_some_and(alnum);
        if (8..=15).contains(&digits) && balanced && shaped && ends {
            hit(hits, range, Kind::Phone);
        }
    }
}

/// Whether the digit groups `groups` of `s`, with what separates them, read as a phone number
/// written without a country code.
fn national_shape(s: &str, groups: &[Range<usize>]) -> bool {
    let digits: usize = groups.iter().map(|g| g.len()).sum();
    let lens: Vec<usize> = groups.iter().map(|g| g.len()).collect();
    let first = &s[groups[0].clone()];
    let seps: Vec<&str> = groups.windows(2).map(|w| &s[w[0].end..w[1].start]).collect();
    let parens = seps.iter().filter(|sep| sep.contains([')', '('])).count() + usize::from(s[..groups[0].start].contains('('));
    if parens > 0 {
        let at = (0..groups.len()).find(|&i| {
            let opens = s[..groups[i].start].ends_with('(');
            opens && s[groups[i].end..].starts_with(')')
        });
        let Some(at) = at else { return false };
        let plain = |sep: &&str| sep.replace(['(', ')'], "").chars().all(|c| matches!(c, ' ' | '-' | '.'));
        let country = at == 0 || (at == 1 && lens[0] <= 3 && matches!(first, "1" | "7" | "8" | "44" | "49" | "33"));
        let rest = &lens[at + 1..];
        return country
            && (2..=4).contains(&lens[at])
            && !rest.is_empty()
            && rest.iter().all(|l| (2..=8).contains(l))
            && (9..=12).contains(&digits)
            && seps.iter().all(plain);
    }
    let one = seps.first().copied().unwrap_or("");
    if !matches!(one, " " | "-" | ".") || seps.iter().any(|sep| *sep != one) {
        return false;
    }
    if one == "." && lens.len() == 4 && lens.iter().all(|l| *l <= 3) {
        return false;
    }
    if groups.len() == 2 {
        return first.starts_with('0') && (4..=5).contains(&lens[0]) && (6..=7).contains(&lens[1]) && (10..=11).contains(&digits);
    }
    let start = if lens[0] == 1 {
        matches!(first, "1" | "7" | "8")
    } else {
        lens[0] <= 3 || (lens[0] <= 4 && first.starts_with('0'))
    };
    let rest = &lens[1..];
    start && rest.iter().all(|l| (2..=4).contains(l)) && (9..=12).contains(&digits)
}

/// The phone number among groups `i` to `j` of `s` (a stretch of digits and their separators),
/// with the parentheses around its area code; `after` is the text beyond `s`.
fn national(s: &str, groups: &[Range<usize>], (i, j): (usize, usize), after: &str) -> Option<Range<usize>> {
    let spaced = |sep: &str| sep.trim_matches(['(', ')']) == " ";
    if i > 0 && !spaced(&s[groups[i - 1].end..groups[i].start]) {
        return None;
    }
    if j + 1 < groups.len() && !spaced(&s[groups[j].end..groups[j + 1].start]) {
        return None;
    }
    if j + 1 == groups.len() {
        let mut next = after.chars();
        let (a, b) = (next.next(), next.next());
        let longer = matches!((a, b), (Some('.' | ',' | '-'), Some(d)) if d.is_ascii_digit());
        if a.is_some_and(|c| alnum(c) || matches!(c, '%' | '/')) || longer {
            return None;
        }
    }
    let from = if s[..groups[i].start].ends_with('(') { groups[i].start - 1 } else { groups[i].start };
    let to = if s[groups[j].end..].starts_with(')') { groups[j].end + 1 } else { groups[j].end };
    let shifted: Vec<Range<usize>> = groups[i..=j].iter().map(|g| g.start - from..g.end - from).collect();

    national_shape(&s[from..to], &shifted).then_some(from..to)
}

fn phone(text: &str, hits: &mut Vec<Hit>) {
    for caps in PHONE.captures_iter(text) {
        let range = group(&caps, 1);
        let s = &text[range.clone()];
        let groups = digit_groups(s);
        let mut i = 0;
        while i < groups.len() {
            let window = (i..groups.len()).rev().find_map(|j| national(s, &groups, (i, j), &text[range.end..]).map(|w| (j, w)));
            match window {
                Some((j, at)) => {
                    hit(hits, range.start + at.start..range.start + at.end, Kind::Phone);
                    i = j + 1;
                }
                None => i += 1,
            }
        }
    }
}

/// How far the file name that ends a path goes on in `rest` (what follows a space in it): a few
/// plain words, the last with an extension.
fn file_name_ahead(rest: &str) -> Option<usize> {
    let mut len = 0;
    for token in rest.split(' ').take(2) {
        let plain = token.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '(' | ')' | '.' | '\''));
        if token.is_empty() || !plain {
            return None;
        }
        len += token.len();
        let extension = token.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && (1..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()));
        if extension {
            return Some(len);
        }
        len += 1;
    }

    None
}

/// Where a path that begins at `from` ends: at a space only when what follows is more path.
fn path_end(text: &str, from: usize, drive: bool, spaced: bool) -> usize {
    let stops = |i: usize, c: char| c.is_whitespace() || "\"<>|*?'`".contains(c) || (c == ':' && !(drive && i == from + 1));
    let mut end = from;
    loop {
        let run = text[end..].char_indices().find(|&(i, c)| stops(end + i, c)).map_or(text.len(), |(i, _)| end + i);
        end = run;
        let Some(rest) = text[end..].strip_prefix(' ').filter(|_| spaced) else { break };
        let token = rest.split_whitespace().next().unwrap_or("");
        let more = token.starts_with(|c: char| c.is_alphanumeric())
            && token.contains(['\\', '/'])
            && token.chars().nth(1).is_none_or(|c| c != ':');
        if more {
            end += 1;
            continue;
        }
        let last = text[from..end].rsplit(['\\', '/']).next().unwrap_or("");
        match file_name_ahead(rest).filter(|_| !last.contains('.')) {
            Some(len) => end += 1 + len,
            None => break,
        }
    }
    let mut path = &text[from..end];
    while let Some(last) = path.chars().last() {
        let open = path.matches('(').count() > path.matches(')').count();
        let trailing = matches!(last, '.' | ',' | ';' | ':' | '!') || (last == ')' && !open) || (last == ']' && !path.contains('['));
        if !trailing {
            break;
        }
        path = &path[..path.len() - last.len_utf8()];
    }

    from + path.len()
}

fn paths(text: &str, hits: &mut Vec<Hit>) {
    for caps in DRIVE.captures_iter(text) {
        let start = group(&caps, 1).start;
        let end = path_end(text, start, true, true);
        if end - start > 3 {
            hit(hits, start..end, Kind::Path);
        }
    }
    for caps in UNC.captures_iter(text) {
        let range = group(&caps, 1);
        let end = path_end(text, range.start, false, true);
        if end > range.end {
            hit(hits, range.start..end, Kind::Path);
        }
    }
    for caps in HOME.captures_iter(text) {
        let range = group(&caps, 1);
        let end = path_end(text, range.start, false, false);
        if end > range.end {
            hit(hits, range.start..end, Kind::Path);
        }
    }
}

fn profiles(text: &str, hits: &mut Vec<Hit>) {
    for caps in PROFILE.captures_iter(text) {
        let mut range = group(&caps, 1);
        while text[range.clone()].ends_with(['.', ',', ';', ')']) {
            range.end -= 1;
        }
        let name = text[range.clone()].to_lowercase();
        let placeholder = name.starts_with(['%', '<', '{', '$', '[']) || SHARED_PROFILES.contains(&name.as_str());
        if !placeholder {
            hit(hits, range, Kind::Username);
        }
    }
}

fn classes(s: &str) -> (bool, bool, bool) {
    (s.chars().any(|c| c.is_ascii_lowercase()), s.chars().any(|c| c.is_ascii_uppercase()), s.chars().any(|c| c.is_ascii_digit()))
}

fn uuid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
        && parts.iter().zip([8, 4, 4, 4, 12]).all(|(p, n)| p.len() == n && p.chars().all(|c| c.is_ascii_hexdigit()))
}

/// `range` and, when a word that goes on in the same letters follows after a stray space, that
/// word too: an engine can cut a long token in two. A GitHub token has the 36 characters
/// after its prefix and no more.
fn continued(text: &str, range: Range<usize>, github: bool) -> Range<usize> {
    let s = &text[range.clone()];
    let have = if github { s.len().saturating_sub(4) } else { 0 };
    let Some(rest) = text[range.end..].strip_prefix(' ') else { return range };
    let next: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')).collect();
    let (lower, upper, digit) = classes(&next);
    let more = next.len() >= 6 && digit && (lower || upper) && rest[next.len()..].chars().next().is_none_or(|c| !alnum(c));
    let fits = !github || have + next.len() <= 36;
    if more && fits { range.start..range.end + 1 + next.len() } else { range }
}

fn tokens(text: &str, hits: &mut Vec<Hit>) {
    for caps in PREFIXED.captures_iter(text) {
        let range = group(&caps, 1);
        let s = &text[range.clone()];
        let tail_ok = !text[range.end..].chars().next().is_some_and(alnum);
        let random = !s.starts_with("sk-") || s.chars().any(|c| c.is_ascii_digit());
        if tail_ok && random {
            hit(hits, continued(text, range, s.starts_with("gh")), Kind::Token);
        }
    }
    for caps in JWT.captures_iter(text).chain(BEARER.captures_iter(text)).chain(BASIC.captures_iter(text)) {
        hit(hits, group(&caps, 1), Kind::Token);
    }
    for caps in KEYED.captures_iter(text) {
        let range = group(&caps, 1);
        let value = &text[range.clone()];
        let (lower, upper, digit) = classes(value);
        let letters = lower || upper;
        let mixed = letters && digit;
        let strong = value.len() >= 20 && [lower, upper, digit].iter().filter(|c| **c).count() >= 2;
        if !value.contains("://") && (mixed || strong) {
            hit(hits, continued(text, range, value.starts_with("gh")), Kind::Token);
        }
    }
    for caps in LONG.captures_iter(text) {
        let range = group(&caps, 1);
        let s = text[range.clone()].trim_end_matches('=');
        let (lower, upper, digit) = classes(s);
        let hex = s.chars().all(|c| c.is_ascii_hexdigit());
        let kinds: Vec<u8> = s
            .bytes()
            .filter_map(|b| match b {
                b'a'..=b'z' => Some(0),
                b'A'..=b'Z' => Some(1),
                b'0'..=b'9' => Some(2),
                _ => None,
            })
            .collect();
        let changes = kinds.windows(2).filter(|w| w[0] != w[1]).count();
        let random = hex || changes * 6 >= s.len();
        if (lower || upper) && digit && random && !uuid(s) {
            hit(hits, range, Kind::Token);
        }
    }
}

/// Matches that overlap become one: the union, of the kind that says more.
fn settle(mut hits: Vec<Hit>) -> Vec<Hit> {
    hits.sort_by_key(|h| (h.range.start, std::cmp::Reverse(h.range.end), h.kind.rank()));
    let mut out: Vec<Hit> = Vec::new();
    for h in hits {
        match out.last_mut() {
            Some(last) if h.range.start < last.range.end => {
                if h.range.end > last.range.end {
                    last.range.end = h.range.end;
                    if h.kind.rank() < last.kind.rank() {
                        last.kind = h.kind;
                    }
                }
            }
            _ => out.push(h),
        }
    }

    out
}

fn scan(text: &str) -> Vec<Hit> {
    let mut hits = Vec::new();
    email(text, &mut hits);
    prompt(text, &mut hits);
    handle(text, &mut hits);
    ipv4(text, &mut hits);
    ipv6(text, &mut hits);
    plus_phone(text, &mut hits);
    phone(text, &mut hits);
    paths(text, &mut hits);
    profiles(text, &mut hits);
    tokens(text, &mut hits);

    settle(hits)
}

/// An engine reads an O for a zero and an l for a one in numbers: put them back in a word that is
/// mostly digits.
fn digitize(word: &str) -> String {
    let digits = word.chars().filter(char::is_ascii_digit).count();
    let numeric = word.chars().all(|c| c.is_ascii_digit() || "OolI|().,:+-".contains(c));
    if digits < 2 || !numeric {
        return word.to_owned();
    }

    word.chars()
        .map(|c| match c {
            'O' | 'o' => '0',
            'l' | 'I' | '|' => '1',
            c => c,
        })
        .collect()
}

fn plain(c: char) -> char {
    match c {
        '\u{FF20}' => '@',
        '\u{00A0}' => ' ',
        c => c,
    }
}

/// A stretch of a line with no column gap: its words, their text joined by spaces, and where
/// each word sits in it.
struct Run {
    words: Vec<Word>,
    text: String,
    spans: Vec<Range<usize>>,
    height: i32,
}

impl Run {
    fn new(words: Vec<Word>, height: i32) -> Run {
        let mut text = String::new();
        let mut spans = Vec::with_capacity(words.len());
        for word in &words {
            if !text.is_empty() {
                text.push(' ');
            }
            let start = text.len();
            text.extend(digitize(word.text.trim()).chars().map(plain).map(|c| if c == ' ' { '_' } else { c }));
            spans.push(start..text.len());
        }

        Run { words, text, spans, height }
    }

    /// The mask for `range` of the text: the words it touches, a part of the first and last when
    /// it starts or ends inside one, with room to spare.
    fn cover(&self, range: &Range<usize>) -> Option<Rect> {
        let mut out: Option<Rect> = None;
        for (word, span) in self.words.iter().zip(&self.spans) {
            let (from, to) = (range.start.max(span.start), range.end.min(span.end));
            if from >= to {
                continue;
            }
            let chars = self.text[span.clone()].chars().count().max(1);
            let before = self.text[span.start..from].chars().count();
            let through = self.text[span.start..to].chars().count();
            let r = word.rect;
            let unit = (r.w as f32 / chars as f32).max(1.0);
            let after = chars - through;
            let x0 = if before <= EDGE_CHARS {
                r.x
            } else {
                r.x + ((before as f32 - 2.0 - before as f32 * SLACK) * unit).round().max(0.0) as i32
            };
            let x1 = if after <= EDGE_CHARS {
                r.right()
            } else {
                r.x + ((through as f32 + 2.0 + after as f32 * SLACK) * unit).round().min(r.w as f32) as i32
            };
            let part = Rect { x: x0, y: r.y, w: (x1 - x0).max(1), h: r.h };
            out = Some(out.map_or(part, |o| super::union(o, part)));
        }
        let (px, py) = ((self.height / 6).max(2), (self.height / 8).max(1));

        out.map(|r| Rect { x: r.x - px, y: r.y - py, w: r.w + 2 * px, h: r.h + 2 * py })
    }
}

/// A gap between two words this many times the line's height or narrower isn't a space: an
/// engine cut a word in two.
const JOINED_GAP: f32 = 0.12;

/// The stretches of `line` between column gaps, with words that touch made one.
fn runs(line: &Line) -> Vec<Run> {
    let height = line.height();
    let gap = (TAB_GAP * height.max(1) as f32) as i32;
    let joined = (JOINED_GAP * height.max(1) as f32) as i32;
    let mut runs: Vec<Vec<Word>> = Vec::new();
    for word in line.words.iter().filter(|w| !w.text.trim().is_empty()) {
        let space = runs.last().and_then(|run| run.last()).map(|last| word.rect.x - last.rect.right());
        match space {
            Some(space) if space <= joined && space > -height => {
                let last = runs.last_mut().and_then(|run| run.last_mut()).expect("a word came before");
                last.text.push_str(word.text.trim());
                last.rect = super::union(last.rect, word.rect);
            }
            Some(space) if space < gap => runs.last_mut().expect("a run came before").push(word.clone()),
            _ => runs.push(vec![word.clone()]),
        }
    }

    runs.into_iter().map(|words| Run::new(words, height)).collect()
}

/// Everything sensitive on `page`, in reading order, each with the rect to mask.
pub fn find(page: &Page) -> Vec<Match> {
    let mut found = Vec::new();
    for line in &page.lines {
        for run in runs(line) {
            for hit in scan(&run.text) {
                if let Some(rect) = run.cover(&hit.range) {
                    found.push(Match { kind: hit.kind, text: run.text[hit.range].to_owned(), rect });
                }
            }
        }
    }

    found
}

#[cfg(test)]
#[path = "sensitive_tests.rs"]
mod tests;
