//! Asks the website which membership an account was stored for: about people who join, so that
//! members get their role back without a code, and once after a start with an empty database, about
//! everyone with the Member role.
//!
//! An account that is missing from an answer may still belong to a member, so it changes nothing.

use super::{
    Verification,
    codes::{Person, ROLE_REASON, person, sql},
    jobs::Rounds,
    notices,
    people::{self, Seen},
};
use crate::{
    error::{Failure, SendError},
    features::Context,
    outbound::Linked,
};
use rusqlite::{Connection, OptionalExtension as _, Transaction, params};

/// The mark of a new database, until everyone with the Member role is in `verification_questions`.
pub(super) const LINKS_TO_READ: &str = "links_to_read";

/// The website accepts this many accounts in one question, and 30 questions a minute. There is one
/// in each round.
const BATCH: i64 = 100;
const RETRY: i64 = 2 * 60;
/// While the website refuses, for example because it does not have this route yet, someone has to
/// change something first.
const REFUSED_RETRY: i64 = 6 * 60 * 60;
/// How long an invitation waits for an answer.
const HOLD: i64 = 10 * 60;

/// When to ask next. A restart asks at once.
#[derive(Debug, Default)]
pub(super) struct Asking {
    next: i64,
    refused: bool,
}

impl Asking {
    /// Invitations wait for questions from after this time. Waiting is no use while the website
    /// refuses.
    pub(super) const fn held_since(&self, now: i64) -> i64 {
        if self.refused { now } else { now - HOLD }
    }
}

/// Handles someone without the Member role who may have joined since the bot last looked. If they
/// are linked, they are owed the role; otherwise, `new` says whether to ask the website.
pub(super) fn came(tx: &Transaction<'_>, who: &Seen, new: bool, now: i64) -> rusqlite::Result<()> {
    let id = sql(who.id);
    let linked_at: Option<i64> = tx
        .query_row(
            "SELECT linked_at FROM members WHERE discord_id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(linked_at) = linked_at else {
        if new {
            tx.execute(
                "INSERT INTO verification_questions (discord_id, had_role, since) VALUES (?1, 0, ?2)
                 ON CONFLICT (discord_id) DO UPDATE SET had_role = 0, since = ?2, found = NULL",
                [id, now],
            )?;
        }
        return Ok(());
    };
    let Some(joined_at) = who.joined_at.filter(|at| *at > linked_at) else {
        return Ok(());
    };
    // Someone who had the role since they joined lost it to an officer.
    let had_role: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM role_log WHERE discord_id = ?1 AND reason = ?2
             AND status IN ('started', 'done') AND at >= ?3)",
        params![id, ROLE_REASON, joined_at],
        |row| row.get(0),
    )?;
    if had_role {
        return Ok(());
    }
    // This time is Discord's, like the one of the next join, so the bot's clock does not matter.
    tx.execute(
        "UPDATE members SET linked_at = ?2 WHERE discord_id = ?1",
        [id, joined_at],
    )?;
    owe_role(tx, id, now)
}

/// The background job gives it. Until they have it, no invitation goes out.
fn owe_role(tx: &Transaction<'_>, id: i64, now: i64) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO verification_roles_due (discord_id, due_at) VALUES (?1, ?2)
         ON CONFLICT (discord_id) DO NOTHING",
        [id, now],
    )?;
    tx.execute(
        "UPDATE verification_people SET stage = 'seen'
         WHERE discord_id = ?1 AND stage IN ('waiting', 'invite_due', 'invite_practiced')",
        [id],
    )?;
    Ok(())
}

/// Notes people with the Member role, if the database is new.
pub(super) fn have_role(db: &mut Connection, people: &[Person], now: i64) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
    for who in people {
        tx.execute(
            "INSERT OR IGNORE INTO verification_questions (discord_id, had_role, since)
             SELECT ?1, 1, ?2
             WHERE EXISTS (SELECT 1 FROM verification_marks WHERE name = ?3)
                 AND NOT EXISTS (SELECT 1 FROM members WHERE discord_id = ?1)",
            params![sql(*who), now, LINKS_TO_READ],
        )?;
    }
    tx.commit()
}

fn unanswered(db: &mut Connection, now: i64) -> rusqlite::Result<Vec<Person>> {
    let tx = db.transaction()?;
    finish_reading_back(&tx, now)?;
    let people = tx
        .prepare(
            "SELECT discord_id FROM verification_questions WHERE found IS NULL
             ORDER BY had_role, since, discord_id LIMIT ?1",
        )?
        .query_map([BATCH], |row| row.get(0).map(person))?
        .filter_map(Result::transpose)
        .collect::<rusqlite::Result<_>>()?;
    tx.commit()?;
    Ok(people)
}

/// Stores the links. Whoever left meanwhile, or whose data was deleted, has no question any more.
fn answered(
    db: &mut Connection,
    asked: &[Person],
    links: &[Linked],
    now: i64,
) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
    for who in asked {
        let id = sql(*who);
        let had_role: Option<bool> = tx
            .query_row(
                "SELECT had_role FROM verification_questions WHERE discord_id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(had_role) = had_role else {
            continue;
        };
        let mut added = 0;
        if let Some(link) = links.iter().find(|link| link.account == *who) {
            // Not if the membership, or this person, was linked by a code meanwhile.
            added = tx.execute(
                "INSERT OR IGNORE INTO members (discord_id, membership_id, linked_at)
                 VALUES (?1, ?2, ?3)",
                params![id, link.membership, now],
            )?;
        }
        if had_role {
            tx.execute(
                "UPDATE verification_questions
                 SET found = EXISTS (SELECT 1 FROM members WHERE discord_id = ?1)
                 WHERE discord_id = ?1",
                [id],
            )?;
        } else {
            tx.execute(
                "DELETE FROM verification_questions WHERE discord_id = ?1",
                [id],
            )?;
            if added > 0 {
                owe_role(&tx, id, now)?;
            }
        }
    }
    finish_reading_back(&tx, now)?;
    tx.commit()
}

/// Leaves officers a notice once everyone with the Member role is answered.
fn finish_reading_back(tx: &Transaction<'_>, now: i64) -> rusqlite::Result<()> {
    let (open, found, others): (i64, i64, i64) = tx.query_row(
        "SELECT count(*) FILTER (WHERE found IS NULL), count(*) FILTER (WHERE found = 1),
             count(*) FILTER (WHERE found = 0)
         FROM verification_questions WHERE had_role = 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    if open > 0 || found + others == 0 || people::is_marked(tx, LINKS_TO_READ)? {
        return Ok(());
    }
    tx.execute("DELETE FROM verification_questions WHERE had_role = 1", [])?;
    notices::read_back(tx, found, others, now)
}

impl Verification {
    pub(super) async fn ask_website(
        &self,
        rounds: &mut Rounds,
        context: &Context,
    ) -> Result<(), Failure> {
        let now = context.clock.now();
        if now < rounds.asking.next {
            return Ok(());
        }
        let asked = context.store.call(move |db| unanswered(db, now)).await?;
        if asked.is_empty() {
            return Ok(());
        }
        let links = context.member_lookup.linked(&asked).await;
        let wait = match links {
            Ok(_) => 0,
            Err(SendError::Refused(_)) => REFUSED_RETRY,
            Err(_) => RETRY,
        };
        rounds.asking = Asking {
            next: now + wait,
            refused: wait == REFUSED_RETRY,
        };
        let links = links?;
        let stored = context
            .store
            .call(move |db| answered(db, &asked, &links, now));
        Ok(stored.await?)
    }
}
