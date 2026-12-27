//! Tells officers about second accounts. Each notice is stored together with the code that caused
//! it, and kept until Discord has it: officers must not miss one, and it names people, so it can be
//! held back for as long as others can see the officer channel.

use super::{
    Verification,
    codes::{Person, person, sql},
    ui,
};
use crate::{
    error::{Failure, SendError},
    features::Context,
    officer_channel::HELD_BACK,
    outbound::{NonceFor, nonce},
};
use rusqlite::{Connection, OptionalExtension as _, Transaction, params};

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
}
