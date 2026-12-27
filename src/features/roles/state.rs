//! What the feature reads from and writes to the database.

use crate::{error::Failure, store::Store};
use rusqlite::{Connection, OptionalExtension as _, Row, Transaction, params};
use std::collections::{BTreeMap, BTreeSet};
use twilight_model::id::{
    Id,
    marker::{MessageMarker, RoleMarker, UserMarker},
};

/// A press that was never finished, because the bot stopped, blocks its request for this long.
/// Longer than the dispatcher lets a handler run.
const CLAIM_SECONDS: i64 = 5 * 60;

const HELP_WINDOW: i64 = 30 * 24 * 60 * 60;
const HELP_REQUESTS: i64 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Give the role?
    Help,
    /// Take the role away?
    Review,
}

impl Kind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Help => "help",
            Self::Review => "review",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub id: i64,
    pub kind: Kind,
    pub person: Id<UserMarker>,
    pub role: Id<RoleMarker>,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Yes,
    No,
    /// There was nothing left to decide.
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filed {
    New,
    AlreadyOpen,
    TooMany,
}

/// Discord's IDs fit in 63 bits, so storing them signed loses nothing.
pub const fn stored<T>(id: Id<T>) -> i64 {
    id.get().cast_signed()
}

fn id_at<T>(row: &Row<'_>, column: &str) -> rusqlite::Result<Id<T>> {
    let value: i64 = row.get(column)?;
    Id::new_checked(value.cast_unsigned()).ok_or(rusqlite::Error::IntegralValueOutOfRange(0, value))
}

fn request(row: &Row<'_>) -> rusqlite::Result<Request> {
    let kind: String = row.get("kind")?;
    Ok(Request {
        id: row.get("id")?,
        kind: if kind == "help" {
            Kind::Help
        } else {
            Kind::Review
        },
        person: id_at(row, "discord_id")?,
        role: id_at(row, "role_id")?,
        reason: row.get("reason")?,
    })
}

/// The highest request ID that a deletion may have removed.
const LAST_DELETED: &str = "last-deleted-request";

/// Never uses an ID again: an old message's buttons would then decide about someone else.
const INSERT: &str = "INSERT INTO roles_requests (id, kind, discord_id, role_id, reason, created_at)
    VALUES (1 + max(
        (SELECT coalesce(max(id), 0) FROM roles_requests),
        (SELECT coalesce(max(value), 0) FROM roles_state WHERE name = 'last-deleted-request')
    ), ?1, ?2, ?3, ?4, ?5) ON CONFLICT DO NOTHING";

pub async fn ask_for_help(
    store: &Store,
    person: Id<UserMarker>,
    role: Id<RoleMarker>,
    reason: &'static str,
    now: i64,
) -> Result<Filed, Failure> {
    let filed = store
        .call(move |db| {
            let open: bool = db.query_row(
                "SELECT EXISTS (SELECT 1 FROM roles_requests WHERE kind = 'help'
                 AND discord_id = ?1 AND role_id = ?2 AND status IN ('open', 'claimed'))",
                params![stored(person), stored(role)],
                |row| row.get(0),
            )?;
            if open {
                return Ok(Filed::AlreadyOpen);
            }
            let recent: i64 = db.query_row(
                "SELECT count(*) FROM roles_requests
                 WHERE kind = 'help' AND discord_id = ?1 AND created_at > ?2",
                params![stored(person), now - HELP_WINDOW],
                |row| row.get(0),
            )?;
            if recent >= HELP_REQUESTS {
                return Ok(Filed::TooMany);
            }
            db.execute(
                INSERT,
                params!["help", stored(person), stored(role), reason, now],
            )?;
            Ok(Filed::New)
        })
        .await?;
    Ok(filed)
}

/// Asks officers whether to take a role away.
pub async fn ask_for_review(
    store: &Store,
    person: Id<UserMarker>,
    role: Id<RoleMarker>,
    reason: &'static str,
    now: i64,
) -> Result<(), Failure> {
    store
        .call(move |db| {
            db.execute(
                INSERT,
                params!["review", stored(person), stored(role), reason, now],
            )
        })
        .await?;
    Ok(())
}

/// People about whom a review is open, or was answered with Keep. They are not asked about again.
pub async fn reviewed(
    store: &Store,
    role: Id<RoleMarker>,
) -> Result<BTreeSet<Id<UserMarker>>, Failure> {
    let people = store
        .call(move |db| {
            db.prepare(
                "SELECT discord_id FROM roles_requests WHERE kind = 'review' AND role_id = ?1
                 AND status IN ('open', 'claimed', 'no')",
            )?
            .query_map([stored(role)], |row| id_at(row, "discord_id"))?
            .collect()
        })
        .await?;
    Ok(people)
}

/// Forgets reviews of people who are on the list again, Keep included: if they leave it once
/// more, officers are asked once more.
pub async fn close_reviews(
    store: &Store,
    role: Id<RoleMarker>,
    returned: Vec<Id<UserMarker>>,
) -> Result<(), Failure> {
    store
        .call(move |db| {
            let transaction = db.transaction()?;
            for person in returned {
                transaction.execute(
                    "UPDATE roles_requests SET status = 'closed' WHERE kind = 'review'
                     AND discord_id = ?1 AND role_id = ?2 AND status IN ('open', 'no')",
                    params![stored(person), stored(role)],
                )?;
            }
            transaction.commit()
        })
        .await?;
    Ok(())
}

/// Takes a request for one officer. Only one of several presses at the same time gets it.
pub async fn claim(
    store: &Store,
    id: i64,
    officer: Id<UserMarker>,
    now: i64,
) -> Result<Option<Request>, Failure> {
    let claimed = store
        .call(move |db| {
            db.query_row(
                "UPDATE roles_requests SET status = 'claimed', officer_id = ?2, decided_at = ?3
                 WHERE id = ?1
                 AND (status = 'open' OR (status = 'claimed' AND decided_at <= ?3 - ?4))
                 RETURNING *",
                params![id, stored(officer), now, CLAIM_SECONDS],
                request,
            )
            .optional()
        })
        .await?;
    Ok(claimed)
}

/// Records the officer's decision. Returns `false` if the request was deleted meanwhile.
pub async fn finish(
    store: &Store,
    id: i64,
    decision: Decision,
    now: i64,
) -> Result<bool, Failure> {
    let status = match decision {
        Decision::Yes => "yes",
        Decision::No => "no",
        Decision::Closed => "closed",
    };
    let finished = store
        .call(move |db| {
            db.execute(
                "UPDATE roles_requests SET status = ?2, decided_at = ?3
                 WHERE id = ?1 AND status = 'claimed'",
                params![id, status, now],
            )
        })
        .await?;
    Ok(finished == 1)
}

/// Gives a claimed request back, so that an officer can try again. Returns `false` if it was
/// deleted meanwhile.
pub async fn release(store: &Store, id: i64) -> Result<bool, Failure> {
    let released = store
        .call(move |db| {
            db.execute(
                "UPDATE roles_requests SET status = 'open', officer_id = NULL, decided_at = NULL
                 WHERE id = ?1 AND status = 'claimed'",
                [id],
            )
        })
        .await?;
    Ok(released == 1)
}

pub async fn unposted(store: &Store, limit: i64) -> Result<Vec<Request>, Failure> {
    let requests = store
        .call(move |db| {
            db.prepare(
                "SELECT * FROM roles_requests WHERE status = 'open' AND posted_at IS NULL
                 ORDER BY id LIMIT ?1",
            )?
            .query_map([limit], request)?
            .collect()
        })
        .await?;
    Ok(requests)
}

pub async fn mark_posted(
    store: &Store,
    id: i64,
    message: Id<MessageMarker>,
    now: i64,
) -> Result<(), Failure> {
    store
        .call(move |db| {
            let transaction = db.transaction()?;
            let marked = transaction.execute(
                "UPDATE roles_requests SET posted_at = ?2, message_id = ?3 WHERE id = ?1",
                params![id, now, stored(message)],
            )?;
            if marked == 0 {
                // The person's data was deleted while the message was on its way.
                transaction.execute(
                    "INSERT INTO roles_redactions (message_id, request_id) VALUES (?1, ?2)",
                    params![stored(message), id],
                )?;
            }
            transaction.commit()
        })
        .await?;
    Ok(())
}

/// Messages that still name a person whose data was deleted, with their request's ID.
pub async fn redactions(store: &Store) -> Result<Vec<(Id<MessageMarker>, i64)>, Failure> {
    let messages = store
        .call(|db| {
            db.prepare("SELECT message_id, request_id FROM roles_redactions ORDER BY message_id")?
                .query_map([], |row| Ok((id_at(row, "message_id")?, row.get(1)?)))?
                .collect()
        })
        .await?;
    Ok(messages)
}

pub async fn redacted(store: &Store, message: Id<MessageMarker>) -> Result<(), Failure> {
    store
        .call(move |db| {
            db.execute(
                "DELETE FROM roles_redactions WHERE message_id = ?1",
                [stored(message)],
            )
        })
        .await?;
    Ok(())
}

pub async fn number(store: &Store, name: &'static str) -> Result<Option<i64>, Failure> {
    let value = store
        .call(move |db| {
            db.query_row(
                "SELECT value FROM roles_state WHERE name = ?1",
                [name],
                |row| row.get(0),
            )
            .optional()
        })
        .await?;
    Ok(value)
}

pub async fn set_numbers(
    store: &Store,
    numbers: Vec<(&'static str, i64)>,
) -> Result<(), Failure> {
    store
        .call(move |db| {
            let transaction = db.transaction()?;
            for (name, value) in numbers {
                transaction.execute(
                    "INSERT OR REPLACE INTO roles_state (name, value) VALUES (?1, ?2)",
                    params![name, value],
                )?;
            }
            transaction.commit()
        })
        .await?;
    Ok(())
}

/// Every membership that a Discord account proved it owns.
pub async fn linked(store: &Store) -> Result<Vec<(Id<UserMarker>, String)>, Failure> {
    let links = store
        .call(|db| {
            db.prepare("SELECT discord_id, membership_id FROM members ORDER BY discord_id")?
                .query_map([], |row| Ok((id_at(row, "discord_id")?, row.get(1)?)))?
                .collect()
        })
        .await?;
    Ok(links)
}

/// When the bot gave each person this role, unless it took it away again later.
///
/// `unconfirmed` includes changes that the bot was making when it stopped. It had checked that
/// the person did not have the role, so if they do now, it very likely came from the bot.
pub async fn given(
    store: &Store,
    role: Id<RoleMarker>,
    unconfirmed: bool,
) -> Result<BTreeMap<Id<UserMarker>, i64>, Failure> {
    let given = store
        .call(move |db| {
            // SQLite takes the other columns from the row with the highest id.
            db.prepare(
                "SELECT discord_id, action, at, max(id) FROM role_log
                 WHERE role_id = ?1 AND (status = 'done' OR (?2 AND status = 'started'))
                 GROUP BY discord_id",
            )?
            .query_map(params![stored(role), unconfirmed], |row| {
                let action: String = row.get("action")?;
                Ok((action == "add", id_at(row, "discord_id")?, row.get("at")?))
            })?
            .filter_map(|row| match row {
                Ok((added, person, at)) => added.then_some(Ok((person, at))),
                Err(error) => Some(Err(error)),
            })
            .collect()
        })
        .await?;
    Ok(given)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    pub id: i64,
    pub at: i64,
    pub person: Id<UserMarker>,
    pub role: Id<RoleMarker>,
    pub added: bool,
    pub reason: String,
    pub status: String,
}

/// Role changes that officers have not been shown yet, oldest first.
pub async fn new_role_changes(
    store: &Store,
    shown: i64,
    limit: i64,
) -> Result<Vec<LogEntry>, Failure> {
    let entries = store
        .call(move |db| {
            db.prepare("SELECT * FROM role_log WHERE id > ?1 ORDER BY id LIMIT ?2")?
                .query_map([shown, limit], |row| {
                    let action: String = row.get("action")?;
                    Ok(LogEntry {
                        id: row.get("id")?,
                        at: row.get("at")?,
                        person: id_at(row, "discord_id")?,
                        role: id_at(row, "role_id")?,
                        added: action == "add",
                        reason: row.get("reason")?,
                        status: row.get("status")?,
                    })
                })?
                .collect()
        })
        .await?;
    Ok(entries)
}

/// Counts for the officers' summary.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// How often each role change happened: role, whether it was added, status, times.
    pub changes: Vec<(Id<RoleMarker>, bool, String, i64)>,
    pub help: i64,
    pub reviews: i64,
}

pub async fn counts(store: &Store, since: i64) -> Result<Counts, Failure> {
    let counts = store
        .call(move |db| {
            let changes = db
                .prepare(
                    "SELECT role_id, action, status, count(*) AS times FROM role_log
                     WHERE at >= ?1 GROUP BY role_id, action, status
                     ORDER BY role_id, action, status",
                )?
                .query_map([since], |row| {
                    let action: String = row.get("action")?;
                    Ok((
                        id_at(row, "role_id")?,
                        action == "add",
                        row.get("status")?,
                        row.get("times")?,
                    ))
                })?
                .collect::<rusqlite::Result<_>>()?;
            let waiting = |kind: Kind| {
                db.query_row(
                    "SELECT count(*) FROM roles_requests
                     WHERE kind = ?1 AND status IN ('open', 'claimed')",
                    [kind.as_str()],
                    |row| row.get(0),
                )
            };
            Ok(Counts {
                changes,
                help: waiting(Kind::Help)?,
                reviews: waiting(Kind::Review)?,
            })
        })
        .await?;
    Ok(counts)
}

/// Ends the name of a table that only marks who the bot has met.
pub const MET: &str = "_met";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Forgotten {
    pub rows: usize,
    /// Whether a bare marker says that the bot has met this person. Without it they would look
    /// new, and be invited to verify again.
    pub marker: bool,
}

/// Deletes every row about a person, in the base tables and every feature's: each table that is
/// about a person calls their Discord ID `discord_id`. A table whose name ends in `_met` holds only
/// the IDs of people the bot has met, and is kept.
pub async fn forget(store: &Store, person: Id<UserMarker>) -> Result<Forgotten, Failure> {
    let forgotten = store
        .call(move |db| {
            let transaction = db.transaction()?;
            // Tables may refer to each other, so check that only at the end.
            transaction.pragma_update(None, "defer_foreign_keys", true)?;
            let forgotten = delete_person(&transaction, stored(person))?;
            transaction.commit()?;
            // Otherwise the rows stay readable in the write-ahead log for a while. This can fail
            // while a backup runs; the log is then cleared later.
            let _ = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
            Ok(forgotten)
        })
        .await?;
    Ok(forgotten)
}

fn delete_person(transaction: &Transaction<'_>, person: i64) -> rusqlite::Result<Forgotten> {
    transaction.execute(
        "INSERT OR IGNORE INTO roles_redactions (message_id, request_id)
         SELECT message_id, id FROM roles_requests
         WHERE discord_id = ?1 AND message_id IS NOT NULL",
        [person],
    )?;
    transaction.execute(
        "INSERT INTO roles_state (name, value) SELECT ?1, coalesce(max(id), 0) FROM roles_requests
         WHERE true ON CONFLICT (name) DO UPDATE SET value = max(value, excluded.value)",
        [LAST_DELETED],
    )?;
    let mut forgotten = Forgotten {
        rows: 0,
        marker: false,
    };
    for table in tables_about_people(transaction)? {
        let only_marks = table.ends_with(MET);
        let table = table.replace('"', "\"\"");
        if only_marks {
            forgotten.marker |= transaction.query_row(
                &format!("SELECT EXISTS (SELECT 1 FROM \"{table}\" WHERE discord_id = ?1)"),
                [person],
                |row| row.get::<_, bool>(0),
            )?;
        } else {
            let delete = format!("DELETE FROM \"{table}\" WHERE discord_id = ?1");
            forgotten.rows += transaction.execute(&delete, [person])?;
        }
    }
    // An officer can ask to be forgotten too.
    transaction.execute(
        "UPDATE roles_requests SET officer_id = NULL WHERE officer_id = ?1",
        [person],
    )?;
    // Ids of deleted rows at the end of role_log are used again: they must count as not shown.
    transaction.execute(
        "UPDATE roles_state SET value = min(value, (SELECT coalesce(max(id), 0) FROM role_log))
         WHERE name = ?1",
        [super::ROLE_LOG_SHOWN],
    )?;
    Ok(forgotten)
}

/// Every table with a person's Discord ID.
pub fn tables_about_people(db: &Connection) -> rusqlite::Result<Vec<String>> {
    db.prepare(
        "SELECT t.name FROM sqlite_schema AS t JOIN pragma_table_info(t.name) AS c
         WHERE t.type = 'table' AND c.name = 'discord_id' ORDER BY t.name",
    )?
    .query_map([], |row| row.get(0))?
    .collect()
}
