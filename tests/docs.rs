//! The guides must fit each other and the bot, and what the bot has must be named by the rules.

mod repository;

use public_server_bot::{
    config::Config,
    discord::FORBIDDEN_INTENTS,
    features::{MIGRATIONS, Registry},
};
use repository::{check, files, root};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

/// How a guide can also link to a file of this repository.
const HERE: &str = "https://github.com/cseed-org/public-server-bot/blob/main/";

/// Settings that `bot.env.example` leaves out, and why.
const NOT_IN_EXAMPLE: &[(&str, &str)] = &[
    ("DISCORD_TOKEN_FILE", "compose.yaml sets it"),
    ("DATABASE_FILE", "the image sets it"),
    ("HEALTH_FILE", "the default is right in the image"),
];

/// Settings that belong to no feature.
const SHARED: &[&str] = &[
    "DATABASE_FILE",
    "DISCORD_GUILD_ID",
    "DISCORD_TOKEN_FILE",
    "HEALTH_FILE",
    "LOG_LEVEL",
    "PRACTICE_MODE",
];

/// Parts of a setting's name that hint at a secret.
const SECRETS: &[&str] = &["KEY", "PASSWORD", "SECRET", "TOKEN"];

/// Agents read all of it each time.
const AGENTS_LINES: usize = 90;

fn read(path: &str) -> String {
    fs::read_to_string(root().join(path)).unwrap()
}

/// Every guide by its path from the root.
fn guides() -> BTreeMap<String, String> {
    let guides = files(&[""], ".md").into_iter();
    guides.map(|file| (file.path, file.text)).collect()
}

/// The numbered lines that are not in a block of code.
fn prose(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut in_code = false;
    (1..).zip(text.lines()).filter(move |(_, line)| {
        let is_fence = line.trim_start().starts_with("```");
        in_code ^= is_fence;
        !in_code && !is_fence
    })
}

/// What stands in backticks in this line.
fn code(line: &str) -> impl Iterator<Item = &str> {
    line.split('`').skip(1).step_by(2)
}

/// Where the links in this line lead: `[text](target)`. Other kinds of links are not used here.
fn links(line: &str) -> Vec<&str> {
    let ends = line.match_indices("](");
    let targets = ends.filter_map(|(at, mark)| line[at + mark.len()..].split([')', ' ']).next());
    targets.collect()
}

/// What GitHub calls each heading in a link.
fn anchors(text: &str) -> Vec<String> {
    let mut anchors: Vec<String> = Vec::new();
    for (_, line) in prose(text) {
        let heading = line.trim_start_matches('#');
        if heading.len() == line.len() || !heading.starts_with(' ') {
            continue;
        }
        let mut shown = heading.trim().to_owned();
        for target in links(heading) {
            shown = shown.replace(&format!("]({target})"), "");
        }
        let kept = shown.chars().filter_map(|c| match c {
            ' ' => Some('-'),
            '-' | '_' => Some(c),
            c => c.is_alphanumeric().then_some(c),
        });
        let name = kept.collect::<String>().to_lowercase();
        let mut anchor = name.clone();
        let mut count = 0;
        while anchors.contains(&anchor) {
            count += 1;
            anchor = format!("{name}-{count}");
        }
        anchors.push(anchor);
    }
    anchors
}

/// `target`, as a link in the file `from` means it, from the root.
fn resolve(from: &str, target: &str) -> String {
    let mut parts: Vec<_> = from.split('/').collect();
    parts.pop();
    if target.starts_with('/') {
        parts.clear();
    }
    for part in target.split('/') {
        match part {
            "" | "." => {}
            // Above the root, it stays in the path, so nothing is found there.
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

fn link_problems(guides: &BTreeMap<String, String>, exists: &dyn Fn(&str) -> bool) -> Vec<String> {
    let mut problems = Vec::new();
    for (from, text) in guides {
        for (number, line) in prose(text) {
            for link in links(line) {
                let here = link.strip_prefix(HERE).map(|path| format!("/{path}"));
                if here.is_none() && (link.contains("://") || link.starts_with("mailto:")) {
                    continue;
                }
                let target = here.as_deref().unwrap_or(link);
                let (path, anchor) = target.split_once('#').unwrap_or((target, ""));
                let path = if path.is_empty() {
                    from.clone()
                } else {
                    resolve(from, path)
                };
                if !exists(&path) {
                    problems.push(format!(
                        "{from}:{number} links to `{link}`, but there is no {path}. Correct the \
                         link, or remove it if what it led to is gone."
                    ));
                } else if let Some(text) = guides.get(&path).filter(|_| !anchor.is_empty()) {
                    let anchors = anchors(text);
                    if !anchors.iter().any(|one| one == anchor) {
                        problems.push(format!(
                            "{from}:{number} links to `{link}`, but {path} has no heading for \
                             #{anchor}. Use one that it has: {}.",
                            anchors.join(", ")
                        ));
                    }
                }
            }
        }
    }
    problems
}

/// A valid value for each setting that turns a feature on, and none for the others.
fn synthetic(name: &str) -> Option<String> {
    let id = |name: &str| {
        let sum = |sum: u64, byte: u8| sum * 31 % 1_000_003 + u64::from(byte);
        Some(name.bytes().fold(1, sum).to_string())
    };
    match name {
        "DATABASE_FILE" | "HEALTH_FILE" | "VERIFICATION_MESSAGES_FILE" => None,
        "VERIFICATION_MEMBER_ROLE_ID" => id("ROLES_MEMBER_ID"),
        "VERIFICATION_OFFICER_ROLE_ID" => id("ROLES_OFFICER_ID"),
        "VERIFICATION_EMAIL_FROM" => Some("bot@example.com".into()),
        _ if name.ends_with("_ID") || name.ends_with("_IDS") => id(name),
        _ if name.ends_with("_URL") => Some("https://service.example.com".into()),
        _ if name.ends_with("_FILE") => {
            let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
            // Each test runs this, and none may see a file that another has only begun.
            let new = path.with_extension(format!("{:?}", std::thread::current().id()));
            fs::write(&new, format!("synthetic-{name}-0123456789abcdef")).unwrap();
            fs::rename(new, &path).unwrap();
            Some(path.to_str().unwrap().into())
        }
        _ => None,
    }
}

/// The name of each setting that the bot reads, and those it reads as a secret in a file.
fn settings() -> (BTreeSet<String>, BTreeSet<String>) {
    let read = RefCell::new(BTreeSet::new());
    let load = |value: &dyn Fn(&str) -> Option<String>| {
        let loaded = Config::load(&|name| {
            read.borrow_mut().insert(name.to_owned());
            value(name)
        });
        loaded.err().map(|error| error.to_string())
    };
    // Some settings may be read only while others are empty, wrong or right.
    let missing = root().join("none/missing").display().to_string();
    let problems = load(&|_| Some(missing.clone())).unwrap_or_default();
    load(&|_| None);
    load(&synthetic);
    let secrets = problems
        .lines()
        .filter(|line| line.contains("names a file"));
    let secrets = secrets.filter_map(|line| line.split_whitespace().next());
    let secrets: BTreeSet<_> = secrets.map(str::to_owned).collect();
    assert!(!secrets.is_empty(), "no secret was read: {problems}");
    (read.into_inner(), secrets)
}

/// The bot with every feature on.
fn bot() -> Registry {
    let advice = "Give each new setting that turns a feature on a valid value in `synthetic` in \
                  tests/docs.rs";
    let registry = match Config::load(&synthetic) {
        Ok((_, registry)) => registry,
        Err(error) => panic!("\n\n{advice}: {error}\n"),
    };
    let on: BTreeSet<_> = registry.features.iter().map(|one| one.name()).collect();
    for entry in fs::read_dir(root().join("src/features")).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(
            !path.is_dir() || on.contains(name),
            "\n\nThe feature `{name}` is off in this test. {advice}, and check that \
             src/features/mod.rs registers it.\n"
        );
    }
    registry
}

#[test]
fn links_lead_somewhere() {
    let exists = |path: &str| root().join(path).exists();
    check(&link_problems(&guides(), &exists));
}

#[test]
fn settings_are_documented() {
    let (read_by_bot, _) = settings();
    let mut problems = Vec::new();

    let example = read("bot.env.example");
    let example = example.lines().filter(|line| !line.starts_with('#'));
    let example: BTreeSet<_> = example.filter_map(|line| line.split_once('=')).collect();
    let example: BTreeSet<_> = example.into_iter().map(|(name, _)| name).collect();
    let left_out: BTreeSet<_> = NOT_IN_EXAMPLE.iter().map(|(name, _)| *name).collect();

    let guide = read("docs/configuration.md");
    let rows = prose(&guide).filter_map(|(_, line)| line.strip_prefix('|')?.split('|').next());
    let guide: BTreeSet<_> = rows.flat_map(code).collect();

    for name in &read_by_bot {
        let name = name.as_str();
        if !example.contains(name) && !left_out.contains(name) {
            problems.push(format!(
                "The bot reads the setting {name}, but bot.env.example does not have it. Add a \
                 line `{name}=` there, with a comment that says what it is."
            ));
        }
        if !guide.contains(name) {
            problems.push(format!(
                "The bot reads the setting {name}, but docs/configuration.md does not explain it. \
                 Add a row for it to the right table there."
            ));
        }
    }
    for (file, names) in [
        ("bot.env.example", &example),
        ("docs/configuration.md", &guide),
        ("NOT_IN_EXAMPLE in tests/docs.rs", &left_out),
    ] {
        for name in names.iter().filter(|name| !read_by_bot.contains(**name)) {
            problems.push(format!(
                "{file} has the setting {name}, but the bot does not read it. Correct the name, or \
                 remove it there."
            ));
        }
    }
    check(&problems);
}

#[test]
fn slash_commands_are_documented() {
    let registry = bot();
    let features = &registry.features;
    let commands = features.iter().flat_map(|feature| feature.commands());
    let commands: BTreeSet<_> = commands.map(|command| command.name).collect();
    let mut problems = Vec::new();
    let mut in_readme = BTreeSet::new();
    for (path, text) in guides() {
        for (number, line) in prose(&text) {
            for name in code(line).filter_map(|code| code.strip_prefix('/')) {
                let name = name.split(' ').next().unwrap_or_default();
                let is_command = path == "README.md"
                    || features.iter().any(|feature| {
                        let action = name.strip_prefix(feature.name());
                        action.is_some_and(|action| action.starts_with('-'))
                    });
                if is_command && !commands.contains(name) {
                    problems.push(format!(
                        "{path}:{number} names the slash command /{name}, which the bot does not \
                         have. Correct the name, or remove it there."
                    ));
                }
                if path == "README.md" {
                    in_readme.insert(name.to_owned());
                }
            }
        }
    }
    for name in commands.difference(&in_readme) {
        problems.push(format!(
            "The bot has the slash command /{name}, but README.md does not name it. Add a line for \
             `/{name}` under \"What it can do\" there."
        ));
    }
    check(&problems);
}

#[test]
fn commands_are_named_after_their_feature() {
    let registry = bot();
    let mut problems = Vec::new();
    for feature in &registry.features {
        let name = feature.name();
        for command in feature.commands() {
            if !command.name.starts_with(&format!("{name}-")) {
                problems.push(format!(
                    "The slash command /{} never reaches its feature, {name}. Start its name with \
                     `{name}-`.",
                    command.name
                ));
            }
        }
    }
    check(&problems);
}

#[test]
fn settings_are_named_by_the_rules() {
    let (settings, secrets) = settings();
    let starts = MIGRATIONS.iter().map(|(owner, _)| *owner);
    let starts = starts.filter(|owner| root().join("src/features").join(owner).is_dir());
    let starts: Vec<_> = starts
        .map(|name| format!("{}_", name.to_uppercase()))
        .collect();
    let mut problems = Vec::new();
    for name in &settings {
        if !SHARED.contains(&name.as_str()) && !starts.iter().any(|start| name.starts_with(start)) {
            problems.push(format!(
                "The setting {name} does not say which feature it belongs to. Start its name with \
                 one of {}, or add it to SHARED in tests/docs.rs if it is for the whole bot.",
                starts.join(", ")
            ));
        }
        let is_secret = secrets.contains(name) || SECRETS.iter().any(|hint| name.contains(hint));
        if is_secret && !name.ends_with("_FILE") {
            problems.push(format!(
                "The setting {name} is for a secret. End its name with _FILE, and read it with \
                 `Reader::secret` from the file that it names, so that the secret itself is never \
                 in bot.env."
            ));
        }
    }
    check(&problems);
}

#[test]
fn settings_for_owners_are_marked() {
    // The list is private, so this reads its text.
    let source = read("src/settings/mod.rs");
    let lists = source.split("replaces: &[").skip(1);
    let lists = lists.filter_map(|rest| rest.split(']').next());
    let fields: BTreeSet<_> = lists
        .flat_map(|list| list.split('"').skip(1).step_by(2))
        .collect();
    assert!(
        !fields.is_empty(),
        "FIELDS in src/settings/mod.rs looks different now"
    );
    let guide = read("docs/configuration.md");
    let rows = prose(&guide).filter_map(|(_, line)| line.strip_prefix('|')?.split('|').next());
    let marked = rows.filter(|cell| cell.contains("**D**"));
    let marked: BTreeSet<_> = marked.flat_map(code).collect();
    let mut problems = Vec::new();
    for name in fields.difference(&marked) {
        problems.push(format!(
            "Owners can change {name} in the dashboard, but docs/configuration.md does not say so. \
             Put **D** after its name in the table there."
        ));
    }
    for name in marked.difference(&fields) {
        problems.push(format!(
            "docs/configuration.md marks {name} with **D**, but FIELDS in src/settings/mod.rs does \
             not have it, so owners cannot change it in the dashboard. Remove the mark, or add it \
             to FIELDS as AGENTS.md says."
        ));
    }
    check(&problems);
}

#[test]
fn no_feature_asks_for_forbidden_events() {
    let mut problems = Vec::new();
    for feature in &bot().features {
        let forbidden = feature.intents() & FORBIDDEN_INTENTS;
        if !forbidden.is_empty() {
            problems.push(format!(
                "The feature `{}` asks for {forbidden:?}, which the bot never gets: it \
                 must not see direct messages, or the text of messages that do not mention it. \
                 Take it out of the feature's `intents`, and work without it.",
                feature.name()
            ));
        }
    }
    check(&problems);
}

#[test]
fn agents_md_stays_short() {
    let lines = read("AGENTS.md").lines().count();
    assert!(
        lines <= AGENTS_LINES,
        "\n\nAGENTS.md has {lines} lines, and the limit is {AGENTS_LINES}, because agents read all \
         of it each time. Shorten it, or move details to a guide in docs/ and link to that.\n"
    );
}

#[test]
fn broken_links_are_noticed() {
    let guide = |path: &str, text: &str| (path.to_owned(), text.to_owned());
    let other = "# A `b` & c_d\n## Same\n## Same\n```sh\n# Not one\n```\n## [Linked](x.md) one\n";
    let anchors = anchors(other);
    assert_eq!(anchors, ["a-b--c_d", "same", "same-1", "linked-one"]);
    for (link, problems) in [
        ("other.md#same-1", 0),
        ("../docs/other.md#a-b--c_d", 0),
        ("/docs/other.md", 0),
        ("#here", 0),
        ("https://example.com/none.md#none", 0),
        ("other.md#not-one", 1),
        ("#there", 1),
        ("none.md", 1),
        ("../../docs/other.md", 1),
        (&format!("{HERE}docs/none.md"), 1),
        (&format!("{HERE}docs/other.md#none"), 1),
    ] {
        let from = format!("# Here\nSee [this]({link}).\n");
        let mut guides = BTreeMap::from([guide("docs/from.md", &from)]);
        let exists = |path: &str| ["docs/from.md", "docs/other.md"].contains(&path);
        // The heading with a broken link of its own must not count.
        guides.insert("docs/other.md".into(), other.replace("(x.md)", "(from.md)"));
        let found = link_problems(&guides, &exists);
        assert_eq!(found.len(), problems, "{link}: {found:?}");
    }
}
