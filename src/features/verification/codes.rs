//! Requests for a code and tries at entering one: the limits, and what the database keeps.
//!
//! Nothing here depends on whether an address belongs to a member until a code is right, so
//! nothing a person sees can depend on it either.

use super::{
    keys::{Binding, Keys},
    people,
};
use rusqlite::{Connection, OptionalExtension as _, Transaction, params};
use twilight_model::id::{Id, marker::UserMarker};

const DAY: i64 = 24 * 60 * 60;

/// What the role log says about roles that this feature gave.
pub(super) const ROLE_REASON: &str = "verified by email";

/// How long limits remember an address.
pub(super) const MONTH: i64 = 30 * DAY;

const CODE_LIFE: i64 = 10 * 60;
const CODE_TRIES: i64 = 5;
/// The least time between two requests.
const COOLDOWN: i64 = 60;
const PERSON_PER_DAY: i64 = 3;
const ADDRESS_PER_DAY: i64 = 3;
const ADDRESS_PER_MONTH: i64 = 6;
/// How many of those one person can use up. Otherwise one person could keep the owner of an
/// address from verifying.
const ADDRESS_PER_MONTH_EACH: i64 = 2;
/// Wrong codes before only an officer can help, for a person and for an address.
const FAILURES: i64 = 20;
/// How many of an address's wrong codes count for each person, for the same reason as above.
const FAILURES_EACH: i64 = FAILURES / 3;
/// Emails a day. Resend's free 100 are shared with the website's sign-up.
pub(super) const MAILS_PER_DAY: i64 = 40;
/// How many of those Discord accounts younger than 30 days can use up. It is different each day,
/// because only members' addresses count: someone who knew the limit could fill up all but one,
/// and then see whether an address uses up the last.
const LEAST_MAILS_FOR_NEW_ACCOUNTS: i64 = 15;
const MOST_MAILS_FOR_NEW_ACCOUNTS: i64 = MAILS_PER_DAY / 2;
/// How long nobody can ask for a code after the mail service refused an email.
const MAIL_OUTAGE: i64 = 5 * 60;
const MAIL_REFUSED: &str = "mail_refused";
/// How long someone who presses again after verifying is told that they are done.
const JUST_GIVEN: i64 = 10 * 60;
/// Wrong codes in a day, from everyone, that officers should know about.
pub(super) const FAILURES_ALERT: i64 = 50;

pub(super) type Person = Id<UserMarker>;

pub(super) fn mails_for_new_accounts(keys: &Keys, now: i64) -> i64 {
    let choices = MOST_MAILS_FOR_NEW_ACCOUNTS - LEAST_MAILS_FOR_NEW_ACCOUNTS + 1;
    LEAST_MAILS_FOR_NEW_ACCOUNTS + i64::from(keys.number_of_day(now / DAY)) % choices
}

pub(super) const fn sql(person: Person) -> i64 {
    person.get().cast_signed()
}

fn person(value: i64) -> Option<Person> {
    Id::new_checked(value.cast_unsigned())
}

pub(super) struct Request {
    pub id: String,
    pub person: Person,
    pub address_hash: Vec<u8>,
    pub code_hash: Vec<u8>,
}

/// Why no code will be sent. The previous code, if any, still works.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    Cooldown,
    PersonLimit,
    AddressLimit {
        /// Several people used it up, so it may be an attack.
        shared: bool,
    },
    Locked,
    Capacity,
}

fn count(db: &Connection, sql: &str, values: impl rusqlite::Params) -> rusqlite::Result<i64> {
    db.query_row(sql, values, |row| row.get(0))
}

fn mailed(db: &Connection, now: i64) -> rusqlite::Result<i64> {
    let sql = "SELECT count(*) FROM verification_requests WHERE mailed = 1 AND at > ?1";
    count(db, sql, [now - DAY])
}

fn locked(db: &Connection, person: Person, address_hash: &[u8]) -> rusqlite::Result<(bool, bool)> {
    let person = count(
        db,
        "SELECT count(*) FROM verification_failures WHERE discord_id = ?1 AND cleared = 0",
        [sql(person)],
    )?;
    let address = count(
        db,
        "SELECT coalesce(sum(min(wrong, ?2)), 0) FROM (
             SELECT count(*) AS wrong FROM verification_failures
             WHERE address_hash = ?1 GROUP BY discord_id
         )",
        params![address_hash, FAILURES_EACH],
    )?;
    Ok((person >= FAILURES, address >= FAILURES))
}

/// Records a request, unless a limit refuses it.
pub(super) fn begin(
    db: &mut Connection,
    request: &Request,
    mail_limit: i64,
    now: i64,
) -> rusqlite::Result<Result<(), Refusal>> {
    let tx = db.transaction()?;
    if let Some(refusal) = refusal(&tx, request, mail_limit, now)? {
        return Ok(Err(refusal));
    }
    tx.execute(
        "INSERT INTO verification_requests (id, at, discord_id, address_hash)
         VALUES (?1, ?2, ?3, ?4)",
        params![request.id, now, sql(request.person), request.address_hash],
    )?;
    tx.execute(
        "INSERT INTO verification_codes (id, discord_id, address_hash, code_hash, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            request.id,
            sql(request.person),
            request.address_hash,
            request.code_hash,
            now + CODE_LIFE
        ],
    )?;
    tx.commit()?;
    Ok(Ok(()))
}

fn refusal(
    tx: &Transaction<'_>,
    request: &Request,
    mail_limit: i64,
    now: i64,
) -> rusqlite::Result<Option<Refusal>> {
    let (person_locked, address_locked) = locked(tx, request.person, &request.address_hash)?;
    let by_person = "SELECT count(*) FROM verification_requests WHERE discord_id = ?1 AND at > ?2";
    let by_address =
        "SELECT count(*) FROM verification_requests WHERE address_hash = ?1 AND at > ?2";
    let by_both = "SELECT count(*) FROM verification_requests
         WHERE address_hash = ?1 AND at > ?2 AND discord_id = ?3";
    let person = sql(request.person);
    let address = &request.address_hash;
    let refusal = if person_locked {
        Refusal::Locked
    } else if count(tx, by_person, [person, now - COOLDOWN])? > 0 {
        Refusal::Cooldown
    } else if count(tx, by_person, [person, now - DAY])? >= PERSON_PER_DAY {
        Refusal::PersonLimit
    } else if count(tx, by_both, params![address, now - MONTH, person])? >= ADDRESS_PER_MONTH_EACH {
        Refusal::AddressLimit { shared: false }
    } else if address_locked
        || count(tx, by_address, params![address, now - DAY])? >= ADDRESS_PER_DAY
        || count(tx, by_address, params![address, now - MONTH])? >= ADDRESS_PER_MONTH
    {
        Refusal::AddressLimit { shared: true }
    } else if mailed(tx, now)? >= mail_limit {
        Refusal::Capacity
    } else {
        return Ok(None);
    };
    Ok(Some(refusal))
}

/// What to do once the lookup has ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mailing {
    /// Send the code. This is the day's email with this number.
    Send(i64),
    /// The address belongs to nobody, or the person left or asked again meanwhile.
    Nothing,
    /// Others used up the day's emails during the lookup. The previous code still works.
    Full,
}

/// Puts the new code in place of the person's previous one. An unknown address goes through the
/// same steps with `membership` as `None`.
pub(super) fn ready(
    db: &mut Connection,
    request: &str,
    membership: Option<&str>,
    mail_limit: i64,
    now: i64,
) -> rusqlite::Result<Mailing> {
    let tx = db.transaction()?;
    let mailed = mailed(&tx, now)?;
    if mailed >= mail_limit {
        // The same for every address. A code that is not sent must never work.
        let deleted = tx.execute("DELETE FROM verification_codes WHERE id = ?1", [request])?;
        tx.commit()?;
        return Ok(if deleted == 0 {
            Mailing::Nothing
        } else {
            Mailing::Full
        });
    }
    let updated = tx.execute(
        "UPDATE verification_codes SET ready = 1, membership_id = ?2, expires_at = ?3
         WHERE id = ?1",
        params![request, membership, now + CODE_LIFE],
    )?;
    tx.execute(
        "DELETE FROM verification_codes WHERE id <> ?1
         AND discord_id = (SELECT discord_id FROM verification_codes WHERE id = ?1)",
        [request],
    )?;
    let mailing = if updated == 0 {
        Mailing::Nothing
    } else if membership.is_some() {
        tx.execute(
            "UPDATE verification_requests SET mailed = 1 WHERE id = ?1",
            [request],
        )?;
        Mailing::Send(mailed + 1)
    } else {
        Mailing::Nothing
    };
    tx.commit()?;
    Ok(mailing)
}

/// Takes back that an email was sent. The request still counts for the person and the address:
/// taking that back would show that the address belongs to a member.
pub(super) fn not_mailed(db: &Connection, request: &str) -> rusqlite::Result<()> {
    let sql = "UPDATE verification_requests SET mailed = 0 WHERE id = ?1";
    db.execute(sql, [request]).map(drop)
}

/// Records that the mail service refuses emails.
pub(super) fn mail_refused(db: &Connection, now: i64) -> rusqlite::Result<()> {
    people::mark(db, MAIL_REFUSED, 0, now).map(drop)
}

/// Whether the mail service refused an email a short while ago.
pub(super) fn mail_is_out(db: &Connection, now: i64) -> rusqlite::Result<bool> {
    people::marked_since(db, MAIL_REFUSED, now - MAIL_OUTAGE)
}

/// Forgets requests whose lookup had not ended when the bot stopped, so that they count towards
/// no limit.
pub(super) fn forget_unfinished(db: &mut Connection) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
    tx.execute(
        "DELETE FROM verification_requests
         WHERE id IN (SELECT id FROM verification_codes WHERE ready = 0)",
        [],
    )?;
    tx.execute("DELETE FROM verification_codes WHERE ready = 0", [])?;
    tx.commit()
}

/// Forgets a request that the lookup could not answer, so that it counts towards no limit.
pub(super) fn cancel(db: &mut Connection, request: &str) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
    tx.execute("DELETE FROM verification_codes WHERE id = ?1", [request])?;
    tx.execute("DELETE FROM verification_requests WHERE id = ?1", [request])?;
    tx.commit()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Entry {
    /// There is no code, or it expired.
    NoCode,
    /// There is no code because this person just used it.
    AlreadyLinked,
    Wrong {
        left: i64,
    },
    OutOfTries,
    Locked {
        /// It is the address that is locked, so several people tried.
        shared: bool,
    },
    /// Linked, and the role is due.
    Linked,
    /// The code was right, but this person or the membership is already linked elsewhere.
    OtherAccount(Option<Person>),
}

/// One try. It is counted before the code is compared, and a right code is used up, both in the
/// transaction that read it: two clicks at once cannot both succeed.
pub(super) fn enter(
    db: &mut Connection,
    keys: &Keys,
    who: Person,
    code: &str,
    now: i64,
) -> rusqlite::Result<Entry> {
    let tx = db.transaction()?;
    let waiting = tx
        .query_row(
            "SELECT id, address_hash, code_hash, membership_id, tries FROM verification_codes
             WHERE discord_id = ?1 AND ready = 1 AND expires_at > ?2",
            [sql(who), now],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((request, address_hash, code_hash, membership, tries)) = waiting else {
        // Being linked is not enough: someone who left and came back needs the role again.
        let verified = "SELECT (SELECT count(*) FROM verification_roles_due WHERE discord_id = ?1)
             + (SELECT count(*) FROM role_log WHERE discord_id = ?1 AND reason = ?2
                AND status = 'done' AND at > ?3)";
        let values = params![sql(who), ROLE_REASON, now - JUST_GIVEN];
        return Ok(if count(&tx, verified, values)? > 0 {
            Entry::AlreadyLinked
        } else {
            Entry::NoCode
        });
    };
    let (person_locked, address_locked) = locked(&tx, who, &address_hash)?;
    if person_locked || address_locked {
        return Ok(Entry::Locked {
            shared: !person_locked,
        });
    }
    let left = CODE_TRIES - tries - 1;
    tx.execute(
        "UPDATE verification_codes SET tries = tries + 1 WHERE id = ?1",
        [&request],
    )?;
    let binding = Binding {
        request: &request,
        person: who,
        address_hash: &address_hash,
    };
    let right = keys.matches(&binding, code, &code_hash);
    // Nobody was sent the code of an unknown address, so guessing it is as wrong as any other.
    let entry = if let (true, Some(membership)) = (right, membership) {
        tx.execute("DELETE FROM verification_codes WHERE id = ?1", [&request])?;
        link(&tx, who, &membership, &address_hash, now)?
    } else {
        tx.execute(
            "INSERT INTO verification_failures (at, discord_id, address_hash)
             VALUES (?1, ?2, ?3)",
            params![now, sql(who), address_hash],
        )?;
        if left > 0 {
            Entry::Wrong { left }
        } else {
            tx.execute("DELETE FROM verification_codes WHERE id = ?1", [&request])?;
            Entry::OutOfTries
        }
    };
    tx.commit()?;
    Ok(entry)
}

/// Links the account and records that it is owed the role, so that a restart cannot lose it.
fn link(
    tx: &Transaction<'_>,
    who: Person,
    membership: &str,
    address_hash: &[u8],
    now: i64,
) -> rusqlite::Result<Entry> {
    let owner: Option<i64> = tx
        .query_row(
            "SELECT discord_id FROM members WHERE membership_id = ?1",
            [membership],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(owner) = owner.filter(|owner| *owner != sql(who)) {
        tx.execute(
            "INSERT INTO verification_second_accounts (discord_id, at) VALUES (?1, ?2)
             ON CONFLICT (discord_id) DO UPDATE SET at = excluded.at",
            [sql(who), now],
        )?;
        return Ok(Entry::OtherAccount(person(owner)));
    }
    if owner.is_none() {
        let added = tx.execute(
            "INSERT INTO members (discord_id, membership_id, linked_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (discord_id) DO NOTHING",
            params![sql(who), membership, now],
        )?;
        if added == 0 {
            return Ok(Entry::OtherAccount(None));
        }
        // Only now, and only this address and this person. Otherwise a member could guess at
        // someone else's address, clear the count with their own, and go on.
        tx.execute(
            "UPDATE verification_failures SET cleared = 1 WHERE discord_id = ?1",
            [sql(who)],
        )?;
        tx.execute(
            "UPDATE verification_failures SET address_hash = NULL WHERE address_hash = ?1",
            [address_hash],
        )?;
    }
    tx.execute(
        "DELETE FROM verification_second_accounts WHERE discord_id = ?1",
        [sql(who)],
    )?;
    // The answer to this person tries at once; the background job takes over a minute later.
    tx.execute(
        "INSERT INTO verification_roles_due (discord_id, due_at) VALUES (?1, ?2)
         ON CONFLICT (discord_id) DO UPDATE SET due_at = excluded.due_at, tries = 0",
        [sql(who), now + 60],
    )?;
    Ok(Entry::Linked)
}

pub(super) fn failures_today(db: &Connection, now: i64) -> rusqlite::Result<i64> {
    let sql = "SELECT count(*) FROM verification_failures WHERE at > ?1";
    count(db, sql, [now - DAY])
}

/// Deletes what is no longer needed. Address hashes and second accounts go after 30 days.
pub(super) fn clean_up(db: &mut Connection, now: i64) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
    tx.execute(
        "DELETE FROM verification_codes WHERE expires_at <= ?1",
        [now],
    )?;
    tx.execute(
        "DELETE FROM verification_requests WHERE at <= ?1",
        [now - MONTH],
    )?;
    tx.execute(
        "DELETE FROM verification_second_accounts WHERE at <= ?1",
        [now - MONTH],
    )?;
    tx.execute(
        "UPDATE verification_failures SET address_hash = NULL WHERE at <= ?1",
        [now - MONTH],
    )?;
    // They count for nobody any more, except for the officers' alert about a day's wrong codes.
    tx.execute(
        "DELETE FROM verification_failures
         WHERE cleared = 1 AND address_hash IS NULL AND at <= ?1",
        [now - DAY],
    )?;
    tx.commit()
}

/// Ends what someone who left the server had started.
pub(super) fn left(db: &mut Connection, who: Person) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
    for statement in [
        "DELETE FROM verification_codes WHERE discord_id = ?1",
        "DELETE FROM verification_roles_due WHERE discord_id = ?1",
        "DELETE FROM verification_second_accounts WHERE discord_id = ?1",
        "UPDATE verification_people SET stage = 'invited'
         WHERE discord_id = ?1 AND stage IN ('reminder_due', 'reminder_practiced')",
    ] {
        tx.execute(statement, [sql(who)])?;
    }
    people::forget_uncontacted(&tx, who)?;
    tx.commit()
}
