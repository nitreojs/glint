use super::*;

fn page_of(lines: &[&str]) -> Page {
    let lines = lines
        .iter()
        .enumerate()
        .map(|(row, text)| {
            let mut x = 10;
            let words = text
                .split(' ')
                .filter(|w| !w.is_empty())
                .map(|w| {
                    let width = 8 * w.chars().count() as i32;
                    let word = Word { text: w.into(), rect: Rect { x, y: 10 + 24 * row as i32, w: width, h: 14 } };
                    x += width + 8;
                    word
                })
                .collect();
            Line { words }
        })
        .collect();
    Page { lines }
}

fn found(text: &str) -> Vec<(Kind, String)> {
    find(&page_of(&[text])).into_iter().map(|m| (m.kind, m.text)).collect()
}

fn only(text: &str, kind: Kind, matched: &str) {
    assert_eq!(found(text), [(kind, matched.to_owned())], "{text}");
}

fn nothing(text: &str) {
    assert_eq!(found(text), [], "{text}");
}

#[test]
fn emails_are_found_in_prose_and_punctuation() {
    only("Send the invoice to billing@example.com by Friday", Kind::Email, "billing@example.com");
    only("Contact: john.doe+tag@mail.example.co.uk.", Kind::Email, "john.doe+tag@mail.example.co.uk");
    only("(maria_s@uni-bonn.de)", Kind::Email, "maria_s@uni-bonn.de");
    only("e-mail:alex@glint.dev", Kind::Email, "alex@glint.dev");
}

#[test]
fn emails_an_engine_split_are_still_one_match() {
    only("write to billing @example.com today", Kind::Email, "billing @example.com");
    only("write to billing@ example.com today", Kind::Email, "billing@ example.com");
    let page = page_of(&["write to billing @example.com today"]);
    let m = &find(&page)[0];
    let (billing, domain) = (page.lines[0].words[2].rect, page.lines[0].words[3].rect);
    assert!(m.rect.x <= billing.x && m.rect.right() >= domain.right(), "{:?} covers both words", m.rect);
}

#[test]
fn lookalikes_of_emails_are_left_alone() {
    nothing("icon@2x.png sits in the assets folder");
    nothing("meet at 5 @ 3.50 each");
    nothing("a@b is not an address");
    nothing("npm install react@latest lodash@4.17.21");
    nothing("user@localhost");
}

#[test]
fn phone_numbers_come_in_many_formats() {
    only("Call +1 (555) 123-4567 now", Kind::Phone, "+1 (555) 123-4567");
    only("Tel: +44 20 7946 0958", Kind::Phone, "+44 20 7946 0958");
    only("Тел. +7 (999) 123-45-67", Kind::Phone, "+7 (999) 123-45-67");
    only("phone +79991234567 ok", Kind::Phone, "+79991234567");
    only("(555) 123-4567", Kind::Phone, "(555) 123-4567");
    only("555-123-4567", Kind::Phone, "555-123-4567");
    only("555.123.4567", Kind::Phone, "555.123.4567");
    only("555 123 4567", Kind::Phone, "555 123 4567");
    only("8 (999) 123-45-67", Kind::Phone, "8 (999) 123-45-67");
    only("1-800-555-0199", Kind::Phone, "1-800-555-0199");
    only("020 7946 0958", Kind::Phone, "020 7946 0958");
    only("07911 123456", Kind::Phone, "07911 123456");
    only("01 23 45 67 89", Kind::Phone, "01 23 45 67 89");
}

#[test]
fn numbers_that_are_not_phone_numbers_are_left_alone() {
    nothing("Created 2024-12-13 at 10:30:45");
    nothing("13.12.2024 and 12/13/2024");
    nothing("version 10.0.19045.3693 build 22631");
    nothing("v2.1.0");
    nothing("Total: $1,234,567.89 (3 items)");
    nothing("order 1234567890123 shipped");
    nothing("1920 1080 60");
    nothing("ISBN 978-3-16-148410-0");
    nothing("4111 1111 1111 1111");
    nothing("+5 points, +12 more, +100 XP");
    nothing("1.5 GB of 2.0 GB used");
    nothing("123456");
    nothing("room 12 floor 3");
}

#[test]
fn a_phone_number_next_to_a_date_is_still_found() {
    only("2024-12-13 555-123-4567", Kind::Phone, "555-123-4567");
}

#[test]
fn ip_addresses_have_ports_and_masks() {
    only("Connected to 192.168.1.20", Kind::Ip, "192.168.1.20");
    only("listening on 10.0.0.5:8080/api", Kind::Ip, "10.0.0.5:8080");
    only("route 172.16.0.0/12 via gw", Kind::Ip, "172.16.0.0/12");
    only("addr 203.0.113.7.", Kind::Ip, "203.0.113.7");
    only("peer 8.8.8.8:99999", Kind::Ip, "8.8.8.8");
    only("inet6 fe80::1c2d:3e4f:5a6b:7c8d", Kind::Ip, "fe80::1c2d:3e4f:5a6b:7c8d");
    only("2001:db8::ff00:42:8329", Kind::Ip, "2001:db8::ff00:42:8329");
    only("[2001:db8::1]:8443", Kind::Ip, "[2001:db8::1]:8443");
    only("2001:0db8:85a3:0000:0000:8a2e:0370:7334", Kind::Ip, "2001:0db8:85a3:0000:0000:8a2e:0370:7334");
}

#[test]
fn octets_an_engine_misread_are_put_back() {
    only("host 192.168.l.O5", Kind::Ip, "192.168.1.05");
}

#[test]
fn things_that_look_like_addresses_are_left_alone() {
    nothing("localhost 127.0.0.1:3000");
    nothing("bind 0.0.0.0");
    nothing("mask 255.255.255.255");
    nothing("version 1.2.3.4.5");
    nothing("999.1.1.1");
    nothing("v10.1.2.3");
    nothing("at 10:30:45");
    nothing("mac aa:bb:cc:dd:ee:ff");
    nothing("loopback ::1");
    nothing("scope std::vector and a::b");
}

#[test]
fn usernames_are_handles_prompts_and_profile_folders() {
    only("thanks @alex_dev for the fix", Kind::Username, "@alex_dev");
    only("(@maria)", Kind::Username, "@maria");
    only("alex@desktop:~$ ls", Kind::Username, "alex@desktop");
    only("root@srv-01:/var/www# nginx -t", Kind::Username, "root@srv-01");
    only("alex@DESKTOP-4F2K ~ $ git status", Kind::Username, "alex@DESKTOP-4F2K");
    only("ssh deploy@10.0.0.5", Kind::Username, "deploy@10.0.0.5");
    only("ssh -p 2222 deploy@build-box", Kind::Username, "deploy@build-box");
}

#[test]
fn the_user_segment_of_a_profile_folder_is_a_username() {
    let hits = found("see D:\\Backup\\Users\\alex\\Desktop");
    assert_eq!(hits, [(Kind::Path, "D:\\Backup\\Users\\alex\\Desktop".to_owned())]);
    let mut profile = Vec::new();
    profiles("in \\Users\\alex\\Desktop and \\Users\\Public", &mut profile);
    assert_eq!(profile.len(), 1, "{profile:?}");
    let hits = found("in /home/maria and more");
    assert!(hits.iter().any(|(k, t)| *k == Kind::Path && t == "/home/maria") || hits.contains(&(Kind::Username, "maria".into())), "{hits:?}");
}

#[test]
fn code_and_docs_with_an_at_sign_are_left_alone() {
    nothing("@media (min-width: 600px) { }");
    nothing("@import url(x.css);");
    nothing("npm i @types/node @babel/core");
    nothing("@Override public void run");
    nothing("{@param name the thing}");
    nothing("use @ for mentions");
}

#[test]
fn local_paths_are_found_whole() {
    only("Settings saved to C:\\Users\\alex\\Documents.", Kind::Path, "C:\\Users\\alex\\Documents");
    only("open D:/work/glint/src/main.rs now", Kind::Path, "D:/work/glint/src/main.rs");
    only("C:\\Program Files\\Glint\\glint.exe is running", Kind::Path, "C:\\Program Files\\Glint\\glint.exe");
    only("copy to \\\\nas01\\media\\photos", Kind::Path, "\\\\nas01\\media\\photos");
    only("run ~/projects/glint/target", Kind::Path, "~/projects/glint/target");
    only("cd /home/maria/Downloads", Kind::Path, "/home/maria/Downloads");
    only("saved /Users/Maria Lopez/Desktop/shot.png ok", Kind::Path, "/Users/Maria");
    only("log at ~\\AppData\\Local\\glint\\log.txt", Kind::Path, "~\\AppData\\Local\\glint\\log.txt");
}

#[test]
fn urls_and_ordinary_slashes_are_not_paths() {
    nothing("see https://example.com/home/page and http://x.org/Users/list");
    nothing("press and/or choose A/B");
    nothing("the 24/7 line, 50/50 odds");
    nothing("Note:/ is not a drive");
    nothing("C:\\ alone is a drive");
}

#[test]
fn tokens_with_known_prefixes_are_found() {
    only("token ghp_0123456789abcdefghijABCDEFGHIJ0123456789", Kind::Token, "ghp_0123456789abcdefghijABCDEFGHIJ0123456789");
    only("github_pat_11ABCDEFG0abcdefghijkl_mnopqrstuvwxyz0123456789", Kind::Token, "github_pat_11ABCDEFG0abcdefghijkl_mnopqrstuvwxyz0123456789");
    only("glpat-xxxxxxxxxxxxxxxxxxxx", Kind::Token, "glpat-xxxxxxxxxxxxxxxxxxxx");
    only("xoxb-1234567890-abcdefghij", Kind::Token, "xoxb-1234567890-abcdefghij");
    only("OPENAI sk-proj-Ab3dEf6hIj9kLm2nOp5qRs8tUv1w", Kind::Token, "sk-proj-Ab3dEf6hIj9kLm2nOp5qRs8tUv1w");
    only("STRIPE sk_live_4eC39HqLyjWDarjtT1zdp7dc", Kind::Token, "sk_live_4eC39HqLyjWDarjtT1zdp7dc");
    only("aws AKIAIOSFODNN7EXAMPLE", Kind::Token, "AKIAIOSFODNN7EXAMPLE");
    only("key AIzaSyA-1234567890abcdefghijklmnopqrstu", Kind::Token, "AIzaSyA-1234567890abcdefghijklmnopqrstu");
    only("jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.abcDEF123_-xyzABC", Kind::Token, "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.abcDEF123_-xyzABC");
    only("Authorization: Bearer abc123DEF456ghi789JKL", Kind::Token, "abc123DEF456ghi789JKL");
}

#[test]
fn secrets_named_as_such_are_found_by_their_value() {
    only("API_KEY=hunter2hunter2", Kind::Token, "hunter2hunter2");
    only("password: hunter22", Kind::Token, "hunter22");
    only("\"client_secret\": \"a1b2c3d4e5\"", Kind::Token, "a1b2c3d4e5");
    only("GET /cb?access_token=Zx81Qm0pLk", Kind::Token, "Zx81Qm0pLk");
}

#[test]
fn long_random_strings_are_likely_tokens() {
    only("secret 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08", Kind::Token, "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08");
    only("data dGhpcyBpcyBhIHRlc3Qgb2YgYmFzZTY0IGVuY29kaW5nIHN0cmluZw0123", Kind::Token, "dGhpcyBpcyBhIHRlc3Qgb2YgYmFzZTY0IGVuY29kaW5nIHN0cmluZw0123");
}

#[test]
fn words_numbers_and_ids_that_are_not_tokens_are_left_alone() {
    nothing("sk-learn-compatible-estimator-api");
    nothing("password: required");
    nothing("Password: ********");
    nothing("max_tokens=100000");
    nothing("token: expired");
    nothing("550e8400-e29b-41d4-a716-446655440000 is the id");
    nothing("my-very-long-article-title-from-2024-about-the-new-editor");
    nothing("https://example.com/a/very-long-path-segment-0123456789abcdefghijklmnop");
    nothing("123456789012345678901234567890123456789012");
    nothing("Donaudampfschifffahrtsgesellschaftskapitaensmuetze");
    nothing("IMG_20241213_103045_123456789.jpg");
}

#[test]
fn ordinary_ui_text_has_nothing_to_hide() {
    for line in [
        "File  Edit  View  Help",
        "Settings saved. Restart glint to apply the change.",
        "Screenshots: 128 items, 4.2 GB, last changed 3 minutes ago",
        "Save as PNG, JPG or WebP (quality 90)",
        "Press Ctrl+Shift+4 to capture a region, then Enter to copy",
        "Downloading update 0.6.1 (12.4 MB of 31.0 MB) - 40%",
        "Window 1920x1080 at 144 Hz, scale 125%",
        "Use the arrow keys, or press Tab/Shift+Tab to move.",
        "Нажмите Enter, чтобы сохранить снимок на диск",
        "Error 0x80070005: Access is denied. Try again.",
        "Tue Dec 13 10:30:45 2026 - Build #2481 passed in 3m 12s",
        "https://github.com/nitreojs/glint/releases/tag/v0.6.0",
        "Copyright 2026 Glint Contributors. All rights reserved.",
        "Page 3 of 12 | 1,024 results | Sort by: Relevance",
        "Battery 87% - 5 h 12 min remaining",
    ] {
        nothing(line);
    }
}

#[test]
fn several_kinds_on_one_line_each_get_their_own_match() {
    let hits = found("mail a@b.io from 10.1.2.3 with token ghp_0123456789abcdefghijABCDEFGHIJ0123456789");
    let kinds: Vec<Kind> = hits.iter().map(|h| h.0).collect();
    assert_eq!(kinds, [Kind::Email, Kind::Ip, Kind::Token]);
}

#[test]
fn a_match_inside_a_larger_one_is_not_reported_twice() {
    let hits = found("C:\\Users\\alex\\Desktop\\192.168.0.9\\notes.txt");
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].0, Kind::Path);
    let hits = found("alex@desktop.local:~$");
    assert_eq!(hits, [(Kind::Username, "alex@desktop.local".to_owned())]);
}

#[test]
fn matches_overlapping_in_part_become_one_with_the_likelier_kind() {
    let hits = settle(vec![
        Hit { range: 0..10, kind: Kind::Phone },
        Hit { range: 6..16, kind: Kind::Token },
        Hit { range: 20..24, kind: Kind::Ip },
    ]);

    let shape: Vec<(Range<usize>, Kind)> = hits.into_iter().map(|h| (h.range, h.kind)).collect();

    assert_eq!(shape, [(0..16, Kind::Token), (20..24, Kind::Ip)]);
}

#[test]
fn columns_are_not_read_across() {
    let words = |texts: &[(&str, i32)]| Line {
        words: texts.iter().map(|(t, x)| Word { text: (*t).into(), rect: Rect { x: *x, y: 0, w: 8 * t.len() as i32, h: 14 } }).collect(),
    };
    let apart = Page { lines: vec![words(&[("billing", 0), ("@example.com", 400)])] };
    let near = Page { lines: vec![words(&[("billing", 0), ("@example.com", 70)])] };

    assert_eq!(find(&apart), []);
    assert_eq!(find(&near).len(), 1);
}

#[test]
fn a_mask_covers_whole_words_with_room_to_spare() {
    let page = page_of(&["mail billing@example.com today"]);
    let word = page.lines[0].words[1].rect;

    let m = &find(&page)[0];

    assert!(m.rect.x < word.x && m.rect.right() > word.right());
    assert!(m.rect.y < word.y && m.rect.bottom() > word.bottom());
    assert!(m.rect.x >= word.x - 4 && m.rect.right() <= word.right() + 4, "room, not a lot of it: {:?} for {word:?}", m.rect);
    let next = page.lines[0].words[2].rect;
    assert!(m.rect.right() <= next.x, "stays off the next word");
}

#[test]
fn a_mask_covers_the_matched_part_of_a_word_and_a_little_more() {
    let page = page_of(&["Email:john@x.com, please"]);
    let word = page.lines[0].words[0].rect;

    let m = &find(&page)[0];

    assert_eq!(m.text, "john@x.com");
    assert!(m.rect.x <= word.x + 6 * 8, "from the address: {:?} in {word:?}", m.rect);
    assert!(m.rect.right() >= word.x + 16 * 8, "through its end");
    assert!(m.rect.right() <= word.right() + 4, "not into the next word");
}

/// A word whose letters are 4 px wide (i, l, _), 14 px (W) or 8 px, laid out from `x`.
fn proportional(text: &str, x: i32) -> (Word, Vec<i32>) {
    let mut at = x;
    let mut edges = vec![x];
    for c in text.chars() {
        at += match c {
            'i' | 'l' | '_' => 4,
            'W' => 14,
            _ => 8,
        };
        edges.push(at);
    }

    (Word { text: text.into(), rect: Rect { x, y: 10, w: at - x, h: 14 } }, edges)
}

#[test]
fn a_mask_reaches_a_secret_whatever_the_widths_of_the_letters_around_it() {
    for (before, after) in [("iiiiiiii=", ""), ("WWWWWWWW=", ""), ("iiiiiiii=", ",WWWWWWWWWWWW"), ("WWWWWWWW=", ",iiiiiiiiiiiiiiiiiiiiii")] {
        for body in ["i", "W"] {
            let secret: String = format!("ghp_{}", body.repeat(36));
            let (word, edges) = proportional(&format!("{before}{secret}{after}"), 20);
            let page = Page { lines: vec![Line { words: vec![word] }] };

            let found = find(&page);

            let from = before.chars().count();
            let (start, end) = (edges[from], edges[from + secret.chars().count()]);
            assert_eq!(found.len(), 1, "{before}{secret}{after}: {found:?}");
            assert!(found[0].rect.x <= start, "{before}{secret}{after}: starts at {} after {start}", found[0].rect.x);
            assert!(found[0].rect.right() >= end, "{before}{secret}{after}: ends at {} before {end}", found[0].rect.right());
        }
    }
}

#[test]
fn a_match_a_few_letters_from_the_end_of_a_word_runs_to_it() {
    let page = page_of(&["see (a@b.io)"]);
    let word = page.lines[0].words[1].rect;

    let m = &find(&page)[0];

    assert!(m.rect.x <= word.x && m.rect.right() >= word.right(), "{:?} in {word:?}", m.rect);
}

#[test]
fn basic_authorization_is_a_token_and_prose_about_it_is_not() {
    only("Authorization: Basic dXNlcjpwYXNzd29yZDEyMw==", Kind::Token, "dXNlcjpwYXNzd29yZDEyMw==");
    nothing("Basic Configuration and basic troubleshooting");
}

#[test]
fn four_part_numbers_after_a_version_word_are_not_addresses() {
    nothing("version 1.2.3.4 is out");
    nothing("Build: 10.2.3.4");
    nothing("Release v. 1.2.3.4");
    nothing("agent 1.2.3.4-beta");
    only("server 10.2.3.4 is up", Kind::Ip, "10.2.3.4");
}

#[test]
fn matches_come_in_reading_order() {
    let page = page_of(&["first 10.0.0.1", "second a@b.io and +1 555 123 4567"]);

    let kinds: Vec<Kind> = find(&page).into_iter().map(|m| m.kind).collect();

    assert_eq!(kinds, [Kind::Ip, Kind::Email, Kind::Phone]);
    assert!(find(&page)[2].rect.y > find(&page)[0].rect.y);
}

#[test]
fn kinds_are_told_in_words() {
    use Kind::*;

    assert_eq!(summary(&[]), "");
    assert_eq!(summary(&[Token]), "a token");
    assert_eq!(summary(&[Email]), "an email");
    assert_eq!(summary(&[Token, Email, Email]), "2 emails and a token");
    assert_eq!(summary(&[Ip, Path, Path, Path, Username]), "an ip address, a username and 3 paths");
    assert_eq!(summary(&[Phone, Phone]), "2 phone numbers");
    assert_eq!(summary(&[Ip, Ip]), "2 ip addresses");
}

fn touching(parts: &[(&str, i32)], height: i32) -> Page {
    let mut x = 10;
    let words = parts
        .iter()
        .map(|(text, gap)| {
            x += gap;
            let word = Word { text: (*text).into(), rect: Rect { x, y: 10, w: 11 * text.len() as i32, h: height } };
            x += word.rect.w;
            word
        })
        .collect();

    Page { lines: vec![Line { words }] }
}

#[test]
fn a_token_an_engine_cut_in_two_with_no_gap_is_one_token() {
    for gap in [0, 1, 2] {
        let page = touching(&[("token:", 0), ("ghp_8fK2mQ9xLr4TzW7vN1", 12), ("bY6cH3sJOdP5aE", gap)], 22);

        let found = find(&page);

        assert_eq!(found.len(), 1, "gap {gap}: {found:?}");
        assert_eq!((found[0].kind, found[0].text.as_str()), (Kind::Token, "ghp_8fK2mQ9xLr4TzW7vN1bY6cH3sJOdP5aE"));
        let (first, second) = (page.lines[0].words[1].rect, page.lines[0].words[2].rect);
        assert!(found[0].rect.x <= first.x && found[0].rect.right() >= second.right(), "{:?} covers both halves", found[0].rect);
    }
}

#[test]
fn a_token_cut_in_two_at_a_space_is_one_token_too() {
    let page = touching(&[("token:", 0), ("ghp_8fK2mQ9xLr4TzW7vN1", 12), ("bY6cH3sJOdP5aE", 6)], 22);

    let found = find(&page);

    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].text, "ghp_8fK2mQ9xLr4TzW7vN1 bY6cH3sJOdP5aE");
    assert!(found[0].rect.right() >= page.lines[0].words[2].rect.right());
}

#[test]
fn a_word_after_a_token_that_does_not_continue_it_is_left_alone() {
    only("token: ghp_8fK2mQ9xLr4TzW7vN1bY6cH3sJOdP5aE expires soon", Kind::Token, "ghp_8fK2mQ9xLr4TzW7vN1bY6cH3sJOdP5aE");
    only("API_KEY=hunter2hunter2 expires", Kind::Token, "hunter2hunter2");
    let page = touching(&[("API_KEY=hunter2hunter2", 0), ("expires", 12)], 22);
    assert_eq!(find(&page)[0].text, "hunter2hunter2");
    let apart = touching(&[("see", 0), ("billing@example", 12), (".com", 6)], 22);
    assert_eq!(find(&apart), [], "a real space isn't joined");
}

#[test]
fn words_with_a_real_space_between_are_not_joined() {
    let page = touching(&[("phone:", 0), ("+44", 12), ("20", 11), ("7946", 11), ("0958", 11)], 22);

    let found = find(&page);

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].text, "+44 20 7946 0958");
}

#[test]
fn a_path_goes_on_past_a_space_to_its_file_name() {
    only("file: C:\\Users\\anna\\Documents\\taxes 2026.pdf", Kind::Path, "C:\\Users\\anna\\Documents\\taxes 2026.pdf");
    only("C:\\Users\\anna\\Documents\\taxes 2026 final.pdf done", Kind::Path, "C:\\Users\\anna\\Documents\\taxes 2026 final.pdf");
    only("opened C:\\Users\\anna\\My Notes.txt today", Kind::Path, "C:\\Users\\anna\\My Notes.txt");
    only("saved C:\\Users\\anna\\report.docx notes.txt", Kind::Path, "C:\\Users\\anna\\report.docx");
    only("in C:\\Windows\\System32 is where it lives", Kind::Path, "C:\\Windows\\System32");
    only("cd /home/anna/My Documents/old files/2026.pdf", Kind::Path, "/home/anna/My");
}

#[test]
fn a_path_with_spaces_is_covered_by_one_mask_over_every_word() {
    let page = page_of(&["file: C:\\Users\\anna\\Documents\\taxes 2026.pdf"]);

    let m = &find(&page)[0];

    let last = page.lines[0].words.last().unwrap().rect;
    assert!(m.rect.right() >= last.right(), "{:?} reaches {last:?}", m.rect);
}
