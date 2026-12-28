//! What the feature reads from and writes to the database.

use crate::{
    error::Failure,
    store::{self, Store},
};
use rusqlite::{Connection, OptionalExtension as _, Row, Transaction, params};
use std::collections::{BTreeMap, BTreeSet};
use twilight_model::id::{
    Id,
    marker::{ChannelMarker, MessageMarker, RoleMarker, UserMarker},
};

/// A press that was never finished, because the bot stopped, blocks its request for this long.
/// Longer than the dispatcher lets a handler run.
pub const CLAIM_SECONDS: i64 = 5 * 60;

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
    pub created_at: i64,
    /// Whether the person's account is linked to a membership.
    pub linked: bool,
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
        created_at: row.get("created_at")?,
        linked: row.get("linked")?,
    })
}

/// Ends a change of requests, for [`request`] to read. Commit it in a transaction: `query_row` hides
/// it if saving fails.
const RETURNING: &str = "RETURNING *, EXISTS (SELECT 1 FROM members
    WHERE members.discord_id = roles_requests.discord_id) AS linked";

/// The highest request ID that a deletion may have removed.
const LAST_DELETED: &str = "last-deleted-request";

/// Never uses an ID again: an old message's buttons would then decide about someone else.
const INSERT: &str =
    "INSERT INTO roles_requests (id, kind, discord_id, role_id, reason, created_at)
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

/// The reviews of one role that matter for the next one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reviews {
    /// People about whom a review is open, or was answered with Keep. They are not asked about
    /// again.
    pub people: BTreeSet<Id<UserMarker>>,
    /// How many are not decided yet.
    pub open: i64,
    /// How many are open that no officer had confirmed the list for.
    pub unconfirmed: i64,
}

pub async fn reviews(store: &Store, role: Id<RoleMarker>) -> Result<Reviews, Failure> {
    let reviews = store
        .call(move |db| {
            let people = db
                .prepare(
                    "SELECT discord_id FROM roles_requests WHERE kind = 'review' AND role_id = ?1
                     AND status IN ('open', 'claimed', 'no')",
                )?
                .query_map([stored(role)], |row| id_at(row, "discord_id"))?
                .collect::<rusqlite::Result<_>>()?;
            let unconfirmed = db.query_row(
                "SELECT count(*) FROM roles_requests WHERE kind = 'review' AND role_id = ?1
                 AND status IN ('open', 'claimed') AND confirmed = 0",
                [stored(role)],
                |row| row.get(0),
            )?;
            let open = db.query_row(
                "SELECT count(*) FROM roles_requests WHERE kind = 'review' AND role_id = ?1
                 AND status IN ('open', 'claimed')",
                [stored(role)],
                |row| row.get(0),
            )?;
            Ok(Reviews {
                people,
                open,
                unconfirmed,
            })
        })
        .await?;
    Ok(reviews)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Members,
    Launchpad,
    /// Everyone in the Discord server.
    Server,
}

impl List {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Members => "members",
            Self::Launchpad => "launchpad",
            Self::Server => "server",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [Self::Members, Self::Launchpad, Self::Server]
            .into_iter()
            .find(|list| list.name() == name)
    }

    /// The name of the number that says when it was last checked.
    pub const fn checked(self) -> &'static str {
        match self {
            Self::Members => "members-checked",
            Self::Launchpad => "launchpad-checked",
            Self::Server => "server-checked",
        }
    }
}

/// How long an officer's yes to a list counts. The list may be another one later.
const CONFIRMED_SECONDS: i64 = 60 * 60;

/// What a list looks like.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shape {
    pub total: i64,
    /// A keyed hash of who would be put up for review.
    pub missing: Vec<u8>,
}

impl Shape {
    /// Whether a question about `self` is also one about `later`: exactly the same people are
    /// missing, and the list did not get shorter. People who signed up since make no difference.
    pub fn covers(&self, later: &Self) -> bool {
        later.missing == self.missing && later.total >= self.total
    }
}

/// How long the list was when it last raised no question.
pub async fn last_total(store: &Store, list: List) -> Result<Option<i64>, Failure> {
    let total = store
        .call(move |db| {
            db.query_row(
                "SELECT total FROM roles_lists WHERE name = ?1",
                [list.name()],
                |row| row.get(0),
            )
            .optional()
        })
        .await?;
    Ok(total.flatten())
}

/// Notes that the Launchpad list has people on it. If it was empty before, that no longer counts as
/// right, and the review is due at once: it closes the reviews of people who are back.
pub async fn launchpad_has_people(store: &Store) -> Result<(), Failure> {
    let list = List::Launchpad;
    store
        .call(move |db| {
            let transaction = db.transaction()?;
            let was_empty = transaction.execute(
                "UPDATE roles_lists SET total = NULL WHERE name = ?1 AND total = 0",
                [list.name()],
            )?;
            if was_empty == 1 {
                transaction.execute("DELETE FROM roles_state WHERE name = ?1", [list.checked()])?;
            }
            transaction.commit()
        })
        .await?;
    Ok(())
}

/// Asks officers whether a list that looks wrong is right. Returns the question's number, or
/// `None` if an officer has just said yes to exactly this. A new number is random, so that an old
/// button does not fit a question of another database.
pub async fn question_list(
    store: &Store,
    list: List,
    shape: Shape,
    now: i64,
) -> Result<Option<i64>, Failure> {
    let question = store
        .call(move |db| {
            let transaction = db.transaction()?;
            transaction.execute(
                "INSERT OR IGNORE INTO roles_lists (name) VALUES (?1)",
                [list.name()],
            )?;
            let (question, asked, confirmed_at) = transaction.query_row(
                "SELECT question, asked_total, asked_missing, confirmed_at FROM roles_lists
                 WHERE name = ?1",
                [list.name()],
                |row| {
                    let asked = match row.get(1)? {
                        Some(total) => Some(Shape {
                            total,
                            missing: row.get(2)?,
                        }),
                        None => None,
                    };
                    Ok((row.get::<_, i64>(0)?, asked, row.get::<_, Option<i64>>(3)?))
                },
            )?;
            if asked.is_some_and(|asked| asked.covers(&shape)) {
                match confirmed_at {
                    None => return Ok(Some(question)),
                    Some(at) if now - at < CONFIRMED_SECONDS => return Ok(None),
                    Some(_) => {}
                }
            }
            let question = transaction.query_row(
                "UPDATE roles_lists SET question = random() & 0x7FFFFFFFFFFFFFFF, asked_total = ?2,
                 asked_missing = ?3, confirmed_at = NULL WHERE name = ?1 RETURNING question",
                params![list.name(), shape.total, shape.missing],
                |row| row.get(0),
            )?;
            transaction.commit()?;
            Ok(Some(question))
        })
        .await?;
    Ok(question)
}

/// Whether an officer's yes to this list is waiting to be used.
pub async fn is_confirmed(store: &Store, list: List, now: i64) -> Result<bool, Failure> {
    let confirmed = store
        .call(move |db| {
            db.query_row(
                "SELECT EXISTS (SELECT 1 FROM roles_lists WHERE name = ?1 AND confirmed_at > ?2)",
                params![list.name(), now - CONFIRMED_SECONDS],
                |row| row.get(0),
            )
        })
        .await?;
    Ok(confirmed)
}

/// Notes an officer's yes to the newest question about a list, and lets the bot check it again at
/// once. Returns `false` if the question is an older one.
pub async fn confirm_list(
    store: &Store,
    list: List,
    question: i64,
    now: i64,
) -> Result<bool, Failure> {
    let confirmed = store
        .call(move |db| {
            let transaction = db.transaction()?;
            let confirmed = transaction.execute(
                "UPDATE roles_lists SET confirmed_at = ?3 WHERE name = ?1 AND question = ?2
                 AND asked_total IS NOT NULL AND confirmed_at IS NULL",
                params![list.name(), question, now],
            )?;
            transaction.execute("DELETE FROM roles_state WHERE name = ?1", [list.checked()])?;
            transaction.commit()?;
            Ok(confirmed == 1)
        })
        .await?;
    Ok(confirmed)
}

/// Someone who has a role but is not on its list any more.
#[derive(Clone, Copy, Debug)]
pub struct Gone {
    pub person: Id<UserMarker>,
    pub role: Id<RoleMarker>,
    pub reason: &'static str,
}

/// Takes a list as right: asks officers about each of these people, and closes any question about
/// the list itself. `confirmed` holds the list's roles if an officer said that it is right.
pub async fn accept_list(
    store: &Store,
    list: List,
    total: i64,
    gone: Vec<Gone>,
    confirmed: Vec<Id<RoleMarker>>,
    now: i64,
) -> Result<(), Failure> {
    store
        .call(move |db| {
            let transaction = db.transaction()?;
            for Gone {
                person,
                role,
                reason,
            } in gone
            {
                transaction.execute(
                    INSERT,
                    params!["review", stored(person), stored(role), reason, now],
                )?;
            }
            for role in confirmed {
                transaction.execute(
                    "UPDATE roles_requests SET confirmed = 1
                     WHERE kind = 'review' AND role_id = ?1 AND status IN ('open', 'claimed')",
                    [stored(role)],
                )?;
            }
            transaction.execute(
                "INSERT INTO roles_lists (name, total) VALUES (?1, ?2)
                 ON CONFLICT (name) DO UPDATE SET total = excluded.total, asked_total = NULL,
                 asked_missing = NULL, confirmed_at = NULL",
                params![list.name(), total],
            )?;
            transaction.commit()
        })
        .await?;
    Ok(())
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

/// What an officer's press on a request comes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Press {
    /// This officer decides it now.
    Claimed(Request),
    /// It is undecided, but the bot did not record the pressed message as the one about it. The
    /// message may be from before the database was replaced, and about someone else.
    UnknownMessage,
    /// Someone else decides or decided it, or it is gone.
    Settled,
}

/// Takes a request for one officer. Only one of several presses at the same time gets it.
pub async fn claim(
    store: &Store,
    id: i64,
    message: Option<Id<MessageMarker>>,
    officer: Id<UserMarker>,
    now: i64,
) -> Result<Press, Failure> {
    let press = store
        .call(move |db| {
            let transaction = db.transaction()?;
            let shown: Option<Option<i64>> = transaction
                .query_row(
                    "SELECT message_id FROM roles_requests WHERE id = ?1
                     AND (status = 'open' OR (status = 'claimed' AND decided_at <= ?2))",
                    [id, now - CLAIM_SECONDS],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(shown) = shown else {
                return Ok(Press::Settled);
            };
            if shown.is_none() || shown != message.map(stored) {
                return Ok(Press::UnknownMessage);
            }
            let claimed = transaction.query_row(
                &format!(
                    "UPDATE roles_requests SET status = 'claimed', officer_id = ?2, decided_at = ?3
                     WHERE id = ?1 {RETURNING}"
                ),
                params![id, stored(officer), now],
                request,
            )?;
            transaction.commit()?;
            Ok(Press::Claimed(claimed))
        })
        .await?;
    Ok(press)
}

/// Records the officer's decision. Returns `false` if the request was deleted meanwhile.
pub async fn finish(store: &Store, id: i64, decision: Decision, now: i64) -> Result<bool, Failure> {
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

/// Whether an officer's decision is still being carried out, and the person was not deleted.
pub fn is_claimed(db: &Connection, id: i64) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS (SELECT 1 FROM roles_requests WHERE id = ?1 AND status = 'claimed')",
        [id],
        |row| row.get(0),
    )
}

/// Whether the request is still stored. If not, the person's data was deleted.
pub async fn exists(store: &Store, id: i64) -> Result<bool, Failure> {
    let exists = store
        .call(move |db| {
            db.query_row(
                "SELECT EXISTS (SELECT 1 FROM roles_requests WHERE id = ?1)",
                [id],
                |row| row.get(0),
            )
        })
        .await?;
    Ok(exists)
}

/// The next request to show to officers, and the tries before this one.
#[derive(Debug)]
pub struct Next {
    pub request: Request,
    tries: i64,
    tried_at: Option<i64>,
}

/// Takes the next request to show to officers, and notes the try. Two callers never get the same
/// one. After a try that failed, it waits a minute, then ten, then an hour each time: the first of
/// these is short enough for Discord to notice a repeat.
pub async fn next_unposted(store: &Store, now: i64) -> Result<Option<Next>, Failure> {
    let next = store
        .call(move |db| {
            let transaction = db.transaction()?;
            let found: Option<(i64, i64, Option<i64>)> = transaction
                .query_row(
                    "SELECT id, tries, tried_at FROM roles_requests
                     WHERE status = 'open' AND posted_at IS NULL AND (tried_at IS NULL OR ?1 >=
                         tried_at + CASE tries WHEN 1 THEN 60 WHEN 2 THEN 600 ELSE 3600 END)
                     ORDER BY id LIMIT 1",
                    [now],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((id, tries, tried_at)) = found else {
                return Ok(None);
            };
            let request = transaction.query_row(
                &format!(
                    "UPDATE roles_requests SET tries = tries + 1, tried_at = ?2 WHERE id = ?1
                     {RETURNING}"
                ),
                [id, now],
                request,
            )?;
            transaction.commit()?;
            Ok(Some(Next {
                request,
                tries,
                tried_at,
            }))
        })
        .await?;
    Ok(next)
}

/// Undoes the note of this try, because nothing was sent. Earlier tries stay noted: Discord may
/// have posted one of them.
pub async fn not_tried(store: &Store, next: &Next) -> Result<(), Failure> {
    let (id, tries, tried_at) = (next.request.id, next.tries, next.tried_at);
    store
        .call(move |db| {
            db.execute(
                "UPDATE roles_requests SET tries = ?2, tried_at = ?3 WHERE id = ?1",
                params![id, tries, tried_at],
            )
        })
        .await?;
    Ok(())
}

/// A message to officers about a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Posted {
    pub message: Id<MessageMarker>,
    pub channel: Id<ChannelMarker>,
    pub request: i64,
}

pub async fn mark_posted(store: &Store, posted: Posted, now: i64) -> Result<(), Failure> {
    store
        .call(move |db| {
            let transaction = db.transaction()?;
            let (message, channel) = (stored(posted.message), stored(posted.channel));
            let marked = transaction.execute(
                "UPDATE roles_requests SET posted_at = ?2, message_id = ?3, channel_id = ?4
                 WHERE id = ?1",
                params![posted.request, now, message, channel],
            )?;
            if marked == 0 {
                // The person's data was deleted while the message was on its way.
                transaction.execute(
                    "INSERT INTO roles_redactions (message_id, channel_id, request_id)
                     VALUES (?1, ?2, ?3)",
                    params![message, channel, posted.request],
                )?;
            }
            transaction.commit()
        })
        .await?;
    Ok(())
}

/// Messages that still name a person whose data was deleted.
pub async fn redactions(store: &Store) -> Result<Vec<Posted>, Failure> {
    let messages = store
        .call(|db| {
            db.prepare("SELECT * FROM roles_redactions ORDER BY message_id")?
                .query_map([], |row| {
                    Ok(Posted {
                        message: id_at(row, "message_id")?,
                        channel: id_at(row, "channel_id")?,
                        request: row.get("request_id")?,
                    })
                })?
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

const SET_NUMBER: &str = "INSERT OR REPLACE INTO roles_state (name, value) VALUES (?1, ?2)";

pub async fn set_numbers(store: &Store, numbers: Vec<(&'static str, i64)>) -> Result<(), Failure> {
    store
        .call(move |db| {
            let transaction = db.transaction()?;
            for (name, value) in numbers {
                transaction.execute(SET_NUMBER, params![name, value])?;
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

/// The membership that this person proved they own.
pub async fn membership(store: &Store, person: Id<UserMarker>) -> Result<Option<String>, Failure> {
    let id = store
        .call(move |db| {
            db.query_row(
                "SELECT membership_id FROM members WHERE discord_id = ?1",
                [stored(person)],
                |row| row.get(0),
            )
            .optional()
        })
        .await?;
    Ok(id)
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

/// How far `role_log` was shown to officers.
const LOG_SHOWN: &str = "role-log-shown";
/// How far the message goes that was last tried, and when it was first tried.
const LOG_TRIED: &str = "role-log-tried";
const LOG_TRIED_AT: &str = "role-log-tried-at";
const LAST_TRY: &str = "last-try";
/// Role changes in one message, which can hold 2000 characters.
pub const LOG_LINES: i64 = 12;
/// A role change that is still not finished after this long never will be.
pub const CHANGE_SECONDS: i64 = 3 * 60;

/// Role changes for one message to officers, oldest first.
#[derive(Debug)]
pub struct RoleLog {
    pub entries: Vec<LogEntry>,
    /// The same for every try at this message, and never the same for another one.
    pub first_try: i64,
}

/// The role changes to show next, and a note of how far they go, in one transaction. A repeated try
/// is noted too: see [`note_try`]. What practice mode only noted is left out: nothing happened.
pub async fn next_role_log(store: &Store, now: i64) -> Result<Option<RoleLog>, Failure> {
    let next = store
        .call(move |db| {
            let transaction = db.transaction()?;
            let number = |name: &str| {
                let value = "SELECT coalesce(max(value), 0) FROM roles_state WHERE name = ?1";
                transaction.query_row(value, [name], |row| row.get::<_, i64>(0))
            };
            let tried = number(LOG_TRIED)?;
            let tried_at = number(LOG_TRIED_AT)?;
            let mut entries = transaction
                .prepare(
                    "SELECT * FROM role_log WHERE id > ?1 AND status != 'practice'
                     ORDER BY id LIMIT ?2",
                )?
                .query_map([number(LOG_SHOWN)?, LOG_LINES], log_entry)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            // Wait for one that is still being made, so that its result can be shown.
            let running = entries
                .iter()
                .position(|entry| entry.status == "started" && now - entry.at < CHANGE_SECONDS);
            entries.truncate(running.unwrap_or(entries.len()));
            // Discord may already have the message that was last tried. Try exactly that one
            // again: with more in it, it would either come twice or, taken for the old one, lose
            // the rest.
            let again = entries.iter().filter(|entry| entry.id <= tried).count();
            if again > 0 {
                entries.truncate(again);
                transaction.execute(SET_NUMBER, params![LAST_TRY, now])?;
                transaction.commit()?;
                return Ok(Some(RoleLog {
                    entries,
                    first_try: tried_at,
                }));
            }
            let Some(last) = entries.last() else {
                return Ok(None);
            };
            let first_try = now.max(tried_at + 1);
            for (name, value) in [(LOG_TRIED, last.id), (LOG_TRIED_AT, first_try)] {
                transaction.execute(SET_NUMBER, params![name, value])?;
            }
            transaction.commit()?;
            Ok(Some(RoleLog { entries, first_try }))
        })
        .await?;
    Ok(next)
}

/// Call this before a message that is posted again until the database notes that it was. If this
/// cannot be saved, that could not be either, and the message would come again and again.
pub async fn note_try(store: &Store, now: i64) -> Result<(), Failure> {
    set_numbers(store, vec![(LAST_TRY, now)]).await
}

/// Discord has the message from [`next_role_log`]. Its place is read again here, because
/// [`forget`] keeps it right.
pub async fn role_log_shown(store: &Store) -> Result<(), Failure> {
    store
        .call(|db| {
            db.execute(
                "INSERT OR REPLACE INTO roles_state (name, value)
                 SELECT ?1, value FROM roles_state WHERE name = ?2",
                [LOG_SHOWN, LOG_TRIED],
            )
        })
        .await?;
    Ok(())
}

fn log_entry(row: &Row<'_>) -> rusqlite::Result<LogEntry> {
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

/// Requests about a person that Discord may have shown more often than it confirmed.
const UNSURE: &str = "SELECT id FROM roles_requests WHERE discord_id = ?1
    AND tries > (message_id IS NOT NULL) ORDER BY id";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Forgotten {
    pub rows: usize,
    /// Requests that Discord may have shown more often than it confirmed. The bot does not know
    /// where those messages are.
    pub unsure: Vec<i64>,
    /// Whether messages about other people's requests can name this person as the officer who
    /// decided.
    pub decided: bool,
    /// Whether a bare marker says that the bot has met this person. Without it they would look
    /// new, and be invited to verify again.
    pub marker: bool,
}

/// Deletes every row about a person, in the base tables and every feature's: each table that is
/// about a person calls their Discord ID `discord_id`. A table whose name ends in `_met` holds only
/// the IDs of people the bot has met, and is kept. If the file is damaged, it deletes nothing: rows
/// that an index lacks would stay without an error.
pub async fn forget(store: &Store, person: Id<UserMarker>) -> Result<Forgotten, Failure> {
    let intact = |db: &Connection| store::check_intact(db, true).map(|()| true);
    let forgotten = forget_if(store, person, intact).await?;
    Ok(forgotten.unwrap_or_default())
}

/// The same, but only if `condition` holds at that moment. Check first whether the file is intact,
/// as [`forget`] does.
pub async fn forget_if(
    store: &Store,
    person: Id<UserMarker>,
    condition: impl FnOnce(&Connection) -> rusqlite::Result<bool> + Send + 'static,
) -> Result<Option<Forgotten>, Failure> {
    let forgotten = store
        .call(move |db| {
            let transaction = db.transaction()?;
            if !condition(&transaction)? {
                return Ok(None);
            }
            // Tables may refer to each other, so check that only at the end.
            transaction.pragma_update(None, "defer_foreign_keys", true)?;
            let forgotten = delete_person(&transaction, stored(person))?;
            transaction.commit()?;
            Ok(Some(forgotten))
        })
        .await?;
    if forgotten.is_some() {
        clear_log(store).await;
    }
    Ok(forgotten)
}

/// Clears the write-ahead log, where deleted rows otherwise stay readable for a while. While a
/// backup runs this does nothing, without an error, and the log is cleared later.
pub async fn clear_log(store: &Store) {
    let cleared = store
        .call(|db| db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())))
        .await;
    if let Err(error) = cleared {
        tracing::error!("deleted data may stay in the database's log for longer: {error}");
    }
}

fn delete_person(transaction: &Transaction<'_>, person: i64) -> rusqlite::Result<Forgotten> {
    transaction.execute(
        "INSERT OR IGNORE INTO roles_redactions (message_id, channel_id, request_id)
         SELECT message_id, channel_id, id FROM roles_requests
         WHERE discord_id = ?1 AND message_id IS NOT NULL",
        [person],
    )?;
    transaction.execute(
        "INSERT INTO roles_state (name, value) SELECT ?1, coalesce(max(id), 0) FROM roles_requests
         WHERE true ON CONFLICT (name) DO UPDATE SET value = max(value, excluded.value)",
        [LAST_DELETED],
    )?;
    let mut forgotten = Forgotten {
        unsure: transaction
            .prepare(UNSURE)?
            .query_map([person], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?,
        ..Forgotten::default()
    };
    // Kept until officers were told, which can fail or be cut short.
    for request in &forgotten.unsure {
        let note = "INSERT OR IGNORE INTO roles_left_unsure (request_id) VALUES (?1)";
        transaction.execute(note, [request])?;
    }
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
    let decided = transaction.execute(
        "UPDATE roles_requests SET officer_id = NULL WHERE officer_id = ?1",
        [person],
    )?;
    forgotten.decided = decided > 0;
    // Ids of deleted rows at the end of role_log are used again: they must count as neither
    // shown nor tried.
    transaction.execute(
        "UPDATE roles_state SET value = min(value, (SELECT coalesce(max(id), 0) FROM role_log))
         WHERE name IN (?1, ?2)",
        [LOG_SHOWN, LOG_TRIED],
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
