//! Rules about the tables, checked on a real database with every migration.
//!
//! They miss a table whose name the code puts together while it runs, and a person's ID in a column
//! whose name does not hint at it.

mod repository;

use public_server_bot::features;
use repository::{File, check, files, root};
use rusqlite::Connection;
use std::{collections::BTreeMap, fs};

/// Deletion finds a person's rows by this column.
const PERSON: &str = "discord_id";

/// Columns with a person's Discord ID that deletion does not find by itself, and what deletes it.
const DELETED_APART: &[(&str, &str)] = &[
    ("roles_requests.officer_id", "`forget` in the roles feature"),
    ("verification_notices.linked_id", "a trigger on `members`"),
];

/// Columns that sound like a person's Discord ID and are not.
const NOT_PEOPLE: &[&str] = &[
    "channel_id",
    "guild_id",
    "membership_id",
    "message_id",
    "press_id",
    "request_id",
    "role_id",
];

/// Parts of a column's name that hint at a person.
const HINTS: &[&str] = &[
    "account", "author", "discord", "member", "officer", "person", "user",
];

/// Where the owner of these migrations keeps them.
fn home(owner: &str) -> String {
    let feature = format!("src/features/{owner}/");
    if root().join(&feature).is_dir() {
        feature
    } else {
        format!("src/{owner}/")
    }
}

fn base() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    for file in files(&["migrations"], ".sql") {
        db.execute_batch(&file.text).unwrap();
    }
    db
}

/// Tables, indexes and triggers. SQLite makes some indexes itself.
fn names(db: &Connection, kinds: &str) -> Vec<String> {
    let sql = format!(
        "SELECT name FROM sqlite_schema WHERE type IN ({kinds}) AND name NOT LIKE 'sqlite_%'
         ORDER BY name"
    );
    let mut query = db.prepare(&sql).unwrap();
    let names = query.query_map([], |row| row.get(0)).unwrap();
    names.collect::<Result<_, _>>().unwrap()
}

/// A database with the base tables and those of one owner. An error if its migrations need more.
fn alone(migrations: &[&str]) -> Result<Connection, String> {
    let db = base();
    for (number, migration) in (1..).zip(migrations) {
        db.execute_batch(migration)
            .map_err(|error| format!("number {number}: {error}"))?;
    }
    Ok(db)
}

/// `sets` are the migrations of each owner that the bot knows, in order.
fn list_problems(files: &[File], sets: &[(&str, &[&str])]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut in_directory = BTreeMap::<&str, usize>::new();
    for File { path, text } in files {
        let (directory, name) = path.rsplit_once('/').unwrap();
        let position = in_directory.entry(directory).or_default();
        *position += 1;
        if !name.starts_with(&format!("{position:04}_")) {
            problems.push(format!(
                "{path} is file number {position} in its directory. Start its name with \
                 {position:04}_, because the bot numbers migrations by position."
            ));
        }
        let owner = sets
            .iter()
            .find(|(owner, _)| home(owner) == format!("{directory}/"));
        let Some((_, migrations)) = owner else {
            problems.push(format!(
                "{path} never runs, because MIGRATIONS in src/features/mod.rs has no line for its \
                 directory. Add one."
            ));
            continue;
        };
        if migrations.get(*position - 1) != Some(&text.as_str()) {
            problems.push(format!(
                "{path} does not run as number {position}. Add `include_str!(\"{name}\")` at that \
                 place in MIGRATIONS in {directory}/mod.rs."
            ));
        }
    }
    problems
}

fn column_problems(db: &Connection) -> Vec<String> {
    let mut problems = Vec::new();
    let mut apart = Vec::new();
    for table in names(db, "'table'") {
        let mut query = db
            .prepare("SELECT name FROM pragma_table_info(?1)")
            .unwrap();
        let columns = query.query_map([&table], |row| row.get::<_, String>(0));
        for column in columns.unwrap().map(Result::unwrap) {
            let full = format!("{table}.{column}");
            if let Some((known, _)) = DELETED_APART.iter().find(|(known, _)| *known == full) {
                apart.push(*known);
                continue;
            }
            let hints = column.ends_with("_id") || HINTS.iter().any(|hint| column.contains(hint));
            if hints && column != PERSON && !NOT_PEOPLE.contains(&column.as_str()) {
                problems.push(format!(
                    "The column {full} may hold a person's Discord ID. If so, call it {PERSON}, or \
                     deleting a person's data misses it; if not, add `{column}` to NOT_PEOPLE in \
                     tests/database.rs."
                ));
            }
        }
    }
    for (known, _) in DELETED_APART {
        if !apart.contains(known) {
            problems.push(format!(
                "The column {known} is gone. Remove its line from DELETED_APART in \
                 tests/database.rs."
            ));
        }
    }
    problems
}

/// `tables` has the owner of each table. Comments and tests may name any.
fn use_problems(files: &[File], tables: &[(String, String)]) -> Vec<String> {
    let mut problems = Vec::new();
    for File { path, text } in files {
        if path.starts_with("src/testing/") || path.contains("/tests") {
            continue;
        }
        let text = text.split("#[cfg(test)]\nmod tests {").next().unwrap();
        for (number, line) in (1..).zip(text.lines()) {
            if line.trim_start().starts_with("//") {
                continue;
            }
            let line = line.split("-- ").next().unwrap();
            for word in line.split(|c: char| !c.is_alphanumeric() && c != '_') {
                let table = tables.iter().find(|(_, table)| table == word);
                if let Some((owner, table)) = table
                    && !path.starts_with(&home(owner))
                {
                    problems.push(format!(
                        "{path}:{number} uses the table {table}, which belongs to {}. Use only the \
                         tables of the same directory and those in migrations/, and get the rest \
                         through `Registry` or `Context` in src/features/mod.rs.",
                        home(owner)
                    ));
                }
            }
        }
    }
    problems
}

/// Every owner's tables, without the base tables.
fn tables() -> Vec<(String, String)> {
    let shared = names(&base(), "'table'");
    let mut tables = Vec::new();
    for (owner, migrations) in features::MIGRATIONS {
        let Ok(db) = alone(migrations) else { continue };
        let own = names(&db, "'table'").into_iter();
        let own = own.filter(|table| !shared.contains(table));
        tables.extend(own.map(|table| ((*owner).to_owned(), table)));
    }
    tables
}

fn name_problems(sets: &[(&str, &[&str])]) -> Vec<String> {
    const ALL: &str = "'table', 'index', 'trigger', 'view'";
    let shared = names(&base(), ALL);
    let mut problems = Vec::new();
    for (owner, migrations) in sets {
        let home = home(owner);
        let db = match alone(migrations) {
            Ok(db) => db,
            Err(error) => {
                problems.push(format!(
                    "The migrations in {home} fail when only the base tables and their own are \
                     there, at {error}. They may not use another feature's tables."
                ));
                continue;
            }
        };
        for name in names(&db, ALL) {
            if !shared.contains(&name) && !name.starts_with(&format!("{owner}_")) {
                problems.push(format!(
                    "A migration in {home} creates {name}. Start its name with {owner}_, so that it \
                     cannot clash with another feature's."
                ));
            }
        }
    }
    problems
}

#[test]
fn every_migration_runs() {
    let mut problems = list_problems(&files(&["src"], ".sql"), features::MIGRATIONS);
    // The list of the base tables is private.
    let store = fs::read_to_string(root().join("src/store.rs")).unwrap();
    let listed = store.split("include_str!(\"../").skip(1);
    let listed: Vec<_> = listed.filter_map(|rest| rest.split('"').next()).collect();
    let base = files(&["migrations"], ".sql");
    let base: Vec<_> = base.iter().map(|file| file.path.as_str()).collect();
    if listed != base {
        problems.push(format!(
            "BASE in src/store.rs has {listed:?}, but the files are {base:?}. List every file in \
             migrations/ there, in order."
        ));
    }
    check(&problems);
}

#[test]
fn tables_belong_to_one_feature() {
    let mut problems = name_problems(features::MIGRATIONS);
    let mut all = files(&["src"], ".rs");
    all.extend(files(&["src", "migrations"], ".sql"));
    problems.extend(use_problems(&all, &tables()));
    check(&problems);
}

#[test]
fn deletion_finds_every_person() {
    let db = base();
    for (owner, migrations) in features::MIGRATIONS {
        for (number, migration) in (1..).zip(*migrations) {
            if let Err(error) = db.execute_batch(migration) {
                let home = home(owner);
                panic!("\n\nMigration {number} in {home} does not run: {error}. Correct it.\n");
            }
        }
    }
    check(&column_problems(&db));
}

#[test]
fn mistakes_are_noticed() {
    let named = |migration: &str| name_problems(&[("roles", &[migration])]).len();
    assert_eq!(
        named("CREATE TABLE roles_a (id) ; CREATE INDEX roles_b ON roles_a (id)"),
        0
    );
    assert_eq!(named("CREATE TABLE a (id); CREATE INDEX b ON a (id)"), 2);
    assert_eq!(named("ALTER TABLE mentions_questions ADD COLUMN a"), 1);

    let tables = [("roles".to_owned(), "roles_a".to_owned())];
    let used = |path: &str, text: &str| {
        let (path, text) = (path.into(), text.into());
        use_problems(&[File { path, text }], &tables).len()
    };
    let query = "db.execute(\"DELETE FROM roles_a WHERE id = 1\")";
    assert_eq!(used("src/features/roles/state.rs", query), 0);
    assert_eq!(used("src/features/mentions/limits.rs", query), 1);
    assert_eq!(used("src/features/mentions/limits.rs", "// roles_a"), 0);
    assert_eq!(used("src/store.rs", "roles_a_b"), 0);
}
