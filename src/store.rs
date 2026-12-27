//! `SQLite` storage: one connection, owned by one thread, behind an async handle.

use crate::{error::Failure, features};
use rusqlite::{Connection, OptionalExtension as _, params};
use std::{fmt, path::Path, thread, time::Duration};
use tokio::{
    sync::{mpsc, oneshot},
    time,
};

/// Numbered by position. Add to the end and never edit an old one.
const BASE: &[&str] = &[include_str!("../migrations/0001_base.sql")];

/// Marks the file as this bot's: "cbot".
const APPLICATION_ID: i32 = 0x6362_6f74;

const QUEUE: usize = 64;

/// The gateway loop waits this long for the health query, so it must stay far below a heartbeat.
const ANSWER_LIMIT: Duration = Duration::from_secs(5);

/// A feature's name and its migrations. Each feature has its own numbering, so branches that
/// add migrations to different features cannot collide.
pub type Migrations<'a> = &'a [(&'a str, &'a [&'a str])];

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

/// A handle to the database. Clones share the one connection.
#[derive(Clone, Debug)]
pub struct Store {
    jobs: mpsc::Sender<Job>,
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
    fn from(_: StoreError) -> Self {
        Self("the database could not be used")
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
        Ok(Self { jobs })
    }

    /// Resolves when the database thread has ended, which only a job that panics can cause.
    pub async fn ended(&self) {
        self.jobs.closed().await;
    }

    /// Whether the database answers a small query in time.
    pub async fn is_working(&self) -> bool {
        let query = self.call(|db| {
            db.query_row("SELECT max(at) FROM identifies", [], |row| {
                row.get::<_, Option<i64>>(0)
            })
        });
        matches!(time::timeout(ANSWER_LIMIT, query).await, Ok(Ok(_)))
    }

    /// Runs `work` on the database thread. Keep it short, and use a transaction for several
    /// writes that belong together. Once sent, it finishes even if the caller stops waiting.
    pub async fn call<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Result<T, StoreError> {
        let (reply, answer) = oneshot::channel();
        let job: Job = Box::new(move |connection| {
            let _ = reply.send(work(connection));
        });
        self.jobs.send(job).await.map_err(|_| StoreError::Stopped)?;
        Ok(answer.await.map_err(|_| StoreError::Stopped)??)
    }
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
