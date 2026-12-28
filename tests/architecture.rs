//! Rules about the source code. `docs/architecture.md` has their reasons.
//!
//! They look at words, not at what the compiler sees. So they miss what a macro writes, a thing
//! that another file passes on under a new name, and a value whose type is never named.

use std::{collections::BTreeSet, fs, path::Path};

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
            ". client (",
            "outbound :: client",
            "outbound :: client_builder",
            "TcpStream",
        ],
        allowed: &[
            ("src/outbound.rs", "it is made there"),
            ("src/services.rs", "it is made there"),
            ("src/dashboard.rs", "asks the officer dashboard"),
            ("src/features/roles/mod.rs", "sets up the dashboard"),
            ("src/features/verification/mod.rs", "sets up its services"),
            ("src/features/verification/resend.rs", "sends emails"),
            ("src/features/verification/website.rs", "asks the website"),
        ],
        instead: OUTBOUND,
    },
    Limited {
        what: "a request that can change something",
        found_by: &[
            ". post (",
            ". put (",
            ". patch (",
            ". delete (",
            ". request (",
        ],
        allowed: &[
            ("src/outbound.rs", "practice mode is checked there"),
            ("src/dashboard.rs", "for the two reports below"),
            ("src/settings/mod.rs", "reports the settings in use"),
            ("src/features/roles/status.rs", "reports the bot's state"),
            ("src/features/verification/resend.rs", "`Outbound` calls it"),
            (
                "src/features/verification/website.rs",
                "`Outbound` calls it",
            ),
        ],
        instead: OUTBOUND,
    },
    Limited {
        what: "an environment variable",
        found_by: &["env :: var", "env :: var_os", "env :: vars"],
        allowed: &[("src/config.rs", "`Reader` gets every setting there")],
        instead: "Read a setting with `Reader` in the feature's `register`, so that a mistake in it \
                  is reported and tests/docs.rs sees it",
    },
];

struct File {
    /// From the root of the repository, with slashes.
    path: String,
    text: String,
}

/// Every Rust file in these directories.
fn files(directories: &[&str]) -> Vec<File> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = Vec::new();
    let mut waiting: Vec<_> = directories.iter().map(|name| root.join(name)).collect();
    while let Some(path) = waiting.pop() {
        if path.is_dir() {
            waiting.extend(fs::read_dir(path).unwrap().map(|one| one.unwrap().path()));
        } else if path.extension().is_some_and(|end| end == "rs") {
            let name = path.strip_prefix(root).unwrap().to_str().unwrap();
            found.push(File {
                path: name.replace('\\', "/"),
                text: fs::read_to_string(&path).unwrap(),
            });
        }
    }
    found.sort_by(|one, other| one.path.cmp(&other.path));
    found
}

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
            comment(rest)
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

/// The length of the comment that `text` starts with. One can be inside another.
fn comment(text: &str) -> usize {
    let mut depth = 0;
    let mut at = 0;
    while at < text.len() {
        let step = match &text.as_bytes()[at..] {
            [b'/', b'*', ..] => {
                depth += 1;
                2
            }
            [b'*', b'/', ..] => {
                depth -= 1;
                2
            }
            _ => 1,
        };
        at += step;
        if depth == 0 {
            break;
        }
    }
    at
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
                // `context.outbound.post(…)` is the right way.
                if found.starts_with('.') && at > 0 && words[at - 1].1 == "outbound" {
                    continue;
                }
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
        let words = words(&file.text);
        let mut in_use = false;
        for (at, (line, word)) in words.iter().enumerate() {
            match *word {
                "use" => in_use = true,
                ";" => in_use = false,
                _ => {}
            }
            // Otherwise it is only a variable or a field.
            let is_path = in_use
                || words.get(at + 1).is_some_and(|(_, next)| *next == "::")
                || (at > 0 && words[at - 1].1 == "::");
            if !is_path || *word == own || !features.contains(*word) {
                continue;
            }
            let exception = exceptions
                .iter()
                .find(|(file, other, _)| (*file, *other) == (path, *word));
            if exception.is_some() {
                used.insert((path, *word));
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

#[track_caller]
fn check(problems: &[String]) {
    assert!(problems.is_empty(), "\n\n{}\n", problems.join("\n\n"));
}

#[test]
fn features_do_not_use_each_other() {
    check(&feature_problems(&files(&["src"]), FEATURE_USES));
}

#[test]
fn changes_outside_the_bot_go_through_outbound() {
    check(&limited_problems(&files(&["src"]), LIMITED));
}

#[test]
fn comments_strings_and_tests_do_not_count() {
    let text = r##"
        // Rest
        /* Rest /* Rest */ Rest */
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
        ("fn a(c: C) { c\n.post(url)\n.send(); }", 1),
        ("let c = registry.services.client()?;", 1),
        ("struct A(Arc<dyn MailSender>);", 1),
        ("let a = std::env::var(name);", 1),
        ("context\n.outbound\n.post(channel, None, &message)", 0),
    ] {
        let found = limited_problems(&[file("src/features/one/mod.rs", text)], &limits);
        assert_eq!(found.len(), problems, "{text}: {found:?}");
    }
    for (text, problems) in [
        ("use crate::features::{custom_id, two};", 1),
        ("use super::super::two::state;", 1),
        ("let name = super::two::NAME;", 1),
        ("let two = member.two; one::two();", 1),
        ("let two = member.two.len();", 0),
    ] {
        let files = [
            file("src/features/one/mod.rs", text),
            file("src/features/two/mod.rs", ""),
        ];
        let found = feature_problems(&files, &[]);
        assert_eq!(found.len(), problems, "{text}: {found:?}");
    }
}
