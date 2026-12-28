//! Rules about the source code. `docs/architecture.md` has their reasons.
//!
//! They look at words, not at what the compiler sees, and rather miss something than stop code that
//! is right. So they miss what a macro writes, what has a new name, some `use` lines with braces, a
//! value whose type is never named, and a feature reached through `super` outside its `mod.rs`.

mod repository;

use repository::{File, check, files};
use std::collections::BTreeSet;

/// Features that use another one: the file, the other feature, and why. Do not add to it.
const FEATURE_USES: &[(&str, &str, &str)] = &[(
    "src/features/verification/ui.rs",
    "roles",
    "its Get help button is one that the roles feature answers",
)];

/// Something that only a few files may use. In `src/`, without tests and `src/testing/`.
struct Limited {
    what: &'static str,
    /// Words of code, with spaces between them.
    found_by: &'static [&'static str],
    /// Files, or directories with a slash at the end, and why.
    allowed: &'static [(&'static str, &'static str)],
    instead: &'static str,
}

const OUTBOUND: &str = "Use `context.outbound` instead, which practice mode covers: for a new kind \
                        of change, add a method to `Outbound` in src/outbound.rs. Only a file that \
                        `Outbound` calls belongs in LIMITED in tests/architecture.rs";

const LIMITED: &[Limited] = &[
    Limited {
        what: "the Discord library's client",
        found_by: &["twilight_http", "twilight_gateway"],
        allowed: &[
            ("src/discord/", "it is the connection to Discord"),
            ("src/privacy_check.rs", "its own program, for a test server"),
        ],
        instead: OUTBOUND,
    },
    Limited {
        what: "the bot's Discord client",
        found_by: &["Rest", "rest :: client"],
        allowed: &[
            ("src/discord/", "it is defined there"),
            ("src/app.rs", "gives it to `Outbound` and `Context`"),
            ("src/settings/mod.rs", "only reads, to check new settings"),
            ("src/privacy_check.rs", "its own program, for a test server"),
        ],
        instead: OUTBOUND,
    },
    Limited {
        what: "a sender behind `Outbound`",
        found_by: &[
            "Senders",
            "DirectMessages",
            "ChannelMessages",
            "MailSender",
            "RoleChanges",
            "Nicknames",
            "OfficerNotices",
            "AccountList",
        ],
        allowed: &[
            ("src/outbound.rs", "it is defined there"),
            ("src/discord/", "sends to Discord"),
            ("src/app.rs", "gives the senders to `Outbound`"),
            ("src/settings/mod.rs", "only reads, to check new settings"),
            ("src/features/mod.rs", "`Registry` hands them to `Outbound`"),
            ("src/features/roles/alerts.rs", "notes whether they work"),
            ("src/features/verification/resend.rs", "sends emails"),
            ("src/features/verification/website.rs", "sends accounts"),
        ],
        instead: OUTBOUND,
    },
    Limited {
        what: "an HTTP client",
        found_by: &[
            "reqwest",
            "services . client (",
            "outbound :: client",
            "dashboard . post (",
            "TcpStream",
        ],
        allowed: &[
            ("src/outbound.rs", "it is made there"),
            ("src/services.rs", "it is made there"),
            ("src/dashboard.rs", "asks the officer dashboard"),
            ("src/settings/mod.rs", "reports the settings in use"),
            ("src/features/roles/mod.rs", "sets up the dashboard"),
            ("src/features/roles/status.rs", "reports the bot's state"),
            ("src/features/verification/mod.rs", "sets up its services"),
            ("src/features/verification/resend.rs", "sends emails"),
            ("src/features/verification/website.rs", "asks the website"),
        ],
        instead: OUTBOUND,
    },
    Limited {
        what: "an environment variable",
        found_by: &[
            "env :: var",
            "env :: var_os",
            "env :: vars",
            "env :: vars_os",
        ],
        allowed: &[("src/config.rs", "`Reader` gets every setting there")],
        instead: "Read a setting with `Reader` in the feature's `register`, so that a mistake in it \
                  is reported and tests/docs.rs sees it",
    },
];

/// The most lines that a Rust file may have.
const MOST_LINES: usize = 800;

/// Files that already had more, and how many lines each has now. They may only shrink: never add a
/// file or raise a number.
const LONG_FILES: &[(&str, usize)] = &[
    ("src/discord/rest.rs", 913),
    ("src/features/mentions/knowledge.rs", 1011),
    ("src/features/mentions/safety.rs", 1390),
    ("src/features/roles/state.rs", 1026),
    ("src/features/roles/tests.rs", 3783),
    ("src/features/roles/tests/left.rs", 1242),
    ("src/features/verification/tests.rs", 3686),
    ("src/settings/mod.rs", 972),
    ("src/settings/tests.rs", 1298),
    ("tests/gateway.rs", 926),
    ("tests/mentions.rs", 1067),
    ("tests/outbound.rs", 960),
];

/// A name, a number, `::` or another single character, and its line.
type Word<'a> = (usize, &'a str);

/// The code without comments and without what is in quotes.
fn words(text: &str) -> Vec<Word<'_>> {
    let mut words = Vec::new();
    let mut rest = text;
    let mut line = 1;
    while let Some(first) = rest.chars().next() {
        let name = rest
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(rest.len());
        let length = if rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with("/*") {
            rest.find("*/").map_or(rest.len(), |end| end + 2)
        } else if let Some(length) = quoted(rest) {
            length
        } else {
            let length = match name {
                0 if rest.starts_with("::") => 2,
                0 => first.len_utf8(),
                name => name,
            };
            if !first.is_whitespace() {
                words.push((line, &rest[..length]));
            }
            length
        };
        line += rest[..length].matches('\n').count();
        rest = &rest[length..];
    }
    words
}

/// The length of the string or character that `text` starts with, if it does.
fn quoted(text: &str) -> Option<usize> {
    let prefix = ["br", "cr", "b", "c", "r"]
        .into_iter()
        .find(|prefix| {
            let after = text.strip_prefix(prefix);
            after.is_some_and(|after| after.trim_start_matches('#').starts_with('"'))
        })
        .unwrap_or_default();
    let after = &text[prefix.len()..];
    if prefix.ends_with('r') {
        let marks = after.find('"')?;
        let end = format!("\"{}", &after[..marks]);
        let start = prefix.len() + marks + 1;
        return Some(start + text[start..].find(&end)? + end.len());
    }
    let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    if quote == '\'' {
        // `'a` without an end is a lifetime.
        let mut inside = after[1..].chars();
        let one = inside.next()?;
        if one != '\\' && inside.next() != Some('\'') {
            return None;
        }
    }
    let mut is_escaped = false;
    for (at, c) in after.char_indices().skip(1) {
        match c {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            c if c == quote => return Some(prefix.len() + at + 1),
            _ => {}
        }
    }
    None
}

fn starts_with(words: &[Word<'_>], pattern: &str) -> bool {
    let mut words = words.iter();
    pattern
        .split(' ')
        .all(|part| words.next().is_some_and(|(_, word)| *word == part))
}

/// Without `#[cfg(test)] mod tests { … }`.
fn without_tests(words: Vec<Word<'_>>) -> Vec<Word<'_>> {
    let mut kept = Vec::new();
    let mut at = 0;
    while at < words.len() {
        let is_module = starts_with(&words[at..], "# [ cfg ( test ) ] mod")
            && words.get(at + 9).is_some_and(|(_, word)| *word == "{");
        if !is_module {
            kept.push(words[at]);
            at += 1;
            continue;
        }
        at += 9;
        let mut depth = 0;
        while let Some((_, word)) = words.get(at) {
            at += 1;
            match *word {
                "{" => depth += 1,
                "}" => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                break;
            }
        }
    }
    kept
}

fn is_test(path: &str) -> bool {
    path.starts_with("src/testing/") || path.ends_with("/tests.rs") || path.contains("/tests/")
}

fn limited_problems(files: &[File], limits: &[Limited]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut used = BTreeSet::new();
    for file in files.iter().filter(|file| !is_test(&file.path)) {
        let path = &file.path;
        let words = without_tests(words(&file.text));
        for limit in limits {
            let allowed =
                limit.allowed.iter().map(|(place, _)| *place).find(|place| {
                    place == path || (place.ends_with('/') && path.starts_with(place))
                });
            for at in 0..words.len() {
                let Some(found) = limit
                    .found_by
                    .iter()
                    .find(|pattern| starts_with(&words[at..], pattern))
                else {
                    continue;
                };
                if let Some(place) = allowed {
                    used.insert((limit.what, place));
                    continue;
                }
                let (line, found) = (words[at].0, found.replace(' ', ""));
                problems.push(format!(
                    "{path}:{line} uses {} (`{found}`), which only a few files may. {}.",
                    limit.what, limit.instead
                ));
            }
        }
    }
    for limit in limits {
        for (place, _) in limit.allowed {
            if !used.contains(&(limit.what, *place)) {
                problems.push(format!(
                    "{place} no longer uses {}. Remove it from that list in LIMITED in \
                     tests/architecture.rs.",
                    limit.what
                ));
            }
        }
    }
    problems
}

/// What a path that starts at `features` leads to there, as in `features::one` or
/// `features::{one::A, two}`. In a feature's own `mod.rs`, `super` is the same place.
fn features_named<'a>(path: &str, words: &[Word<'a>]) -> Vec<Word<'a>> {
    let is_top = path.ends_with("/mod.rs") && path.matches('/').count() == 3;
    let mut named = Vec::new();
    for at in 0..words.len() {
        let is_start = words[at].1 == "features" || (is_top && words[at].1 == "super");
        if !is_start || !starts_with(&words[at + 1..], "::") {
            continue;
        }
        let after = &words[at + 2..];
        if !starts_with(after, "{") {
            named.extend(after.first());
            continue;
        }
        let mut depth = 0;
        for pair in after.windows(2) {
            match pair[0].1 {
                "{" => depth += 1,
                "}" => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                break;
            }
            if depth == 1 && matches!(pair[0].1, "{" | ",") {
                named.push(pair[1]);
            }
        }
    }
    named
}

fn feature_problems(files: &[File], exceptions: &[(&str, &str, &str)]) -> Vec<String> {
    let place = |path: &str| {
        let (feature, _) = path.strip_prefix("src/features/")?.split_once('/')?;
        Some(feature.to_owned())
    };
    let features: BTreeSet<_> = files.iter().filter_map(|file| place(&file.path)).collect();
    let mut problems = Vec::new();
    let mut used = BTreeSet::new();
    for file in files {
        let path = file.path.as_str();
        let Some(own) = place(path) else { continue };
        for (line, word) in features_named(path, &without_tests(words(&file.text))) {
            if word == own || !features.contains(word) {
                continue;
            }
            let exception = exceptions
                .iter()
                .find(|(file, other, _)| (*file, *other) == (path, word));
            if exception.is_some() {
                used.insert((path, word));
            } else {
                problems.push(format!(
                    "{path}:{line} uses the feature `{word}`, but a feature may not use another \
                     one. Move what both need to a shared file such as src/features/mod.rs, or \
                     pass it through `Registry` or `Context` there."
                ));
            }
        }
    }
    for (path, other, _) in exceptions {
        if !used.contains(&(*path, *other)) {
            problems.push(format!(
                "{path} no longer uses the feature `{other}`. Remove its line from FEATURE_USES \
                 in tests/architecture.rs."
            ));
        }
    }
    problems
}

fn size_problems(files: &[File], long: &[(&str, usize)]) -> Vec<String> {
    let mut problems = Vec::new();
    for File { path, text } in files {
        let lines = text.lines().count();
        let listed = long.iter().find(|(file, _)| file == path);
        match listed.map(|(_, most)| *most) {
            None if lines > MOST_LINES => problems.push(format!(
                "{path} has {lines} lines, and the limit is {MOST_LINES}. Move a part of it to a \
                 file of its own, and do not add it to LONG_FILES in tests/architecture.rs."
            )),
            Some(most) if lines > most => problems.push(format!(
                "{path} has {lines} lines, and may only shrink from {most}. Put what is new in \
                 another file, or move as much out of this one, and do not raise its number in \
                 LONG_FILES in tests/architecture.rs."
            )),
            Some(_) if lines <= MOST_LINES => problems.push(format!(
                "{path} is down to {lines} lines, so the usual limit of {MOST_LINES} is enough. \
                 Remove its line from LONG_FILES in tests/architecture.rs."
            )),
            Some(most) if lines < most => problems.push(format!(
                "{path} shrank from {most} lines to {lines}. So that it cannot grow back, change \
                 its line in LONG_FILES in tests/architecture.rs to `(\"{path}\", {lines}),`."
            )),
            _ => {}
        }
    }
    for (path, _) in long {
        if !files.iter().any(|file| file.path == *path) {
            problems.push(format!(
                "{path} is gone. Remove its line from LONG_FILES in tests/architecture.rs."
            ));
        }
    }
    problems
}

#[test]
fn features_do_not_use_each_other() {
    check(&feature_problems(&files(&["src"], ".rs"), FEATURE_USES));
}

#[test]
fn changes_outside_the_bot_go_through_outbound() {
    check(&limited_problems(&files(&["src"], ".rs"), LIMITED));
}

#[test]
fn files_stay_short() {
    check(&size_problems(&files(&["src", "tests"], ".rs"), LONG_FILES));
}

#[test]
fn comments_strings_and_tests_do_not_count() {
    let text = r##"
        // Rest
        /* Rest */
        fn a<'a>(b: &'a str) { let c = ('"', '\'', "Rest \" Rest", r#"Rest " Rest"#, b"Rest"); }
        #[cfg(test)]
        mod tests { fn b() { Rest } }
        fn last() {}
    "##;
    let left = without_tests(words(text));
    assert!(left.iter().all(|(_, word)| *word != "Rest"), "{left:?}");
    assert!(left.contains(&(7, "last")), "{left:?}");
}

#[test]
fn ways_around_the_rules_are_noticed() {
    let file = |path: &str, text: &str| File {
        path: path.into(),
        text: text.into(),
    };
    let limits = LIMITED.iter().map(|limit| Limited {
        allowed: &[],
        ..*limit
    });
    let limits: Vec<_> = limits.collect();
    for (text, problems) in [
        ("use crate::discord::{rest::Rest};", 1),
        ("self\n.dashboard\n.post(PATH, &body)", 1),
        ("let c = registry.services.client()?;", 1),
        ("struct A(Arc<dyn MailSender>);", 1),
        ("let a = std::env::var(name);", 1),
        ("let sender = &context.outbound; sender.post(channel)", 0),
    ] {
        let found = limited_problems(&[file("src/features/one/mod.rs", text)], &limits);
        assert_eq!(found.len(), problems, "{text}: {found:?}");
    }
    for (text, problems) in [
        ("use crate::{features::{custom_id, two}, store::Store};", 1),
        ("use super::{Context, two::NAME};", 1),
        ("let name = super::two::NAME;", 1),
        ("mod two; use self::two::a; let two = one::two();", 0),
        ("use super::{Context, one::{two, b}};", 0),
    ] {
        let files = [
            file("src/features/one/mod.rs", text),
            file("src/features/two/mod.rs", ""),
        ];
        let found = feature_problems(&files, &[]);
        assert_eq!(found.len(), problems, "{text}: {found:?}");
    }
}
