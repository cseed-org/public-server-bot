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
    outbound::{NonceFor, nonce},
};
use rusqlite::{Connection, OptionalExtension as _, Transaction, params};

/// In `verification_marks`: a role that may have been given during a deletion, with its time in the
/// name and the time of the next try in `at`. Nobody knows any more whose role it was.
const DELETED_MEANWHILE: &str = "deleted_meanwhile:";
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

/// The same for a role that may have been given during a deletion. The next try is noted before this
/// one, so that nothing is posted again and again while the database cannot save.
fn claim_mark(db: &mut Connection, now: i64) -> rusqlite::Result<Option<String>> {
    let tx = db.transaction()?;
    let mark = tx
        .query_row(
            "SELECT name FROM verification_marks
             WHERE name GLOB ?1 || '*' AND at <= ?2 ORDER BY at, name LIMIT 1",
            params![DELETED_MEANWHILE, now],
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
                Ok(_) => {
                    let delete = "DELETE FROM verification_notices WHERE id = ?1";
                    context
                        .store
                        .call(move |db| db.execute(delete, [id]))
                        .await?;
                    continue;
                }
                // Nothing was sent. Look again in the next round.
                Err(HELD_BACK) => now,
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
            Ok(_) => self.tell_deleted_meanwhile(context).await,
            // It cannot be kept, so there is only this try.
            Err(_) => post_deleted_meanwhile(now, context)
                .await
                .map_err(Into::into),
        };
        if let Err(error) = told {
            tracing::error!("officers were not told to check a deleted person's role: {error}");
        }
    }

    pub(super) async fn tell_deleted_meanwhile(&self, context: &Context) -> Result<(), Failure> {
        for _ in 0..PER_ROUND {
            let now = context.clock.now();
            let claimed = context.store.call(move |db| claim_mark(db, now));
            let Some(mark) = claimed.await? else {
                break;
            };
            let at = mark.trim_start_matches(DELETED_MEANWHILE).parse();
            let sent = post_deleted_meanwhile(at.unwrap_or(now), context).await;
            match sent {
                Ok(()) => {
                    context
                        .store
                        .call(move |db| people::unmark(db, &mark))
                        .await?;
                    continue;
                }
                Err(HELD_BACK) => return Ok(()),
                Err(SendError::Refused(_)) => {
                    let until = now + REFUSED_RETRY;
                    context
                        .store
                        .call(move |db| put_off_mark(db, &mark, until))
                        .await?;
                }
                Err(_) => {}
            }
            return sent.map_err(Into::into);
        }
        Ok(())
    }
}

async fn post_deleted_meanwhile(at: i64, context: &Context) -> Result<(), SendError> {
    let when = if context.clock.now() - at < A_FEW_MINUTES {
        "in the last few minutes".to_owned()
    } else {
        format!("around <t:{at}:f>")
    };
    let text = format!(
        "An officer deleted someone's data just as the bot was giving them the Member role, so \
         they may have the role now. The bot no longer knows who it was. Please check in Discord \
         the people whose data was deleted {when}."
    );
    let marker = nonce(NonceFor::DeletedMeanwhile, at, 0);
    let message = ui::message(text, &[]);
    context.outbound.officer_question(&message, marker).await?;
    Ok(())
}
