//! Requests for a code and tries at entering one: the limits, and what the database keeps.
//!
//! Nothing here depends on whether an address belongs to a member until a code is right, so
//! nothing a person sees can depend on it either. The same goes for what
//! others do with an address.

use super::{
    keys::{Binding, Keys},
    notices, people,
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
/// More than one person can ask for, so that nobody alone can use up the owner's day.
const ADDRESS_PER_DAY: i64 = PERSON_PER_DAY + 1;
const ADDRESS_PER_MONTH: i64 = 12;
/// How many of those one person can use up. Otherwise one person could keep the owner of an
/// address from verifying.
const ADDRESS_PER_MONTH_EACH: i64 = 3;
/// Wrong codes before only an officer can help, for a person and for an address. Several people
/// together can make more than these at one address, because of the limit for each below. It is
/// 60 a month at most: twelve codes with five tries each. One person can make 15 of them.
const FAILURES: i64 = 20;
/// How many of an address's wrong codes count for each person, for the same reason as above.
const FAILURES_EACH: i64 = FAILURES / 3;
/// Accepted requests a day, from everyone together. Each counts the same. So there can never be
/// more emails than this; Resend's free 100 are shared with the website's sign-up.
pub(super) const REQUESTS_PER_DAY: i64 = 40;
/// Accounts younger than 30 days are refused once this many were accepted, from anyone.
pub(super) const REQUESTS_FOR_NEW_ACCOUNTS: i64 = REQUESTS_PER_DAY / 2;
/// How long someone who presses again after verifying is told that they are done.
const JUST_GIVEN: i64 = 10 * 60;
/// Wrong codes in a day, from everyone, that officers should know about.
pub(super) const FAILURES_ALERT: i64 = 50;

pub(super) type Person = Id<UserMarker>;

pub(super) const fn sql(person: Person) -> i64 {
    person.get().cast_signed()
}

pub(super) fn person(value: i64) -> Option<Person> {
    Id::new_checked(value.cast_unsigned())
}

pub(super) struct Request {
    pub id: String,
    pub person: Person,
    pub address_hash: Vec<u8>,
    pub code_hash: Vec<u8>,
}

/// An accepted request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Begun {
    /// Which of the day's requests this is.
    pub number: i64,
    /// Several people together reached a limit of the address. The request goes on like any
    /// other, but its code is not sent and never works.
    pub used_up: bool,
}

/// Why a request is refused: the person's own limits, and the day's. The previous code, if any,
/// still works.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    Cooldown,
    PersonLimit,
    /// This person asked too often for this address.
    AddressLimit,
    Locked,
    Capacity,
}

fn count(db: &Connection, sql: &str, values: impl rusqlite::Params) -> rusqlite::Result<i64> {
    db.query_row(sql, values, |row| row.get(0))
}

fn requests_today(db: &Connection, now: i64) -> rusqlite::Result<i64> {
    let sql = "SELECT count(*) FROM verification_requests WHERE at > ?1";
    count(db, sql, [now - DAY])
}

fn person_locked(db: &Connection, person: Person) -> rusqlite::Result<bool> {
    let wrong = count(
        db,
        "SELECT count(*) FROM verification_failures WHERE discord_id = ?1 AND cleared = 0",
        [sql(person)],
    )?;
    Ok(wrong >= FAILURES)
}

/// Whether there were too many wrong codes for an address, which takes several people.
fn address_locked(db: &Connection, address_hash: &[u8], now: i64) -> rusqlite::Result<bool> {
    let wrong = count(
        db,
        "SELECT coalesce(sum(min(wrong, ?2)), 0) FROM (
             SELECT count(*) AS wrong FROM verification_failures
             WHERE address_hash = ?1 AND at > ?3 GROUP BY discord_id
         )",
        params![address_hash, FAILURES_EACH, now - MONTH],
    )?;
    Ok(wrong >= FAILURES)
}

/// Whether an address gets no more codes for now. One person's share is less than each limit.
/// Requests from while it was used up do not count, so asking again cannot keep it so.
fn address_used_up(db: &Connection, address_hash: &[u8], now: i64) -> rusqlite::Result<bool> {
    let requests = "SELECT count(*) FROM verification_requests
         WHERE address_hash = ?1 AND at > ?2 AND used_up = 0";
    Ok(address_locked(db, address_hash, now)?
        || count(db, requests, params![address_hash, now - DAY])? >= ADDRESS_PER_DAY
        || count(db, requests, params![address_hash, now - MONTH])? >= ADDRESS_PER_MONTH)
}

/// Records a request, unless a limit refuses it. From here on it counts, whatever happens to it.
pub(super) fn begin(
    db: &mut Connection,
    request: &Request,
    day_limit: i64,
    now: i64,
) -> rusqlite::Result<Result<Begun, Refusal>> {
    let tx = db.transaction()?;
    if let Some(refusal) = refusal(&tx, request, day_limit, now)? {
        return Ok(Err(refusal));
    }
    let used_up = address_used_up(&tx, &request.address_hash, now)?;
    tx.execute(
        "INSERT INTO verification_requests (id, at, discord_id, address_hash, used_up)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            request.id,
            now,
            sql(request.person),
            request.address_hash,
            used_up
        ],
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
    let number = requests_today(&tx, now)?;
    tx.commit()?;
    Ok(Ok(Begun { number, used_up }))
}

fn refusal(
    tx: &Transaction<'_>,
    request: &Request,
    day_limit: i64,
    now: i64,
) -> rusqlite::Result<Option<Refusal>> {
    let by_person = "SELECT count(*) FROM verification_requests WHERE discord_id = ?1 AND at > ?2";
    let by_both = "SELECT count(*) FROM verification_requests
         WHERE address_hash = ?1 AND at > ?2 AND discord_id = ?3";
    let person = sql(request.person);
    let address = &request.address_hash;
    let refusal = if person_locked(tx, request.person)? {
        Refusal::Locked
    } else if count(tx, by_person, [person, now - COOLDOWN])? > 0 {
        Refusal::Cooldown
    } else if count(tx, by_person, [person, now - DAY])? >= PERSON_PER_DAY {
        Refusal::PersonLimit
    } else if count(tx, by_both, params![address, now - MONTH, person])? >= ADDRESS_PER_MONTH_EACH {
        Refusal::AddressLimit
    } else if requests_today(tx, now)? >= day_limit {
        Refusal::Capacity
    } else {
        return Ok(None);
    };
    Ok(Some(refusal))
}

/// Puts the new code in place of the person's previous one. An unknown address goes through the
/// same steps with `membership` as `None`. Returns whether to send the code: not if the address
/// belongs to nobody, or if the person left or asked again meanwhile.
pub(super) fn ready(
    db: &mut Connection,
    request: &str,
    membership: Option<&str>,
    now: i64,
) -> rusqlite::Result<bool> {
    let tx = db.transaction()?;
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
    tx.commit()?;
    Ok(updated > 0 && membership.is_some())
}

/// Deletes the codes whose lookup had not ended when the bot stopped. Their requests still count.
pub(super) fn forget_unfinished(db: &Connection) -> rusqlite::Result<()> {
    db.execute("DELETE FROM verification_codes WHERE ready = 0", [])
        .map(drop)
}

/// Forgets a request before its lookup, because the person could not be told about it. Later than
/// that, use [`lookup_failed`].
pub(super) fn cancel(db: &mut Connection, request: &str) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
    tx.execute("DELETE FROM verification_codes WHERE id = ?1", [request])?;
    tx.execute("DELETE FROM verification_requests WHERE id = ?1", [request])?;
    tx.commit()
}

/// Ends a request that the lookup could not answer. It still counts for the day and the person,
/// but not for the address: a short outage must not use up its owner's month.
pub(super) fn lookup_failed(db: &mut Connection, request: &str) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
    tx.execute("DELETE FROM verification_codes WHERE id = ?1", [request])?;
    tx.execute(
        "UPDATE verification_requests SET address_hash = NULL WHERE id = ?1",
        [request],
    )?;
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
    /// This person typed too many wrong codes.
    Locked,
    /// Linked, and the role is due.
    Linked,
    /// The code was right, but this person or the membership is already linked elsewhere.
    OtherAccount,
}

/// One try. It is counted before the code is compared, and a right code is used up, both in the
/// transaction that read it: two clicks at once cannot both succeed.
///
/// The `bool` is for the officers: several people together used up the tries for the address. Then
/// every code is wrong.
pub(super) fn enter(
    db: &mut Connection,
    keys: &Keys,
    who: Person,
    code: &str,
    now: i64,
) -> rusqlite::Result<(Entry, bool)> {
    let tx = db.transaction()?;
    let waiting = tx
        .query_row(
            "SELECT id, address_hash, code_hash, membership_id, tries,
                 EXISTS (SELECT 1 FROM verification_requests AS request
                         WHERE request.id = verification_codes.id AND used_up = 1)
             FROM verification_codes
             WHERE discord_id = ?1 AND ready = 1 AND expires_at > ?2",
            [sql(who), now],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, bool>(5)?,
                ))
            },
        )
        .optional()?;
    let Some((request, address_hash, code_hash, membership, tries, used_up)) = waiting else {
        // Being linked is not enough: someone who left and came back needs the role again.
        let verified = "SELECT (SELECT count(*) FROM verification_roles_due WHERE discord_id = ?1)
             + (SELECT count(*) FROM role_log WHERE discord_id = ?1 AND reason = ?2
                AND status = 'done' AND at > ?3)";
        let values = params![sql(who), ROLE_REASON, now - JUST_GIVEN];
        let entry = if count(&tx, verified, values)? > 0 {
            Entry::AlreadyLinked
        } else {
            Entry::NoCode
        };
        return Ok((entry, false));
    };
    if person_locked(&tx, who)? {
        return Ok((Entry::Locked, false));
    }
    let address_locked = address_locked(&tx, &address_hash, now)?;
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
    let right = keys.matches(&binding, code, &code_hash) && !address_locked;
    // Nobody was sent the code of an unknown address, so guessing it is as wrong as any other.
    let entry = if let (true, Some(membership)) = (right, membership) {
        tx.execute("DELETE FROM verification_codes WHERE id = ?1", [&request])?;
        link(&tx, who, &membership, now)?
    } else {
        // A try that could not have worked counts for the person, but not for the address.
        let address_hash = (!used_up && !address_locked).then_some(address_hash);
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
    Ok((entry, address_locked))
}

/// Links the account and records that it is owed the role, so that a restart cannot lose it.
fn link(tx: &Transaction<'_>, who: Person, membership: &str, now: i64) -> rusqlite::Result<Entry> {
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
        notices::add(tx, who, person(owner), now)?;
        return Ok(Entry::OtherAccount);
    }
    if owner.is_none() {
        let added = tx.execute(
            "INSERT INTO members (discord_id, membership_id, linked_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (discord_id) DO NOTHING",
            params![sql(who), membership, now],
        )?;
        if added == 0 {
            notices::add(tx, who, None, now)?;
            return Ok(Entry::OtherAccount);
        }
    }
    // Only now, and only for this person. For the address, every wrong code counts for 30 days,
    // whoever verifies.
    tx.execute(
        "UPDATE verification_failures SET cleared = 1 WHERE discord_id = ?1",
        [sql(who)],
    )?;
    tx.execute(
        "DELETE FROM verification_second_accounts WHERE discord_id = ?1",
        [sql(who)],
    )?;
    notices::forget(tx, who)?;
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
        "DELETE FROM verification_notices WHERE at <= ?1",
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
        "DELETE FROM verification_questions WHERE discord_id = ?1",
        "UPDATE verification_people SET stage = 'invited'
         WHERE discord_id = ?1 AND stage IN ('reminder_due', 'reminder_practiced')",
    ] {
        tx.execute(statement, [sql(who)])?;
    }
    notices::forget(&tx, who)?;
    people::forget_uncontacted(&tx, who)?;
    tx.commit()
}
