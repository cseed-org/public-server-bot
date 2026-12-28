//! Takes over from the old bot whom it had met, and who wants no messages. An operator runs this
//! once, while neither bot runs. See `docs/runbook.md`.
//!
//! It prints only counts. The old bot's file is read, never opened: `SQLite` works on a copy.

use crate::{
    clock::{Clock as _, SystemClock},
    error::Failure,
    features::verification,
    store::{self, StoreError},
};
use rusqlite::{Connection, ErrorCode, types::ValueRef};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};
use twilight_model::id::{Id, marker::UserMarker};

const UNREADABLE: Failure = Failure("the old bot's file cannot be read");
const NOT_THE_OLD_BOTS: Failure = Failure("the file is not the old bot's state.sqlite3");
const DAMAGED: Failure = Failure("the old bot's file is damaged");
const NOT_COPIED: Failure = Failure("there is no room for a copy of the old bot's file");
const RUNNING: Failure = Failure("the new bot is still running, so stop it first");
const NOT_SAVED: Failure = Failure("the new bot's database could not be written");

/// Everyone in the old bot's data, and whether they want no messages.
struct Old {
    people: BTreeMap<Id<UserMarker>, bool>,
    unreadable: usize,
}

/// Without `save`, it only says what it would do.
pub fn import(old: &Path, new: &Path, save: bool) -> Result<String, Failure> {
    let old = read(old)?;
    // Without a database yet, trying it out must not create one.
    let path = (save || new.exists()).then_some(new);
    let mut db = store::open_alone(path).map_err(|error| match error {
        StoreError::Sqlite(error) if error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy) => {
            RUNNING
        }
        StoreError::TooNew => Failure("a newer version of the bot wrote its database"),
        StoreError::NotOurs => Failure("DATABASE_FILE is not the new bot's database"),
        error => error.into(),
    })?;
    let added = take_over(&mut db, &old, save).map_err(|_| NOT_SAVED)?;
    Ok(report(&old, added, save))
}

fn read(file: &Path) -> Result<Old, Failure> {
    let copies = tempfile::tempdir().map_err(|_| NOT_COPIED)?;
    let copy = copies.path().join("old.sqlite3");
    let content = fs::read(file).map_err(|_| UNREADABLE)?;
    fs::write(&copy, content).map_err(|_| NOT_COPIED)?;
    // If the old bot did not stop cleanly, its last changes are only in here.
    match fs::read(log_of(file)) {
        Ok(log) => fs::write(log_of(&copy), log).map_err(|_| NOT_COPIED)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err(UNREADABLE),
    }
    let db = Connection::open(&copy).map_err(|_| UNREADABLE)?;
    store::check_intact(&db, true).map_err(|error| match error.sqlite_error_code() {
        Some(ErrorCode::NotADatabase) => NOT_THE_OLD_BOTS,
        _ => DAMAGED,
    })?;
    let mut statement = db
        .prepare("SELECT user_id, opted_out FROM users")
        .map_err(|_| NOT_THE_OLD_BOTS)?;
    let mut rows = statement.query([]).map_err(|_| UNREADABLE)?;
    let mut old = Old {
        people: BTreeMap::new(),
        unreadable: 0,
    };
    while let Some(row) = rows.next().map_err(|_| UNREADABLE)? {
        let id = row.get_ref(0).ok().and_then(|id| id.as_str().ok());
        let Some(id) = id.and_then(|id| id.parse().ok()) else {
            old.unreadable += 1;
            continue;
        };
        // In doubt, they want no messages.
        let opted_out = !matches!(row.get_ref(1), Ok(ValueRef::Integer(0)));
        *old.people.entry(id).or_default() |= opted_out;
    }
    Ok(old)
}

/// The write-ahead log that `SQLite` keeps next to a database.
fn log_of(database: &Path) -> PathBuf {
    let mut path = database.as_os_str().to_owned();
    path.push("-wal");
    path.into()
}

/// All or nothing. Returns how many people are new to this bot.
fn take_over(db: &mut Connection, old: &Old, save: bool) -> rusqlite::Result<usize> {
    let now = SystemClock.now();
    let transaction = db.transaction()?;
    let mut added = 0;
    for (person, opted_out) in &old.people {
        if verification::take_over(&transaction, *person, *opted_out, now)? {
            added += 1;
        }
    }
    if save {
        transaction.commit()?;
    }
    Ok(added)
}

fn report(old: &Old, added: usize, save: bool) -> String {
    let opted_out = old.people.values().filter(|opted_out| **opted_out).count();
    let end = if save {
        "Saved."
    } else {
        "Nothing was saved. To save it, run the same command with --save at the end."
    };
    format!(
        "In the old bot's data:\n\
         - People who want no messages: {opted_out}\n\
         - Others it had met: {}\n\
         - Rows that cannot be read, so they are left out: {}\n\
         New to this bot: {added}\n\
         {end}",
        old.people.len() - opted_out,
        old.unreadable
    )
}
