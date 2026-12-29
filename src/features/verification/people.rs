//! Who may be contacted, and when. Every message is recorded before it is sent, so a crash can
//! lose one but never repeat one.

use super::{
    codes::{Person, sql},
    questions,
};
use rusqlite::{Connection, OptionalExtension as _, params};
use twilight_model::{guild::Member, id::Id};

/// How long after "Remind me" the one reminder comes.
const REMINDER_DELAY: i64 = 3 * 24 * 60 * 60;
/// How long to wait before trying a message again that was not sent.
const RETRY_DELAY: i64 = 10 * 60;
const LONGEST_ROLE_DELAY: i64 = 6 * 60 * 60;

/// The mark that says when the bot first started. Nobody who joined before it is contacted.
const FIRST_START: &str = "first_start";

/// What matters about someone in the server.
#[derive(Clone, Copy, Debug)]
pub(super) struct Seen {
    pub id: Person,
    pub joined_at: Option<i64>,
    pub pending: bool,
    /// A bot, or already has the Member role.
    pub skip: bool,
    /// A person with the Member role.
    pub holder: bool,
}

impl Seen {
    pub(super) fn new(member: &Member, member_role: super::Role) -> Self {
        let has_role = member.roles.contains(&member_role);
        Self {
            id: member.user.id,
            joined_at: member.joined_at.map(|at| at.as_secs()),
            pending: member.pending,
            skip: member.user.bot || has_role,
            holder: has_role && !member.user.bot,
        }
    }
}

/// Records the first start. Later starts keep the first time.
pub(super) fn start(db: &Connection, now: i64) -> rusqlite::Result<()> {
    // Before the first start is recorded, so that a crash in between does not lose it.
    db.execute(
        "INSERT OR IGNORE INTO verification_marks (name, at) SELECT ?1, ?2
         WHERE NOT EXISTS (SELECT 1 FROM verification_marks WHERE name = ?3)",
        params![questions::LINKS_TO_READ, now, FIRST_START],
    )?;
    db.execute(
        "INSERT OR IGNORE INTO verification_marks (name, at) VALUES (?1, ?2)",
        params![FIRST_START, now],
    )?;
    // The bot stopped while sending the first two, so they may have arrived. The others were never
    // sent, because practice mode was on. It can be off now.
    db.execute_batch(
        "UPDATE verification_people SET stage = 'invited' WHERE stage = 'inviting';
         UPDATE verification_people SET stage = 'reminded' WHERE stage = 'reminding';
         UPDATE verification_people SET stage = 'invite_due' WHERE stage = 'invite_practiced';
         UPDATE verification_people SET stage = 'reminder_due' WHERE stage = 'reminder_practiced';",
    )
}

/// Records that the bot knows this person. Returns whether it is the first time.
fn meet(db: &Connection, who: Person) -> rusqlite::Result<bool> {
    let added = db.execute(
        "INSERT OR IGNORE INTO verification_met (discord_id) VALUES (?1)",
        [sql(who)],
    )?;
    Ok(added > 0)
}

/// Makes someone who was never contacted new again, because they left.
pub(super) fn forget_uncontacted(db: &Connection, who: Person) -> rusqlite::Result<()> {
    let deleted = db.execute(
        "DELETE FROM verification_people WHERE discord_id = ?1
         AND stage IN ('waiting', 'invite_due', 'invite_practiced')",
        [sql(who)],
    )?;
    if deleted > 0 {
        db.execute(
            "DELETE FROM verification_met WHERE discord_id = ?1",
            [sql(who)],
        )?;
    }
    Ok(())
}

/// Notes people who are new, and people who finished join screening. It does nothing for anyone
/// it already knows, so it is safe to repeat. `joined` says that Discord just reported a join.
pub(super) fn note(
    db: &mut Connection,
    people: &[Seen],
    joined: bool,
    now: i64,
) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
    let first_start: Option<i64> = tx
        .query_row(
            "SELECT at FROM verification_marks WHERE name = ?1",
            [FIRST_START],
            |row| row.get(0),
        )
        .optional()?;
    // Before the first start is recorded, nobody can be told apart. The regular check will.
    let Some(first_start) = first_start else {
        return Ok(());
    };
    for person in people {
        let id = sql(person.id);
        let new = person.joined_at.is_some_and(|at| at > first_start);
        let stage = match (person.skip || !new, person.pending) {
            (true, _) => "seen",
            (false, true) => "waiting",
            (false, false) => "invite_due",
        };
        if meet(&tx, person.id)? {
            tx.execute(
                "INSERT OR IGNORE INTO verification_people (discord_id, stage, due_at)
                 VALUES (?1, ?2, ?3)",
                params![id, stage, now],
            )?;
            if person.holder {
                questions::read_back(&tx, id, now)?;
            }
        } else if stage != "waiting" {
            tx.execute(
                "UPDATE verification_people SET stage = ?2, due_at = ?3
                 WHERE discord_id = ?1 AND stage = 'waiting'",
                params![id, stage, now],
            )?;
        }
        if person.holder {
            questions::has_role(&tx, person.id)?;
        } else if joined && !person.skip {
            questions::joined(&tx, person, now)?;
        }
    }
    tx.commit()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Invite,
    Reminder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Due {
    pub person: Person,
    pub kind: Kind,
}

/// Takes the message that has been due longest and records that it is being sent. Whoever the
/// website was asked about after `held_since` has to wait.
pub(super) fn claim_message(
    db: &mut Connection,
    held_since: i64,
    now: i64,
) -> rusqlite::Result<Option<Due>> {
    let tx = db.transaction()?;
    let next: Option<(i64, String)> = tx
        .query_row(
            "SELECT discord_id, stage FROM verification_people
             WHERE stage IN ('invite_due', 'reminder_due') AND due_at <= ?1
                 AND discord_id NOT IN
                     (SELECT discord_id FROM verification_questions WHERE since > ?2)
             ORDER BY due_at, discord_id LIMIT 1",
            [now, held_since],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((id, stage)) = next else {
        return Ok(None);
    };
    let (kind, sending) = if stage == "invite_due" {
        (Kind::Invite, "inviting")
    } else {
        (Kind::Reminder, "reminding")
    };
    tx.execute(
        "UPDATE verification_people SET stage = ?2 WHERE discord_id = ?1",
        params![id, sending],
    )?;
    tx.commit()?;
    Ok(Id::new_checked(id.cast_unsigned()).map(|person| Due { person, kind }))
}

/// How a claimed message ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ended {
    /// Sent, perhaps sent, or impossible to send. Either way, never try again.
    Done,
    /// Only logged, because practice mode is on. It must still be sent after practice mode.
    Practiced,
    /// Certainly not sent. Try again later.
    Postponed,
    /// The person has not finished join screening after all.
    Pending,
    /// The person has the role already.
    Unneeded,
    Left,
}

pub(super) fn end_message(
    db: &Connection,
    due: Due,
    ended: Ended,
    now: i64,
) -> rusqlite::Result<()> {
    let id = sql(due.person);
    let (sending, ready, done) = match due.kind {
        Kind::Invite => ("inviting", "invite_due", "invited"),
        Kind::Reminder => ("reminding", "reminder_due", "reminded"),
    };
    let next = match ended {
        Ended::Practiced if due.kind == Kind::Invite => "invite_practiced",
        Ended::Practiced => "reminder_practiced",
        Ended::Left if due.kind == Kind::Invite => ready,
        Ended::Done | Ended::Left => done,
        Ended::Unneeded => "seen",
        Ended::Pending if due.kind == Kind::Invite => "waiting",
        Ended::Pending | Ended::Postponed => ready,
    };
    // Someone may have pressed a button meanwhile. Then their choice stands.
    db.execute(
        "UPDATE verification_people SET stage = ?3, due_at = ?4
         WHERE discord_id = ?1 AND stage = ?2",
        params![id, sending, next, now + RETRY_DELAY],
    )?;
    if ended == Ended::Unneeded {
        questions::has_role(db, due.person)?;
    }
    if ended == Ended::Left {
        forget_uncontacted(db, due.person)?;
    }
    Ok(())
}

/// Plans the one reminder. Returns `false` if it has already been sent.
pub(super) fn remind(db: &Connection, who: Person, now: i64) -> rusqlite::Result<bool> {
    meet(db, who)?;
    db.execute(
        "INSERT INTO verification_people (discord_id, stage, due_at)
         VALUES (?1, 'reminder_due', ?2)
         ON CONFLICT (discord_id) DO UPDATE
         SET stage = 'reminder_due', due_at = excluded.due_at
         WHERE stage NOT IN ('reminder_due', 'reminding', 'reminded')",
        [sql(who), now + REMINDER_DELAY],
    )?;
    db.query_row(
        "SELECT stage = 'reminder_due' FROM verification_people WHERE discord_id = ?1",
        [sql(who)],
        |row| row.get(0),
    )
}

/// Never contact this person again.
pub(super) fn decline(db: &Connection, who: Person, now: i64) -> rusqlite::Result<()> {
    meet(db, who)?;
    db.execute(
        "INSERT INTO verification_people (discord_id, stage, due_at) VALUES (?1, 'declined', ?2)
         ON CONFLICT (discord_id) DO UPDATE SET stage = 'declined'
         WHERE stage NOT IN ('reminding', 'reminded')",
        [sql(who), now],
    )?;
    Ok(())
}

/// Takes someone who is owed the role. If this try fails or the bot stops, the next one comes
/// after a delay that grows.
pub(super) fn claim_role(db: &mut Connection, now: i64) -> rusqlite::Result<Option<Person>> {
    let tx = db.transaction()?;
    let next: Option<(i64, u32)> = tx
        .query_row(
            "SELECT discord_id, tries FROM verification_roles_due WHERE due_at <= ?1
             ORDER BY due_at LIMIT 1",
            [now],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((id, tries)) = next else {
        return Ok(None);
    };
    let delay = (60 * 4_i64.pow(tries.min(5))).min(LONGEST_ROLE_DELAY);
    tx.execute(
        "UPDATE verification_roles_due SET due_at = ?2, tries = tries + 1 WHERE discord_id = ?1",
        [id, now + delay],
    )?;
    tx.commit()?;
    Ok(Id::new_checked(id.cast_unsigned()))
}

/// Tries again now to give an owed role that had to wait, for example for join screening.
pub(super) fn role_soon(db: &Connection, who: Person, now: i64) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE verification_roles_due SET due_at = ?2
         WHERE discord_id = ?1 AND tries > 0 AND due_at > ?2",
        [sql(who), now],
    )?;
    Ok(())
}

pub(super) fn role_owed(db: &Connection, who: Person) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS (SELECT 1 FROM verification_roles_due WHERE discord_id = ?1)",
        [sql(who)],
        |row| row.get(0),
    )
}

/// Leaving the server does not end this, but an officer's deletion does.
pub(super) fn is_linked(db: &Connection, who: Person) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS (SELECT 1 FROM members WHERE discord_id = ?1)",
        [sql(who)],
        |row| row.get(0),
    )
}

pub(super) fn role_settled(db: &Connection, who: Person) -> rusqlite::Result<()> {
    db.execute(
        "DELETE FROM verification_roles_due WHERE discord_id = ?1",
        [sql(who)],
    )?;
    Ok(())
}

/// Records that something happened now, unless it already did in the last `period` seconds.
pub(super) fn mark(db: &Connection, name: &str, period: i64, now: i64) -> rusqlite::Result<bool> {
    let changed = db.execute(
        "INSERT INTO verification_marks (name, at) VALUES (?1, ?2)
         ON CONFLICT (name) DO UPDATE SET at = excluded.at WHERE at <= ?3",
        params![name, now, now - period],
    )?;
    Ok(changed > 0)
}

pub(super) fn unmark(db: &Connection, name: &str) -> rusqlite::Result<()> {
    db.execute("DELETE FROM verification_marks WHERE name = ?1", [name])?;
    Ok(())
}

pub(super) fn is_marked(db: &Connection, name: &str) -> rusqlite::Result<bool> {
    marked_since(db, name, i64::MIN)
}

pub(super) fn marked_since(db: &Connection, name: &str, since: i64) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT count(*) > 0 FROM verification_marks WHERE name = ?1 AND at > ?2",
        params![name, since],
        |row| row.get(0),
    )
}

/// Whether someone joined and had not finished join screening when last looked at.
pub(super) fn is_waiting(db: &Connection, who: Person) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT count(*) > 0 FROM verification_people
         WHERE discord_id = ?1 AND stage = 'waiting'",
        [sql(who)],
        |row| row.get(0),
    )
}
