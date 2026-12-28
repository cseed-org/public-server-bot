//! Takes over from the old bot whom it had met, and who wants no messages. An operator runs this
//! once, while neither bot runs. See `docs/runbook.md`.
//!
//! It prints only counts. The old bot's file is read, never opened: `SQLite` works on a copy. The
//! new bot's file changes only with `--save`.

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
    path::Path,
};
use twilight_model::id::{Id, marker::UserMarker};

const UNREADABLE: Failure = Failure("the old bot's file cannot be read");
const NOT_THE_OLD_BOTS: Failure = Failure("the file is not the old bot's state.sqlite3");
const DAMAGED: Failure = Failure("the old bot's file is damaged");
const UNFINISHED: Failure = Failure("the old bot's file has an unfinished change next to it");
const TOO_LARGE: Failure = Failure("the file is over 100 MB, so it is not the old bot's");
const NOT_COPIED: Failure = Failure("there is no room for a temporary copy");
const RUNNING: Failure = Failure("the new bot is still running, so stop it first");
const NOT_SAVED: Failure = Failure("the new bot's database could not be written");

/// The real file has a small row for each person.
const LARGEST: u64 = 100_000_000;

/// Everyone in the old bot's data, and whether they want no messages.
struct Old {
    people: BTreeMap<Id<UserMarker>, bool>,
    unreadable: usize,
}

/// Without `save`, it only says what it would do.
pub fn import(old: &Path, new: &Path, save: bool) -> Result<String, Failure> {
    let copies = tempfile::tempdir().map_err(|_| NOT_COPIED)?;
    let old = read(old, &copies.path().join("old.sqlite3"))?;
    let opened = if save {
        store::open_alone(new)
    } else {
        store::open_copy(new, &copies.path().join("new.sqlite3"))
    };
    let mut db = opened.map_err(|error| match error {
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

/// Its size, or `None` if there is no such file.
fn size(file: &Path) -> Result<Option<u64>, Failure> {
    match fs::metadata(file) {
        Ok(found) if found.len() > LARGEST => Err(TOO_LARGE),
        Ok(found) => Ok(Some(found.len())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(UNREADABLE),
    }
}

fn copy_file(from: &Path, to: &Path) -> Result<(), Failure> {
    let content = fs::read(from).map_err(|_| UNREADABLE)?;
    fs::write(to, content).map_err(|_| NOT_COPIED)
}

fn read(file: &Path, copy: &Path) -> Result<Old, Failure> {
    size(file)?.ok_or(UNREADABLE)?;
    let mut journal = file.as_os_str().to_owned();
    journal.push("-journal");
    // The old bot uses the other kind of log, so this is not what it left.
    if size(Path::new(&journal))?.is_some_and(|size| size > 0) {
        return Err(UNFINISHED);
    }
    copy_file(file, copy)?;
    // If the old bot did not stop cleanly, its last changes are only in here.
    let log = store::log_of(file);
    if size(&log)?.is_some() {
        copy_file(&log, &store::log_of(copy))?;
    }
    let db = Connection::open(copy).map_err(|_| UNREADABLE)?;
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
