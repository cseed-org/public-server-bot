//! Notices that officers must get, even if the channel is not private or Discord does not answer now.
//!
//! One about a second account is stored together with the code that caused it, and kept until Discord has it: officers must not miss one, and it names people, so it can be
//! held back for as long as others can see the officer channel.

use super::{
    Verification,
    codes::{Person, person, sql},
    people, ui,
};
use crate::{
    error::{Failure, SendError},
    features::Context,
    officer_channel::HELD_BACK,
    outbound::{NonceFor, Sent, nonce},
};
use rusqlite::{Connection, OptionalExtension as _, Transaction, params};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};

/// In `verification_marks`: a role that may have been given during a deletion, with its time in the
/// name and the time of the next try in `at`. Nobody knows any more whose role it was.
const DELETED_MEANWHILE: &str = "deleted_meanwhile:";
/// In the same table: an alert that was held back. Its name, its time and its text follow.
const HELD_ALERT: &str = "held_alert:";
/// In the same table: a start with an empty database. Its time, and how many people with the Member
/// role are linked again and how many are not, follow.
const READ_BACK: &str = "read_back:";
/// After this long, the notice gives the time.
const A_FEW_MINUTES: i64 = 5 * 60;

const PER_ROUND: usize = 5;
/// Soon enough for Discord to notice a repeat.
const RETRY: i64 = 60;
/// While Discord refuses, someone has to change a setting first.
const REFUSED_RETRY: i64 = 60 * 60;

struct Notice {
    id: i64,
    who: Person,
    other: Option<Person>,
    at: i64,
}

impl Notice {
    fn text(&self) -> String {
        let who = self.who;
        match self.other {
            Some(other) => format!(
                "<@{who}> entered the right code for a membership that is linked to <@{other}>. \
                 Nothing was changed."
            ),
            None => format!(
                "<@{who}> entered the right code for a second membership. Theirs is already \
                 linked to another one. Nothing was changed."
            ),
        }
    }
}

/// Replaces one about the same person that still waits.
pub(super) fn add(
    tx: &Transaction<'_>,
    who: Person,
    other: Option<Person>,
    now: i64,
) -> rusqlite::Result<()> {
    forget(tx, who)?;
    // The answer to this person tries at once; the background job takes over a minute later.
    tx.execute(
        "INSERT INTO verification_notices (id, discord_id, linked_id, at, due_at)
         VALUES (random(), ?1, ?2, ?3, ?4)",
        params![sql(who), other.map(sql), now, now + RETRY],
    )?;
    Ok(())
}

pub(super) fn forget(db: &Connection, who: Person) -> rusqlite::Result<()> {
    db.execute(
        "DELETE FROM verification_notices WHERE discord_id = ?1",
        [sql(who)],
    )?;
    Ok(())
}

/// Takes the next one that is due, or the one about `who`. Nobody else gets it for a minute.
fn claim(db: &mut Connection, who: Option<Person>, now: i64) -> rusqlite::Result<Option<Notice>> {
    let tx = db.transaction()?;
    let notice = tx
        .query_row(
            "SELECT id, discord_id, linked_id, at FROM verification_notices
             WHERE discord_id = ?1 OR (?1 IS NULL AND due_at <= ?2) ORDER BY due_at, at LIMIT 1",
            params![who.map(sql), now],
            |row| {
                Ok(Notice {
                    id: row.get(0)?,
                    who: person(row.get(1)?).ok_or(rusqlite::Error::InvalidQuery)?,
                    other: row.get::<_, Option<i64>>(2)?.and_then(person),
                    at: row.get(3)?,
                })
            },
        )
        .optional()?;
    if let Some(notice) = &notice {
        put_off(&tx, notice.id, now + RETRY)?;
    }
    tx.commit()?;
    Ok(notice)
}

fn put_off(db: &Connection, id: i64, until: i64) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE verification_notices SET due_at = ?2 WHERE id = ?1",
        [id, until],
    )?;
    Ok(())
}

/// Keeps an alert until the officer channel is private. A newer one of the same name replaces it.
pub(super) fn keep_alert(
    db: &mut Connection,
    name: &str,
    text: &str,
    now: i64,
) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
    let start = format!("{HELD_ALERT}{name}:");
    tx.execute(
        "DELETE FROM verification_marks WHERE name GLOB ?1 || '*'",
        [&start],
    )?;
    people::mark(&tx, &format!("{start}{now}:{text}"), 0, now)?;
    tx.commit()
}

/// Tells officers how many people the bot is linked with again after a start with an empty database.
pub(super) fn read_back(
    db: &Connection,
    found: i64,
    others: i64,
    now: i64,
) -> rusqlite::Result<()> {
    people::mark(db, &format!("{READ_BACK}{now}:{found}:{others}"), 0, now).map(drop)
}

/// The same as [`claim`] for the notices in `verification_marks`. The next try is noted before this
/// one, so that nothing is posted again and again while the database cannot save.
fn claim_mark(db: &mut Connection, now: i64) -> rusqlite::Result<Option<String>> {
    let tx = db.transaction()?;
    let mark = tx
        .query_row(
            "SELECT name FROM verification_marks
             WHERE (name GLOB ?1 || '*' OR name GLOB ?2 || '*' OR name GLOB ?3 || '*')
                 AND at <= ?4
             ORDER BY at, name LIMIT 1",
            params![DELETED_MEANWHILE, HELD_ALERT, READ_BACK, now],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    if let Some(mark) = &mark {
        put_off_mark(&tx, mark, now + RETRY)?;
    }
    tx.commit()?;
    Ok(mark)
}

fn put_off_mark(db: &Connection, mark: &str, until: i64) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE verification_marks SET at = ?2 WHERE name = ?1",
        params![mark, until],
    )?;
    Ok(())
}

impl Verification {
    /// Sends what is due, or only what is about `who`.
    pub(super) async fn tell_officers(
        &self,
        who: Option<Person>,
        context: &Context,
    ) -> Result<(), Failure> {
        for _ in 0..PER_ROUND {
            let now = context.clock.now();
            let claimed = context.store.call(move |db| claim(db, who, now)).await?;
            let Some(notice) = claimed else {
                break;
            };
            let message = ui::message(notice.text(), &[]);
            let marker = nonce(NonceFor::SecondAccount, notice.at, notice.id);
            let sent = context.outbound.officer_question(&message, marker).await;
            let id = notice.id;
            let until = match sent {
                Ok(Some(_)) => {
                    let delete = "DELETE FROM verification_notices WHERE id = ?1";
                    context
                        .store
                        .call(move |db| db.execute(delete, [id]))
                        .await?;
                    continue;
                }
                // Nothing was sent. Look again in the next round. In practice mode this is real too:
                // the code came in an email from before.
                Ok(None) | Err(HELD_BACK) => now,
                Err(SendError::Refused(_)) => now + REFUSED_RETRY,
                Err(_) => now + RETRY,
            };
            context.store.call(move |db| put_off(db, id, until)).await?;
            return match sent {
                // The officer channel logs this itself, once.
                Ok(_) | Err(HELD_BACK) => Ok(()),
                Err(error) => Err(error.into()),
            };
        }
        Ok(())
    }

    /// An officer deleted someone's data while Discord was giving them the role.
    pub(super) async fn report_deleted_meanwhile(&self, context: &Context) {
        let now = context.clock.now();
        let mark = format!("{DELETED_MEANWHILE}{now}");
        let noted = context
            .store
            .call(move |db| people::mark(db, &mark, 0, now));
        let told = match noted.await {
            Ok(_) => self.tell_marked(context).await,
            // It cannot be kept, so there is only this try.
            Err(_) => post(deleted_meanwhile(now, now), context)
                .await
                .map(drop)
                .map_err(Into::into),
        };
        if let Err(error) = told {
            tracing::error!("officers were not told to check a deleted person's role: {error}");
        }
    }

    /// Sends the notices in `verification_marks` that are due.
    pub(super) async fn tell_marked(&self, context: &Context) -> Result<(), Failure> {
        for _ in 0..PER_ROUND {
            let now = context.clock.now();
            let claimed = context.store.call(move |db| claim_mark(db, now));
            let Some(mark) = claimed.await? else {
                break;
            };
            let sent = post(marked(&mark, now), context).await;
            match sent {
                Ok(Sent::Yes) => {
                    context
                        .store
                        .call(move |db| people::unmark(db, &mark))
                        .await?;
                    continue;
                }
                // Only what happened outside practice mode is noted, so it waits for its end.
                Ok(Sent::Practice) | Err(HELD_BACK) => return Ok(()),
                Err(SendError::Refused(_)) => {
                    let until = now + REFUSED_RETRY;
                    context
                        .store
                        .call(move |db| put_off_mark(db, &mark, until))
                        .await?;
                }
                Err(_) => {}
            }
            return sent.map(drop).map_err(Into::into);
        }
        Ok(())
    }
}

async fn post((text, marker): (String, u64), context: &Context) -> Result<Sent, SendError> {
    let message = ui::message(text, &[]);
    let posted = context.outbound.officer_question(&message, marker).await?;
    Ok(posted.map_or(Sent::Practice, |_| Sent::Yes))
}

/// The text and nonce of a notice in `verification_marks`.
fn marked(mark: &str, now: i64) -> (String, u64) {
    if let Some(alert) = mark.strip_prefix(HELD_ALERT) {
        let mut parts = alert.splitn(3, ':').skip(1);
        let at = parts.next().and_then(|at| at.parse().ok()).unwrap_or(now);
        let text = format!(
            "Held back since <t:{at}:f>: {}",
            parts.next().unwrap_or_default()
        );
        // Two alerts can come in one second. The notice below has the number 0.
        let mut hasher = DefaultHasher::new();
        mark.hash(&mut hasher);
        let id = hasher.finish().cast_signed() | 1;
        return (text, nonce(NonceFor::DeletedMeanwhile, at, id));
    }
    if let Some(counts) = mark.strip_prefix(READ_BACK) {
        let mut numbers = counts.split(':').map(|number| number.parse().unwrap_or(0));
        let [at, found, others] = std::array::from_fn(|_| numbers.next().unwrap_or(0));
        return (
            read_back_text(found, others),
            nonce(NonceFor::ReadBack, at, 0),
        );
    }
    let at = mark.trim_start_matches(DELETED_MEANWHILE).parse();
    deleted_meanwhile(at.unwrap_or(now), now)
}

fn read_back_text(found: i64, others: i64) -> String {
    let found = match found {
        1 => "membership of 1 person".to_owned(),
        _ => format!("memberships of {found} people"),
    };
    let mut text = format!(
        "The bot started with an empty database. It found the {found} with the Member role again."
    );
    if others > 0 {
        let others = match others {
            1 => "1 other".to_owned(),
            _ => format!("{others} others"),
        };
        text.push_str(&format!(
            " For {others} the bot could not restore a link, for example because officers gave them \
             the role."
        ));
    }
    text
}

fn deleted_meanwhile(at: i64, now: i64) -> (String, u64) {
    let when = if now - at < A_FEW_MINUTES {
        "in the last few minutes".to_owned()
    } else {
        format!("around <t:{at}:f>")
    };
    let text = format!(
        "An officer deleted someone's data just as the bot was giving them the Member role, so \
         they may have the role now. The bot no longer knows who it was. Please check in Discord \
         the people whose data was deleted {when}."
    );
    (text, nonce(NonceFor::DeletedMeanwhile, at, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_of_one_second_have_different_nonces() {
        let nonces = [
            "deleted_meanwhile:1800000000",
            "held_alert:mail:1800000000:synthetic",
            "held_alert:role:1800000000:synthetic",
        ]
        .map(|mark| marked(mark, 1_800_000_060).1);
        assert!(nonces[0] != nonces[1] && nonces[0] != nonces[2] && nonces[1] != nonces[2]);
    }
}
