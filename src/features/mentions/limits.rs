//! How many mentions get an answer. The counts are in the database, so they survive restarts.

use crate::store::{Store, StoreError};
use rusqlite::{Connection, OptionalExtension as _, params};
use twilight_model::channel::Message;

const HOUR: i64 = 60 * 60;
const DAY: i64 = 24 * HOUR;

/// For one person.
pub const PER_HOUR: u32 = 5;
pub const PER_DAY: u32 = 15;
/// For everyone together.
pub const ALL_PER_DAY: u32 = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Claim {
    Answer,
    /// Over a limit. Say so.
    Refuse,
    /// Already handled, or already told about the limit within the last hour.
    Ignore,
}

/// Decides about a mention, and counts it before anything is sent.
pub(super) async fn claim(store: &Store, message: &Message, now: i64) -> Result<Claim, StoreError> {
    let message_id = message.id.get().cast_signed();
    let person = message.author.id.get().cast_signed();
    store
        .call(move |db| decide(db, message_id, person, now))
        .await
}

/// Forgets everything older than a day.
pub(super) async fn forget(store: &Store, now: i64) -> Result<(), StoreError> {
    let delete = "DELETE FROM mentions_questions WHERE at <= ?1";
    store
        .call(move |db| db.execute(delete, [now - DAY]))
        .await?;
    Ok(())
}

fn decide(db: &mut Connection, message: i64, person: i64, now: i64) -> rusqlite::Result<Claim> {
    let transaction = db.transaction()?;
    let seen = transaction
        .query_row(
            "SELECT 1 FROM mentions_questions WHERE message_id = ?1",
            [message],
            |_| Ok(()),
        )
        .optional()?;
    if seen.is_some() {
        return Ok(Claim::Ignore);
    }
    let (hour, day, all, told): (u32, u32, u32, bool) = transaction.query_row(
        "SELECT count(*) FILTER (WHERE NOT refused AND discord_id = ?1 AND at > ?2),
                count(*) FILTER (WHERE NOT refused AND discord_id = ?1),
                count(*) FILTER (WHERE NOT refused),
                count(*) FILTER (WHERE refused AND discord_id = ?1 AND at > ?2) > 0
         FROM mentions_questions WHERE at > ?3",
        [person, now - HOUR, now - DAY],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    let refused = hour >= PER_HOUR || day >= PER_DAY || all >= ALL_PER_DAY;
    if refused && told {
        return Ok(Claim::Ignore);
    }
    transaction.execute(
        "INSERT INTO mentions_questions (message_id, discord_id, at, refused)
         VALUES (?1, ?2, ?3, ?4)",
        params![message, person, now, refused],
    )?;
    transaction.commit()?;
    Ok(if refused {
        Claim::Refuse
    } else {
        Claim::Answer
    })
}
