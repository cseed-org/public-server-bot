//! The import from the old bot, with the real program. All data is synthetic.

use public_server_bot::store::Store;
use rusqlite::Connection;
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    process::{Command, Output},
};
use tempfile::TempDir;

/// Two people who want no messages, two others, and three rows that name nobody.
const PEOPLE: &str = "INSERT INTO users (user_id, opted_out, next_reminder) VALUES
    ('401', 1, 0), ('402', 0, 1800000000.5), ('403', 0, 0), ('404', 'yes', 0),
    ('synthetic', 1, 0), ('0', 0, 0), ('', 0, 0)";

/// As the old bot makes it.
fn old_database(path: &Path) -> Connection {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode = WAL;
         CREATE TABLE users (
             user_id TEXT PRIMARY KEY, opted_out INTEGER NOT NULL DEFAULT 0,
             next_reminder REAL NOT NULL DEFAULT 0, next_reply REAL NOT NULL DEFAULT 0
         );
         ALTER TABLE users ADD COLUMN next_check REAL NOT NULL DEFAULT 0;
         ALTER TABLE users ADD COLUMN next_command REAL NOT NULL DEFAULT 0;",
    )
    .unwrap();
    db
}

/// A folder `old` with the old bot's file, and room for the new one's.
fn both() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("old")).unwrap();
    let old = old_database(&dir.path().join("old/state.sqlite3"));
    old.execute_batch(PEOPLE).unwrap();
    dir
}

fn import(dir: &TempDir, more: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bot"))
        .args(["import-old-bot", "old/state.sqlite3"])
        .args(more)
        .current_dir(dir.path())
        .env("DATABASE_FILE", "bot.sqlite3")
        .output()
        .unwrap()
}

fn printed(output: &Output) -> String {
    let text = [output.stdout.clone(), output.stderr.clone()].concat();
    String::from_utf8(text).unwrap()
}

fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let files = fs::read_dir(dir).unwrap().map(Result::unwrap);
    let files = files.filter(|file| file.file_type().unwrap().is_file());
    let read = files.map(|file| {
        let name = file.file_name().into_string().unwrap();
        (name, fs::read(file.path()).unwrap())
    });
    read.collect()
}

/// Everyone the new bot has met, and the stage of those it stores one for.
fn saved(dir: &TempDir) -> Vec<(i64, Option<String>)> {
    let db = Connection::open(dir.path().join("bot.sqlite3")).unwrap();
    let people = "SELECT discord_id, stage FROM verification_met
                  LEFT JOIN verification_people USING (discord_id) ORDER BY discord_id";
    let mut statement = db.prepare(people).unwrap();
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
    rows.unwrap().map(Result::unwrap).collect()
}

fn expected() -> Vec<(i64, Option<String>)> {
    let declined = Some("declined".to_owned());
    vec![
        (401, declined.clone()),
        (402, None),
        (403, None),
        (404, declined),
    ]
}

#[test]
fn it_counts_first_and_saves_only_when_told() {
    let dir = both();
    let before = files(&dir.path().join("old"));
    let output = import(&dir, &[]);
    let text = printed(&output);
    assert!(output.status.success(), "{text}");
    for line in [
        "want no messages: 2",
        "Others it had met: 2",
        "left out: 3",
        "New to this bot: 4",
        "Nothing was saved",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    assert!(!dir.path().join("bot.sqlite3").exists());

    for new in [4, 0] {
        let output = import(&dir, &["--save"]);
        let text = printed(&output);
        assert!(output.status.success(), "{text}");
        assert!(text.contains(&format!("New to this bot: {new}")), "{text}");
        assert!(text.ends_with("Saved.\n"), "{text}");
        assert!(!text.contains("40"), "it names nobody: {text}");
        assert_eq!(saved(&dir), expected());
    }
    assert_eq!(files(&dir.path().join("old")), before);
}

#[test]
fn trying_it_out_leaves_the_database_as_it_is() {
    // From an older version of the bot, so that a start would update it.
    let older = both();
    let db = Connection::open(older.path().join("bot.sqlite3")).unwrap();
    db.execute_batch("PRAGMA journal_mode = WAL; PRAGMA application_id = 0x63626f74;")
        .unwrap();
    drop(db);
    // From a bot that did not stop cleanly: the last changes are only in the log.
    let crashed = both();
    let elsewhere = tempfile::tempdir().unwrap();
    let running = Store::open(&elsewhere.path().join("bot.sqlite3")).unwrap();
    for name in ["bot.sqlite3", "bot.sqlite3-wal"] {
        fs::copy(elsewhere.path().join(name), crashed.path().join(name)).unwrap();
    }
    drop(running);
    for (dir, count) in [(older, 1), (crashed, 2)] {
        let before = files(dir.path());
        assert_eq!(before.len(), count);
        let output = import(&dir, &[]);
        let text = printed(&output);
        assert!(output.status.success(), "{text}");
        assert!(text.contains("New to this bot: 4"), "{text}");
        assert!(files(dir.path()) == before, "a file changed");
    }
}

#[test]
fn an_unfinished_change_or_a_huge_file_is_refused() {
    let dir = both();
    let journal = dir.path().join("old/state.sqlite3-journal");
    fs::write(&journal, "synthetic").unwrap();
    let text = printed(&import(&dir, &["--save"]));
    assert!(text.contains("an unfinished change"), "{text}");
    assert!(!dir.path().join("bot.sqlite3").exists());
    // An empty one means nothing.
    fs::write(&journal, "").unwrap();
    assert!(import(&dir, &[]).status.success());

    let old = fs::File::options()
        .write(true)
        .open(dir.path().join("old/state.sqlite3"))
        .unwrap();
    old.set_len(100_000_001).unwrap();
    let text = printed(&import(&dir, &["--save"]));
    assert!(text.contains("over 100 MB"), "{text}");
    assert!(!dir.path().join("bot.sqlite3").exists());
}

/// Then the last changes are only in the file next to the database.
#[test]
fn it_reads_what_the_old_bot_left_when_it_did_not_stop_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let running = dir.path().join("running.sqlite3");
    let old = old_database(&running);
    old.execute_batch(PEOPLE).unwrap();
    fs::create_dir(dir.path().join("old")).unwrap();
    for end in ["", "-wal"] {
        let from = dir.path().join(format!("running.sqlite3{end}"));
        let to = dir.path().join(format!("old/state.sqlite3{end}"));
        fs::copy(from, to).unwrap();
    }
    let output = import(&dir, &["--save"]);
    assert!(output.status.success(), "{}", printed(&output));
    assert_eq!(saved(&dir), expected());
}

#[tokio::test]
async fn it_refuses_while_the_new_bot_runs() {
    let dir = both();
    let running = Store::open(&dir.path().join("bot.sqlite3")).unwrap();
    let save: &[&str] = &["--save"];
    for more in [save, &[]] {
        let output = import(&dir, more);
        let text = printed(&output);
        assert_eq!(output.status.code(), Some(1), "{text}");
        assert!(text.contains("still running"), "{text}");
    }
    let met = "SELECT count(*) FROM verification_met";
    let met = running.call(move |db| db.query_row(met, [], |row| row.get::<_, i64>(0)));
    assert_eq!(met.await.unwrap(), 0);
}

#[test]
fn a_file_that_is_not_the_old_bots_changes_nothing() {
    let dir = both();
    let old = dir.path().join("old/state.sqlite3");
    let damaged = {
        let mut content = fs::read(&old).unwrap();
        let end = content.len();
        content[end / 2..].fill(7);
        content
    };
    let other = dir.path().join("other.sqlite3");
    let made = Connection::open(&other).unwrap();
    made.execute_batch("CREATE TABLE things (x)").unwrap();
    drop(made);
    let other = fs::read(other).unwrap();
    for (content, reason) in [
        (Some(b"synthetic text, not a database".repeat(50)), "is not"),
        (Some(vec![]), "is not"),
        (Some(other), "is not"),
        (Some(damaged), "is damaged"),
        (None, "cannot be read"),
    ] {
        match content {
            Some(content) => fs::write(&old, content).unwrap(),
            None => fs::remove_file(&old).unwrap(),
        }
        let output = import(&dir, &["--save"]);
        let text = printed(&output);
        assert_eq!(output.status.code(), Some(1), "{text}");
        assert!(text.starts_with("Nothing was imported: "), "{text}");
        assert!(text.contains(reason), "{reason}: {text}");
        assert!(!dir.path().join("bot.sqlite3").exists());
    }
}
