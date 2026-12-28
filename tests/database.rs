//! Rules about the migrations. `discord_ids_of_people_are_only_in_columns_called_discord_id` in
//! `src/features/roles/tests.rs` checks the columns.

mod repository;

use public_server_bot::features;
use repository::{File, check, files, root};
use rusqlite::Connection;
use std::{collections::BTreeMap, fs};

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
fn names(db: &Connection) -> Vec<String> {
    let sql = "SELECT name FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'";
    let mut query = db.prepare(sql).unwrap();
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

fn name_problems(sets: &[(&str, &[&str])]) -> Vec<String> {
    let shared = names(&base());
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
        for name in names(&db) {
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
fn migrations_keep_to_their_feature() {
    check(&name_problems(features::MIGRATIONS));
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
}
