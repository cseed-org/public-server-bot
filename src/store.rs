//! `SQLite` storage: one connection, owned by one thread, behind an async handle.

use crate::{error::Failure, features};
use rusqlite::{Connection, ErrorCode, OptionalExtension as _, config::DbConfig, params};
use std::{
    fmt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    thread,
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

/// Numbered by position. Add to the end and never edit an old one: the test
/// `migrations_never_change` has the hash of each.
const BASE: &[&str] = &[include_str!("../migrations/0001_base.sql")];

/// Marks the file as this bot's: "cbot".
const APPLICATION_ID: i32 = 0x6362_6f74;

const QUEUE: usize = 64;

/// A feature's name and its migrations. Each feature has its own numbering, so branches that
/// add migrations to different features cannot collide.
pub type Migrations<'a> = &'a [(&'a str, &'a [&'a str])];

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

/// A handle to the database. Clones share the one connection.
#[derive(Clone, Debug)]
pub struct Store {
    jobs: mpsc::Sender<Job>,
    unsaved: Unsaved,
}

/// Why the last save failed. Empty again once one works.
#[derive(Clone, Debug, Default)]
struct Unsaved(Arc<Mutex<Option<&'static str>>>);

impl Unsaved {
    fn get(&self) -> Option<&'static str> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Damage stays noted whatever fails after it, because only it calls for a full check.
    fn note(&self, reason: &'static str) {
        let mut noted = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if *noted != Some(DAMAGED) {
            *noted = Some(reason);
        }
    }

    fn clear(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

const DAMAGED: &str = "its file is damaged";
/// Trying again later does not help.
pub const NEEDS_REPAIR: Failure = Failure("the database is damaged and needs a repair");

/// Why this error means that nothing can be saved, unlike a mistake in one query.
fn cannot_save(error: &rusqlite::Error) -> Option<&'static str> {
    match error.sqlite_error_code()? {
        ErrorCode::DiskFull => Some("the disk is full"),
        ErrorCode::ReadOnly => Some("it is read-only"),
        ErrorCode::SystemIoFailure | ErrorCode::CannotOpen => {
            Some("the disk could not be read or written")
        }
        ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase => Some(DAMAGED),
        // A short lock is normal. `problem` tries again itself, and so reports only a longer one.
        ErrorCode::DatabaseBusy => Some("another program keeps it locked"),
        _ => None,
    }
}

/// Fails if the file is damaged. Only the full check finds every row that an index lacks, and it
/// takes longer: about a tenth of a second for 60,000 rows on a fast computer.
pub(crate) fn check_intact(db: &Connection, full: bool) -> rusqlite::Result<()> {
    let check = if full {
        "integrity_check"
    } else {
        "quick_check"
    };
    let state: String = db.pragma_query_value(None, check, |row| row.get(0))?;
    if state != "ok" {
        let damaged = rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT);
        return Err(rusqlite::Error::SqliteFailure(damaged, None));
    }
    Ok(())
}

/// Fails unless the database is intact and has room. It writes several pages, because a full disk
/// can still take a single one, and leaves nothing behind.
fn try_to_save(db: &mut Connection, damaged: bool) -> rusqlite::Result<()> {
    check_intact(db, damaged)?;
    let transaction = db.transaction()?;
    transaction.execute_batch(
        "CREATE TABLE health_probe (x);
         INSERT INTO health_probe VALUES (zeroblob(65536));
         DROP TABLE health_probe",
    )?;
    transaction.commit()
}

#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    /// Written by a newer version of the bot.
    TooNew,
    /// Has tables of another program, like the Python bot's database.
    NotOurs,
    /// The database thread could not start, or a job ended it.
    Stopped,
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // The code only: SQLite's messages can quote stored values.
            Self::Sqlite(error) => write!(f, "database error ({:?})", error.sqlite_error_code()),
            Self::TooNew => f.write_str("the database was written by a newer version of the bot"),
            Self::NotOurs => f.write_str("the database belongs to another program"),
            Self::Stopped => f.write_str("the database is not running"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

impl From<StoreError> for Failure {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Sqlite(error) if cannot_save(&error) == Some(DAMAGED) => NEEDS_REPAIR,
            _ => Self("the database could not be used"),
        }
    }
}

impl Store {
    /// Opens the database, brings it up to date and starts its thread.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let connection = Connection::open(path)?;
        Self::start(prepare(connection, BASE, features::MIGRATIONS)?)
    }

    fn start(mut connection: Connection) -> Result<Self, StoreError> {
        let (jobs, mut queue) = mpsc::channel::<Job>(QUEUE);
        thread::Builder::new()
            .name("store".into())
            .spawn(move || {
                while let Some(job) = queue.blocking_recv() {
                    job(&mut connection);
                }
            })
            .map_err(|_| StoreError::Stopped)?;
        Ok(Self {
            jobs,
            unsaved: Unsaved::default(),
        })
    }

    /// Resolves when the database thread has ended, which only a job that panics can cause.
    pub async fn ended(&self) {
        self.jobs.closed().await;
    }

    /// What is wrong with the database, if anything. It waits for the jobs before it, so it can
    /// take long.
    ///
    /// It only reads, to spare the SD card. But once saving has failed, it tries a small write
    /// each time until one works, so that the bot also recovers when nothing else writes.
    pub async fn problem(&self) -> Option<&'static str> {
        let noted = self.unsaved.clone();
        let check = self.call(move |db| {
            // Read here and not before: a job that ran while this one waited may have found damage.
            if let Some(reason) = noted.get() {
                try_to_save(db, reason == DAMAGED)?;
                noted.clear();
                return Ok(());
            }
            db.query_row("SELECT max(at) FROM identifies", [], |_| Ok(()))
        });
        let checked = check.await;
        let unsaved = self.unsaved.get();
        unsaved.or_else(|| checked.err().map(|_| "it could not be read"))
    }

    /// Runs `work` on the database thread. Keep it short, and use a transaction for several
    /// writes that belong together. Once sent, it finishes even if the caller stops waiting.
    pub async fn call<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Result<T, StoreError> {
        let (reply, answer) = oneshot::channel();
        let unsaved = self.unsaved.clone();
        let job: Job = Box::new(move |connection| {
            let result = work(connection);
            if let Err(error) = &result
                && let Some(reason) = cannot_save(error)
            {
                unsaved.note(reason);
            }
            let _ = reply.send(result);
        });
        self.jobs.send(job).await.map_err(|_| StoreError::Stopped)?;
        Ok(answer.await.map_err(|_| StoreError::Stopped)??)
    }
}

/// The write-ahead log that `SQLite` keeps next to a database.
pub(crate) fn log_of(database: &Path) -> PathBuf {
    let mut path = database.as_os_str().to_owned();
    path.push("-wal");
    path.into()
}

/// Using the connection fails if anything else has the database open: the bot keeps a shared lock
/// for as long as it runs.
fn alone(path: &Path) -> rusqlite::Result<Connection> {
    let connection = Connection::open(path)?;
    connection.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
    Ok(connection)
}

/// Opens the database for a command that must not run next to the bot.
pub(crate) fn open_alone(path: &Path) -> Result<Connection, StoreError> {
    prepare(alone(path)?, BASE, features::MIGRATIONS)
}

/// The same with a new file, `copy`, so that the database stays exactly as it is. Without a
/// database, the copy is a new one.
pub(crate) fn open_copy(path: &Path, copy: &Path) -> Result<Connection, StoreError> {
    if path.exists() {
        let has_log = log_of(path).exists();
        let connection = alone(path)?;
        // Closing it would otherwise move what is in the log into the file.
        connection.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, has_log)?;
        connection.execute("VACUUM INTO ?1", [copy.to_string_lossy()])?;
    }
    prepare(Connection::open(copy)?, BASE, features::MIGRATIONS)
}

fn prepare(
    mut connection: Connection,
    base: &[&str],
    features: Migrations<'_>,
) -> Result<Connection, StoreError> {
    connection.busy_timeout(Duration::from_secs(5))?;
    // Checked before anything is written, so another program's file stays as it was.
    let owner: i32 = connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let tables: i64 =
        connection.query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))?;
    if owner != APPLICATION_ID && (owner != 0 || tables > 0) {
        return Err(StoreError::NotOurs);
    }
    connection.pragma_update(None, "journal_mode", "WAL")?;
    // An SD card can lose power: a committed change must survive that.
    connection.pragma_update(None, "synchronous", "FULL")?;
    connection.pragma_update(None, "secure_delete", true)?;
    connection.pragma_update(None, "foreign_keys", true)?;

    // All or nothing: a failed update leaves the database as the old version wrote it.
    let transaction = connection.transaction()?;
    transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS migrations (
            owner TEXT NOT NULL, number INTEGER NOT NULL, PRIMARY KEY (owner, number)
        ) STRICT",
    )?;
    let sets = || std::iter::once(("base", base)).chain(features.iter().copied());
    for (owner, applied) in applied(&transaction)? {
        let known = sets().find(|(name, _)| *name == owner);
        if known.is_none_or(|(_, migrations)| applied > migrations.len()) {
            return Err(StoreError::TooNew);
        }
    }
    for (owner, migrations) in sets() {
        for (number, migration) in (1_i64..).zip(migrations) {
            let done = transaction
                .query_row(
                    "SELECT 1 FROM migrations WHERE owner = ?1 AND number = ?2",
                    params![owner, number],
                    |_| Ok(()),
                )
                .optional()?;
            if done.is_none() {
                transaction.execute_batch(migration)?;
                transaction.execute(
                    "INSERT INTO migrations (owner, number) VALUES (?1, ?2)",
                    params![owner, number],
                )?;
            }
        }
    }
    transaction.commit()?;
    Ok(connection)
}

/// How many migrations each owner has applied.
fn applied(connection: &Connection) -> rusqlite::Result<Vec<(String, usize)>> {
    connection
        .prepare("SELECT owner, max(number) FROM migrations GROUP BY owner")?
        .query_map([], |row| Ok((row.get(0)?, row.get::<_, u32>(1)? as usize)))?
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: (&str, &[&str]) = ("one", &["CREATE TABLE one_a (x)"]);
    const TWO: (&str, &[&str]) = ("two", &["CREATE TABLE two_a (x)"]);

    fn tables(connection: &Connection) -> Vec<String> {
        connection
            .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn memory() -> Connection {
        Connection::open_in_memory().unwrap()
    }

    #[tokio::test]
    async fn data_survives_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bot.sqlite3");
        let store = Store::open(&path).unwrap();
        store
            .call(|db| db.execute("INSERT INTO identifies (at) VALUES (7)", []))
            .await
            .unwrap();
        drop(store);
        let at: i64 = Store::open(&path)
            .unwrap()
            .call(|db| db.query_row("SELECT at FROM identifies", [], |row| row.get(0)))
            .await
            .unwrap();
        assert_eq!(at, 7);
    }

    #[tokio::test]
    async fn the_database_is_set_up_for_power_loss() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("bot.sqlite3")).unwrap();
        for (pragma, expected) in [
            ("synchronous", 2),
            ("secure_delete", 1),
            ("foreign_keys", 1),
        ] {
            let value: i64 = store
                .call(move |db| db.pragma_query_value(None, pragma, |row| row.get(0)))
                .await
                .unwrap();
            assert_eq!(value, expected, "{pragma}");
        }
        let mode: String = store
            .call(|db| db.pragma_query_value(None, "journal_mode", |row| row.get(0)))
            .await
            .unwrap();
        assert_eq!(mode, "wal");
    }

    #[tokio::test]
    async fn one_membership_links_to_one_account() {
        let store = Store::start(prepare(memory(), BASE, &[]).unwrap()).unwrap();
        let link = async |discord_id: i64| {
            store
                .call(move |db| {
                    db.execute("INSERT INTO members VALUES (?1, 'm-1', 0)", [discord_id])
                })
                .await
        };
        link(1).await.unwrap();
        let error = link(2).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "database error (Some(ConstraintViolation))"
        );
        assert_eq!(Failure::from(error).0, "the database could not be used");
    }

    #[tokio::test]
    async fn a_dead_thread_is_an_error() {
        let store = Store::start(memory()).unwrap();
        let died = store.call(|_| -> rusqlite::Result<()> { panic!("synthetic") });
        assert!(matches!(died.await, Err(StoreError::Stopped)));
        let next = store.call(|_| Ok(())).await.unwrap_err();
        assert_eq!(next.to_string(), "the database is not running");
    }

    async fn save(store: &Store) -> Result<usize, StoreError> {
        let row = "INSERT INTO role_log (at, discord_id, role_id, action, reason, status)
                   VALUES (1, 2, 3, 'add', hex(zeroblob(9000)), 'done')";
        store.call(move |db| db.execute(row, [])).await
    }

    /// Runs statements that change how the connection behaves.
    async fn set(store: &Store, statements: &'static str) {
        let set = store.call(move |db| {
            db.prepare(statements)?.query([])?.next()?;
            Ok(())
        });
        set.await.unwrap();
    }

    #[test]
    fn a_failing_disk_means_that_nothing_can_be_saved() {
        let reason = |code| {
            let error = rusqlite::ffi::Error::new(code);
            cannot_save(&rusqlite::Error::SqliteFailure(error, None))
        };
        for code in [rusqlite::ffi::SQLITE_IOERR, rusqlite::ffi::SQLITE_CANTOPEN] {
            assert_eq!(reason(code), Some("the disk could not be read or written"));
        }
        assert_eq!(reason(rusqlite::ffi::SQLITE_CONSTRAINT), None);
    }

    #[tokio::test]
    async fn a_database_that_cannot_save_is_a_problem_until_it_can() {
        for (breaks, repairs, reason) in [
            // No page may be added: the same error as on a full disk.
            (
                "PRAGMA max_page_count = 1",
                "PRAGMA max_page_count = 100000",
                "the disk is full",
            ),
            (
                "PRAGMA query_only = 1",
                "PRAGMA query_only = 0",
                "it is read-only",
            ),
        ] {
            let store = Store::start(prepare(memory(), BASE, &[]).unwrap()).unwrap();
            assert_eq!(store.problem().await, None);
            set(&store, breaks).await;
            assert_eq!(store.problem().await, None, "nothing had to be saved yet");
            save(&store).await.unwrap_err();
            for _ in 0..2 {
                assert_eq!(store.problem().await, Some(reason));
            }
            // Nothing else writes.
            set(&store, repairs).await;
            assert_eq!(store.problem().await, None, "{reason}");
            save(&store).await.unwrap();
            let left = store.call(|db| Ok(tables(db))).await.unwrap();
            assert!(!left.contains(&"health_probe".to_owned()));
        }
    }

    #[tokio::test]
    async fn a_damaged_file_stays_a_problem() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bot.sqlite3");
        let store = Store::open(&path).unwrap();
        for _ in 0..20 {
            save(&store).await.unwrap();
        }
        set(&store, "PRAGMA wal_checkpoint(TRUNCATE)").await;
        drop(store);
        let mut bytes = std::fs::read(&path).unwrap();
        // The last pages hold the rows.
        let middle = bytes.len() / 2;
        bytes[middle..].fill(0xAA);
        std::fs::write(&path, bytes).unwrap();

        let store = Store::open(&path).unwrap();
        let read = store.call(|db| {
            db.query_row("SELECT sum(length(reason)) FROM role_log", [], |row| {
                row.get::<_, i64>(0)
            })
        });
        read.await.unwrap_err();
        // A write can still work, but that does not repair the file.
        for _ in 0..2 {
            assert_eq!(store.problem().await, Some("its file is damaged"));
        }
    }

    /// A database with a damaged index, which only a `delete_row` notices.
    fn with_damaged_index(dir: &Path) -> Store {
        let path = dir.join("bot.sqlite3");
        drop(Store::open(&path).unwrap());
        // The index leaves out the row, and then claims to hold it. The quick check misses this in
        // an index that holds only some rows.
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE things (x);
             CREATE INDEX things_x ON things (x) WHERE x <> 1;
             INSERT INTO things VALUES (1);
             PRAGMA writable_schema = ON;
             UPDATE sqlite_schema SET sql = 'CREATE INDEX things_x ON things (x) WHERE x > 0'
             WHERE name = 'things_x';",
        )
        .unwrap();
        drop(db);

        Store::open(&path).unwrap()
    }

    async fn delete_row(store: &Store) -> Result<usize, StoreError> {
        // By its number: clearing the whole table would not look at the index.
        let delete = "DELETE FROM things WHERE rowid = 1";
        store.call(move |db| db.execute(delete, [])).await
    }

    #[tokio::test]
    async fn a_damaged_index_stays_a_problem() {
        let dir = tempfile::tempdir().unwrap();
        let store = with_damaged_index(dir.path());
        let error = delete_row(&store).await.unwrap_err().to_string();
        assert!(error.contains("DatabaseCorrupt"), "{error}");
        for _ in 0..2 {
            assert_eq!(store.problem().await, Some(DAMAGED));
        }
        // Another kind of failure does not hide the damage.
        set(&store, "PRAGMA query_only = 1").await;
        save(&store).await.unwrap_err();
        set(&store, "PRAGMA query_only = 0").await;
        assert_eq!(store.problem().await, Some(DAMAGED));

        set(&store, "REINDEX things_x").await;
        assert_eq!(store.problem().await, None);
    }

    #[tokio::test]
    async fn damage_found_while_the_check_waits_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = with_damaged_index(dir.path());
        // Another failure was noted first, and is over.
        set(&store, "PRAGMA query_only = 1").await;
        save(&store).await.unwrap_err();
        set(&store, "PRAGMA query_only = 0").await;

        // `join` starts these in order, so the check is asked for before the damage is found.
        let (release, released) = std::sync::mpsc::channel::<()>();
        let busy = store.call(move |_| {
            let _ = released.recv();
            Ok(())
        });
        let (_, deleted, problem, ()) =
            tokio::join!(busy, delete_row(&store), store.problem(), async {
                release.send(()).unwrap();
            });
        deleted.unwrap_err();
        assert_eq!(problem, Some(DAMAGED));
        assert_eq!(store.problem().await, Some(DAMAGED));
    }

    #[tokio::test]
    async fn only_a_lock_that_lasts_is_a_problem() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bot.sqlite3");
        let store = Store::open(&path).unwrap();
        // Fail at once instead of after 5 seconds.
        set(&store, "PRAGMA busy_timeout = 0").await;
        let other = Connection::open(&path).unwrap();
        for _ in 0..2 {
            other.execute_batch("BEGIN IMMEDIATE").unwrap();
            let error = save(&store).await.unwrap_err().to_string();
            assert!(error.contains("DatabaseBusy"), "{error}");
            other.execute_batch("ROLLBACK").unwrap();
            assert_eq!(store.problem().await, None, "it was short");
        }

        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert_eq!(store.problem().await, None, "nothing had to be saved yet");
        save(&store).await.unwrap_err();
        for _ in 0..2 {
            let problem = store.problem().await;
            assert_eq!(problem, Some("another program keeps it locked"));
        }
        other.execute_batch("ROLLBACK").unwrap();
        assert_eq!(store.problem().await, None);
    }

    #[tokio::test]
    async fn a_mistake_in_one_query_is_not_a_problem() {
        let store = Store::start(prepare(memory(), BASE, &[]).unwrap()).unwrap();
        let mistake = store.call(|db| db.execute("INSERT INTO missing VALUES (1)", []));
        mistake.await.unwrap_err();
        assert_eq!(store.problem().await, None);
    }

    #[tokio::test]
    async fn checking_a_healthy_database_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("bot.sqlite3")).unwrap();
        save(&store).await.unwrap();
        let log = || std::fs::read(dir.path().join("bot.sqlite3-wal")).unwrap();
        let before = log();
        assert!(!before.is_empty());
        for _ in 0..3 {
            assert_eq!(store.problem().await, None);
        }
        assert!(log() == before);
    }

    /// Two branches each add a migration. Whichever merges first, both end up applied.
    #[test]
    fn parallel_branches_can_merge_in_any_order() {
        for (first, second) in [(ONE, TWO), (TWO, ONE)] {
            let connection = prepare(memory(), BASE, &[first]).unwrap();
            let connection = prepare(connection, BASE, &[first, second]).unwrap();
            let names = tables(&connection);
            assert!(names.contains(&"one_a".into()) && names.contains(&"two_a".into()));
            // Running again changes nothing.
            assert_eq!(
                tables(&prepare(connection, BASE, &[ONE, TWO]).unwrap()),
                names
            );
        }
    }

    /// The rule that keeps features apart: each names its tables after itself.
    #[test]
    fn features_create_only_their_own_tables() {
        let base = tables(&prepare(memory(), BASE, &[]).unwrap());
        for set in features::MIGRATIONS {
            let connection = prepare(memory(), BASE, &[*set]).unwrap();
            for table in tables(&connection) {
                let own = table.starts_with(&format!("{}_", set.0));
                assert!(
                    own || base.contains(&table),
                    "{table} must start with {}_",
                    set.0
                );
            }
        }
    }

    /// Every version of the database that a bot may have written becomes the same as a new one.
    #[test]
    fn older_databases_are_brought_up_to_date() {
        let schema = |db: &Connection| -> Vec<Option<String>> {
            let sql = "SELECT sql FROM sqlite_schema ORDER BY name";
            let mut rows = db.prepare(sql).unwrap();
            let rows = rows.query_map([], |row| row.get(0)).unwrap();
            rows.map(Result::unwrap).collect()
        };
        let new = schema(&prepare(memory(), BASE, features::MIGRATIONS).unwrap());
        for (at, (name, migrations)) in features::MIGRATIONS.iter().enumerate() {
            for count in 0..migrations.len() {
                let mut older = features::MIGRATIONS.to_vec();
                older[at].1 = &migrations[..count];
                let older = prepare(memory(), BASE, &older).unwrap();
                let updated = prepare(older, BASE, features::MIGRATIONS).unwrap();
                assert_eq!(schema(&updated), new, "{name} after {count}");
            }
        }
    }

    /// Every migration: its owner, its number and the SHA-256 of its file with LF line endings.
    const PINNED: &[&str] = &[
        "base 1 783b3baa2cc36c8eb5e596b4da1ec9c216a322a3cf0159496028ac0ee2a27e4e",
        "verification 1 c3b65683a1679b53ee392fcc40581518d13880e4686a674fab0c67ee48861ac1",
        "verification 2 cc1ba63393b6a1f6fd13d5a83d98aa276f832bb5c0d103a670aa1b306d247415",
        "verification 3 db0418d56a80f9e143e5588087fcf719986a371a3159fc0b5986ec952b843a82",
        "roles 1 2c3e389cc14c954e374fa7d04b7e91e3ffe3d4f393fcbbf3ba737c695d2ac129",
        "roles 2 bfcfca4621d56ae5e12da533690f2e3faa211df6bad48c103e896abcfbdbeb63",
        "mentions 1 69c21f067c8657a43bffa22f8cad6e83ef7493e6a18e2e7ed374b5ae4c336d77",
        "mentions 2 024a44e03979d243efa77365b3a86dce1245ef3b5ef13dc760f00c7847d0fa67",
        "settings 1 8ff91cd403e707edda2b0f70abbd9dedeef2f3e360d03cba27f52dfbcb9f0430",
    ];

    /// What is wrong with the migrations, and what to do about it. Empty if all is well.
    fn unlike_pinned(sets: Migrations<'_>, pinned: &[&str]) -> Vec<String> {
        let mut problems = Vec::new();
        let mut names = Vec::new();
        for (owner, migrations) in sets {
            for (number, migration) in (1..).zip(*migrations) {
                // A checkout on Windows can have CRLF.
                let text = migration.replace("\r\n", "\n");
                let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, text.as_bytes());
                let digest: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
                let name = format!("{owner} {number} ");
                match pinned.iter().find(|pin| pin.starts_with(&name)) {
                    None => problems.push(format!(
                        "{name}is new. Add this line to PINNED in src/store.rs:\n    \
                         \"{name}{digest}\","
                    )),
                    Some(pin) if **pin != format!("{name}{digest}") => problems.push(format!(
                        "{name}was changed. Never edit a migration that is on main: databases \
                         that already have it never run it again. Undo the change, leave PINNED \
                         alone, and add a new migration. Only if this one is not on main yet, \
                         remove its line from PINNED and run this test again."
                    )),
                    Some(_) => {}
                }
                names.push(name);
            }
        }
        for pin in pinned {
            if !names.iter().any(|name| pin.starts_with(name)) {
                problems.push(format!(
                    "{pin} is gone. Never remove a migration that is on main: databases that \
                     already have it would be refused. Put it back."
                ));
            }
        }
        problems
    }

    /// A database runs each migration once, so it would never notice a change to an old one.
    #[test]
    fn migrations_never_change() {
        let sets = [&[("base", BASE)], features::MIGRATIONS].concat();
        let problems = unlike_pinned(&sets, PINNED);
        assert!(problems.is_empty(), "\n{}", problems.join("\n"));
    }

    #[test]
    fn a_changed_new_or_missing_migration_is_noticed() {
        // The SHA-256 of "SELECT 1;\nSELECT 2;\n".
        let pinned = ["one 1 82efb67f3010c6eb7ead02e4f6d9550633dbc1407f99aa487468e7b2567aebbc"];
        let problems = |migrations: &[&str]| unlike_pinned(&[("one", migrations)], &pinned);
        assert!(problems(&["SELECT 1;\nSELECT 2;\n"]).is_empty());
        assert!(problems(&["SELECT 1;\r\nSELECT 2;\r\n"]).is_empty());

        let only = |migrations: &[&str], text: &str| {
            let problems = problems(migrations);
            assert_eq!(problems.len(), 1, "{problems:?}");
            assert!(problems[0].contains(text), "{problems:?}");
        };
        only(&["SELECT 1;\nSELECT 3;\n"], "was changed");
        only(&["SELECT 1;\nSELECT 2;\n", "SELECT 3"], "one 2 is new");
        only(&[], "is gone");
    }

    #[test]
    fn a_failed_update_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bot.sqlite3");
        let open =
            |features: Migrations<'_>| prepare(Connection::open(&path).unwrap(), BASE, features);
        let before = tables(&open(&[ONE]).unwrap());
        let broken: (&str, &[&str]) = ("two", &["CREATE TABLE two_a (x); nonsense"]);
        assert!(open(&[ONE, broken]).is_err());
        assert_eq!(tables(&open(&[ONE]).unwrap()), before);
    }

    #[test]
    fn a_newer_or_foreign_database_is_refused() {
        let refused = |connection| prepare(connection, BASE, &[]).unwrap_err().to_string();
        // A feature this version does not know, and a base migration it does not have.
        assert!(refused(prepare(memory(), BASE, &[ONE]).unwrap()).contains("newer"));
        let connection = prepare(memory(), BASE, &[]).unwrap();
        let next = "INSERT INTO migrations VALUES ('base', 99)";
        connection.execute(next, []).unwrap();
        assert!(refused(connection).contains("newer"));

        let python = memory();
        python.execute_batch("CREATE TABLE opt_outs (id)").unwrap();
        assert!(refused(python).contains("another program"));
        let other = memory();
        other.pragma_update(None, "application_id", 5).unwrap();
        assert!(refused(other).contains("another program"));
    }
}
