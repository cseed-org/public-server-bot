//! People who left the server: what is stored about them is deleted after 30 days.

use super::*;
use crate::features::roles::left::{
    COMPARE_EVERY, FORGET_EVERY, KEEP, UNSURE_AFTER, forget_left, list_seen,
};

const OTHER: u64 = 401;
const TEMPORARY: SendError = SendError::Temporary("synthetic");

/// How Discord answers about the server's members.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Pages {
    Right,
    Fail,
    /// The first page is right, and the next one fails.
    FailLater,
    Empty,
    /// These are missing, although they are in the server.
    Without(std::ops::RangeInclusive<u64>),
}

struct Members {
    world: Arc<FakeWorld>,
    pages: Mutex<Pages>,
    /// What asking about one person gives instead of the truth.
    one: Mutex<Option<Result<(), SendError>>>,
    /// Asking about this person fails.
    unsure: Mutex<Option<u64>>,
}

impl Members {
    fn pages(&self, pages: Pages) {
        *self.pages.lock().unwrap() = pages;
    }

    fn one(&self, answer: Option<Result<(), SendError>>) {
        *self.one.lock().unwrap() = answer;
    }

    fn unsure(&self, person: Option<u64>) {
        *self.unsure.lock().unwrap() = person;
    }
}

impl ServerMembers for Members {
    fn fetch(&self, person: Id<UserMarker>) -> Boxed<'_, Result<Option<Member>, SendError>> {
        if *self.unsure.lock().unwrap() == Some(person.get()) {
            return Box::pin(async { Err(TEMPORARY) });
        }
        match *self.one.lock().unwrap() {
            None => self.world.fetch(person),
            Some(answer) => Box::pin(async move { answer.map(|()| None) }),
        }
    }

    fn page(&self, after: Option<Id<UserMarker>>) -> Boxed<'_, Result<Vec<Member>, SendError>> {
        let pages = self.pages.lock().unwrap().clone();
        Box::pin(async move {
            match pages {
                Pages::Right => self.world.page(after).await,
                Pages::Fail => Err(TEMPORARY),
                Pages::FailLater if after.is_some() => Err(TEMPORARY),
                Pages::FailLater => {
                    let mut page = self.world.page(None).await?;
                    page.truncate(1);
                    Ok(page)
                }
                Pages::Empty => Ok(vec![]),
                Pages::Without(missing) => {
                    let mut page = self.world.page(after).await?;
                    page.retain(|member| !missing.contains(&member.user.id.get()));
                    Ok(page)
                }
            }
        })
    }
}

fn members(rig: &mut Rig) -> Arc<Members> {
    let members = Arc::new(Members {
        world: rig.fakes.world.clone(),
        pages: Mutex::new(Pages::Right),
        one: Mutex::default(),
        unsure: Mutex::default(),
    });
    rig.fakes.context.members = members.clone();
    members
}

impl Rig {
    /// Lets time pass, and then the job run.
    async fn later(&self, seconds: i64) {
        self.fakes.clock.advance(seconds);
        self.roles.look_after_left(&self.fakes.context).await;
    }

    /// The same, with the bot running all the time.
    async fn pass(&self, seconds: i64) {
        for _ in 0..seconds / COMPARE_EVERY {
            self.later(COMPARE_EVERY).await;
        }
        self.later(seconds % COMPARE_EVERY).await;
    }

    /// Discord reports that someone left.
    async fn leaves(&self, person: u64) {
        self.leave(person);
        let left = self.roles.member_left(Id::new(person), &self.fakes.context);
        left.await.unwrap();
    }

    /// Discord reports that someone joined.
    async fn rejoins(&self, person: u64) {
        self.join(person, &[]);
        let joined = self
            .roles
            .member_joined(Id::new(person), &self.fakes.context);
        joined.await.unwrap();
    }

    /// Whose 30 days are running, and since when.
    async fn counting(&self) -> Vec<(u64, i64)> {
        self.sql(|db| {
            db.prepare("SELECT discord_id, left_at FROM roles_left ORDER BY discord_id")?
                .query_map([], |row| {
                    Ok((row.get::<_, i64>(0)?.cast_unsigned(), row.get(1)?))
                })?
                .collect()
        })
        .await
    }

    async fn tables(&self, person: u64) -> Vec<String> {
        self.sql(move |db| {
            let mut tables = state::tables_about_people(db)?;
            let mut failed = None;
            tables.retain(|table| {
                let any = format!("SELECT count(*) FROM {table} WHERE discord_id = {person}");
                match db.query_row(&any, [], |row| row.get::<_, i64>(0)) {
                    Ok(rows) => rows > 0,
                    Err(error) => {
                        failed = Some(error);
                        false
                    }
                }
            });
            failed.map_or(Ok(tables), Err)
        })
        .await
    }

    async fn meet(&self, person: u64) {
        self.sql(move |db| {
            db.execute(
                "INSERT INTO verification_met VALUES (?1)",
                [person.cast_signed()],
            )
        })
        .await;
    }
}

/// A server with one linked person and someone else, both already compared with the list.
async fn linked_person() -> Rig {
    let rig = Rig::new(builders([])).await;
    rig.link(PERSON, "m-1", true).await;
    rig.meet(PERSON).await;
    rig.join(PERSON, &[]);
    rig.join(OTHER, &[]);
    rig.later(0).await;
    assert_eq!(rig.counting().await, []);
    rig
}

#[tokio::test]
async fn someone_who_stays_away_is_deleted_after_30_days_without_a_word() {
    let rig = linked_person().await;
    rig.link(OTHER, "m-2", true).await;
    rig.leaves(PERSON).await;
    rig.pass(KEEP - FORGET_EVERY).await;
    assert_eq!(
        rig.tables(PERSON).await,
        ["members", "roles_left", "verification_met"]
    );
    rig.later(FORGET_EVERY).await;
    assert_eq!(rig.tables(PERSON).await, ["verification_met"]);
    assert_eq!(rig.tables(OTHER).await, ["members"]);
    assert_eq!(rig.fakes.world.effects(), [], "nobody is told");
}

#[tokio::test]
async fn someone_who_returns_on_day_29_keeps_everything() {
    let rig = linked_person().await;
    rig.leaves(PERSON).await;
    rig.pass(29 * DAY).await;
    rig.rejoins(PERSON).await;
    assert_eq!(rig.tables(PERSON).await, ["members", "verification_met"]);
    rig.pass(2 * DAY).await;
    assert_eq!(rig.tables(PERSON).await, ["members", "verification_met"]);
    // Leaving again starts another 30 days.
    rig.leaves(PERSON).await;
    rig.pass(KEEP - FORGET_EVERY).await;
    assert!(rig.tables(PERSON).await.contains(&"members".to_owned()));
    rig.later(FORGET_EVERY).await;
    assert_eq!(rig.tables(PERSON).await, ["verification_met"]);
}

#[tokio::test]
async fn someone_who_returns_on_day_31_starts_afresh() {
    let rig = linked_person().await;
    rig.leaves(PERSON).await;
    rig.pass(31 * DAY).await;
    rig.rejoins(PERSON).await;
    assert_eq!(rig.tables(PERSON).await, ["verification_met"]);
    // The membership is free, also for another account.
    rig.link(OTHER, "m-1", true).await;
    rig.link(PERSON, "m-2", true).await;
    rig.pass(31 * DAY).await;
    assert_eq!(rig.tables(PERSON).await, ["members", "verification_met"]);
}

#[tokio::test]
async fn a_return_that_the_bot_missed_is_noticed_before_deleting() {
    let wrong = Pages::Without(PERSON..=PERSON);
    for pages in [Pages::Right, Pages::Fail, wrong] {
        let mut rig = linked_person().await;
        let members = members(&mut rig);
        rig.leaves(PERSON).await;
        rig.join(PERSON, &[]);
        members.pages(pages.clone());
        rig.pass(31 * DAY).await;
        let tables = rig.tables(PERSON).await;
        assert!(tables.contains(&"members".to_owned()), "{pages:?}");
        members.pages(Pages::Right);
        rig.later(COMPARE_EVERY).await;
        assert_eq!(rig.counting().await, [], "{pages:?}");
    }
}

#[tokio::test]
async fn an_older_leave_does_not_shorten_a_later_one() {
    let rig = linked_person().await;
    rig.leaves(PERSON).await;
    // They come back and leave again, and the bot sees only the second leave.
    rig.pass(20 * DAY).await;
    rig.leaves(PERSON).await;
    rig.pass(20 * DAY).await;
    assert!(rig.tables(PERSON).await.contains(&"members".to_owned()));
    rig.pass(KEEP - 20 * DAY).await;
    assert_eq!(rig.tables(PERSON).await, ["verification_met"]);
}

/// The same for people who were gone before this version first ran.
#[tokio::test]
async fn who_left_while_the_bot_was_off_has_30_days_from_when_it_notices() {
    let rig = linked_person().await;
    rig.leave(PERSON);
    rig.fakes.clock.advance(90 * DAY);
    let rig = rig.restart(200, builders([])).await;
    rig.later(0).await;
    let noticed = rig.fakes.clock.now();
    assert_eq!(rig.counting().await, [(PERSON, noticed)]);
    // Later comparisons do not start it again.
    for _ in 0..30 {
        rig.pass(DAY).await;
        assert_eq!(rig.counting().await, [(PERSON, noticed)]);
    }
    rig.pass(DAY).await;
    assert_eq!(rig.tables(PERSON).await, ["verification_met"]);
}

#[tokio::test]
async fn nothing_is_noted_about_strangers() {
    let rig = linked_person().await;
    rig.meet(500).await;
    rig.join(500, &[]);
    rig.leaves(500).await;
    rig.leaves(501).await;
    rig.later(COMPARE_EVERY).await;
    assert_eq!(rig.counting().await, []);
}

#[tokio::test]
async fn a_bad_member_list_starts_nothing() {
    for pages in [
        Pages::Fail,
        Pages::FailLater,
        Pages::Empty,
        Pages::Without(1..=2),
        Pages::Without(1..=15),
    ] {
        let mut rig = Rig::new(builders([])).await;
        rig.link_all(1..=20).await;
        let members = members(&mut rig);
        // Before there is an earlier list to compare with, and after.
        for _ in 0..2 {
            members.pages(pages.clone());
            rig.later(COMPARE_EVERY).await;
            assert_eq!(rig.counting().await, [], "{pages:?}");
            members.pages(Pages::Right);
            rig.later(COMPARE_EVERY).await;
            assert_eq!(rig.counting().await, []);
        }
        // Someone who really left is still found.
        rig.leave(1);
        rig.later(COMPARE_EVERY).await;
        assert_eq!(rig.counting().await.len(), 1, "{pages:?}");
    }
}

#[tokio::test]
async fn a_list_that_nobody_can_confirm_starts_nothing() {
    let mut rig = linked_person().await;
    let members = members(&mut rig);
    members.pages(Pages::Without(PERSON..=PERSON));
    members.one(Some(Err(TEMPORARY)));
    rig.later(COMPARE_EVERY).await;
    assert_eq!(rig.counting().await, []);
    // It tries again within the hour.
    rig.leave(PERSON);
    members.one(None);
    rig.later(REVIEW_RETRY).await;
    assert_eq!(rig.counting().await.len(), 1);
}

/// Even if Discord says about each of them that they are gone.
#[tokio::test]
async fn a_much_shorter_member_list_needs_an_officers_word() {
    let mut rig = Rig::new(builders([])).await;
    rig.link_all(1..=20).await;
    let members = members(&mut rig);
    rig.later(0).await;
    members.pages(Pages::Without(1..=6));
    members.one(Some(Ok(())));
    rig.later(COMPARE_EVERY).await;
    assert_eq!(rig.counting().await, []);
    rig.tick().await;
    let notices = rig.notices();
    let question = notices.last().unwrap();
    let text = "People whose data would be deleted 30 days later, unless they are back by then: 6.";
    assert!(question.text.contains(text), "{}", question.text);
    assert_eq!(buttons(question), ["roles:accept:server:1"]);

    rig.press(&officer("accept:server:1")).await.unwrap();
    rig.later(60).await;
    assert_eq!(rig.counting().await.len(), 6);
    rig.tick().await;
    // The shorter list is the one to compare with from now on.
    rig.later(COMPARE_EVERY).await;
    rig.tick().await;
    assert_eq!(rig.notices_with("Problem: The list of people"), 1);
}

#[tokio::test]
async fn many_known_leaves_raise_no_question() {
    let rig = Rig::new(builders([])).await;
    rig.link_all(1..=20).await;
    rig.later(0).await;
    for person in 1..=10 {
        rig.leaves(person).await;
    }
    rig.later(COMPARE_EVERY).await;
    rig.tick().await;
    assert_eq!(rig.counting().await.len(), 10);
    assert_eq!(rig.notices_with("The list of people"), 0);
}

#[tokio::test]
async fn nobody_is_deleted_while_discord_is_unsure() {
    let mut rig = linked_person().await;
    let members = members(&mut rig);
    rig.leaves(PERSON).await;
    for error in [TEMPORARY, SendError::Refused("synthetic")] {
        members.one(Some(Err(error)));
        rig.pass(KEEP).await;
        assert!(rig.tables(PERSON).await.contains(&"members".to_owned()));
    }
    members.one(None);
    rig.later(FORGET_EVERY).await;
    assert_eq!(rig.tables(PERSON).await, ["verification_met"]);
}

#[tokio::test]
async fn a_role_change_or_decision_under_way_ends_before_the_deletion() {
    for busy in [
        "INSERT INTO role_log (at, discord_id, role_id, action, reason, status)
         VALUES (?1, 400, 801, 'add', 'synthetic', 'started')",
        "INSERT INTO roles_requests (kind, discord_id, role_id, reason, created_at, status,
             officer_id, decided_at, posted_at)
         VALUES ('review', 400, 801, 'synthetic', 0, 'claimed', 901, ?1, 0)",
    ] {
        let rig = linked_person().await;
        rig.leaves(PERSON).await;
        rig.pass(KEEP - FORGET_EVERY).await;
        rig.fakes.clock.advance(FORGET_EVERY);
        let now = rig.fakes.clock.now();
        rig.sql(move |db| db.execute(busy, [now])).await;
        let before = rig.tables(PERSON).await;
        rig.later(0).await;
        assert_eq!(rig.tables(PERSON).await, before);
        rig.later(FORGET_EVERY).await;
        assert_eq!(rig.tables(PERSON).await, ["verification_met"]);
    }
}

#[tokio::test]
async fn someone_who_joins_at_the_last_moment_keeps_everything() {
    let rig = linked_person().await;
    rig.leaves(PERSON).await;
    rig.pass(KEEP - FORGET_EVERY).await;
    rig.fakes.clock.advance(FORGET_EVERY);
    // Discord has just said that they are gone.
    rig.rejoins(PERSON).await;
    let now = rig.fakes.clock.now();
    let forgotten = forget_left(&rig.fakes.context.store, Id::new(PERSON), now).await;
    assert_eq!(forgotten, Ok(None));
    assert_eq!(rig.tables(PERSON).await, ["members", "verification_met"]);
}

#[tokio::test]
async fn open_requests_close_and_a_restart_in_the_middle_loses_nothing() {
    let rig = waiting_help().await;
    rig.join(OTHER, &[]);
    rig.later(0).await;
    rig.leaves(PERSON).await;
    rig.pass(KEEP).await;
    assert_eq!(rig.requests().await, [""; 0]);
    let edits = |rig: &Rig| {
        let mut effects = rig.fakes.world.effects();
        effects.retain(|effect| matches!(effect, Effect::OfficerEdit(..)));
        effects
    };
    // The bot stops before it has changed the message to officers.
    assert_eq!(edits(&rig), []);
    let rig = rig.restart(200, builders([])).await;
    rig.tick().await;
    rig.tick().await;
    let edits = edits(&rig);
    assert!(
        matches!(&edits[..], [Effect::OfficerEdit(_, message)] if *message == messages::taken_out(1)),
        "{edits:?}"
    );
    assert_eq!(rig.notices().len(), 1, "only the request itself");
}

#[tokio::test]
async fn officers_hear_only_about_messages_that_the_bot_cannot_find() {
    let mut rig = Rig::new(builders([])).await;
    rig.join(PERSON, &[]);
    rig.join(OTHER, &[]);
    let quirks = quirks(&mut rig, Fault::AnswerLost);
    let ask = press_by(PERSON, &[], "help:asked");
    rig.press(&ask).await.unwrap();
    quirks.set(Fault::None);
    rig.later(0).await;
    rig.leaves(PERSON).await;
    rig.pass(KEEP).await;
    rig.tick().await;
    assert_eq!(rig.tables(PERSON).await, [""; 0]);
    let notices = rig.notices();
    let notice = &notices.last().unwrap().text;
    assert!(notice.ends_with("still names them: 1"), "{notice}");
    assert!(!notice.contains(&PERSON.to_string()), "{notice}");
}

#[tokio::test]
async fn an_officer_who_left_is_taken_out_of_decisions() {
    let rig = waiting_help().await;
    rig.join(OFFICER, &[]);
    rig.press(&officer("no:1")).await.unwrap();
    rig.later(0).await;
    rig.leaves(OFFICER).await;
    rig.pass(KEEP).await;
    let named: i64 = rig
        .sql(|db| {
            let query = "SELECT count(officer_id) FROM roles_requests";
            db.query_row(query, [], |row| row.get(0))
        })
        .await;
    assert_eq!(named, 0);
    assert_eq!(rig.requests().await, [format!("help {PERSON} no")]);
    assert_eq!(rig.counting().await, []);
}

/// Practice mode is about what happens outside the bot.
#[tokio::test]
async fn practice_mode_deletes_too() {
    let rig = Rig::with(Fakes::with_practice_mode(true), 200, builders([])).await;
    rig.link(PERSON, "m-1", true).await;
    rig.join(OTHER, &[]);
    rig.later(0).await;
    rig.pass(KEEP).await;
    assert_eq!(rig.tables(PERSON).await, [""; 0]);
    assert_eq!(rig.fakes.world.effects(), []);
}

/// Puts one row about the person into a table, whatever its columns are.
fn fill(db: &rusqlite::Connection, table: &str) -> rusqlite::Result<()> {
    let columns: Vec<(String, String)> = db
        .prepare("SELECT name, type FROM pragma_table_info(?1)")?
        .query_map([table], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let names: Vec<_> = columns.iter().map(|(name, _)| name.as_str()).collect();
    let values: Vec<_> = columns
        .iter()
        .map(|(name, kind)| match (name.as_str(), kind.as_str()) {
            ("discord_id", _) => PERSON.to_string(),
            // Another person.
            ("officer_id", _) => "NULL".to_owned(),
            (_, "TEXT") => "'synthetic'".to_owned(),
            (_, "BLOB") => "x'07'".to_owned(),
            _ => "7".to_owned(),
        })
        .collect();
    let insert = format!(
        "INSERT INTO {table} ({}) VALUES ({})",
        names.join(", "),
        values.join(", ")
    );
    // What the values mean does not matter here.
    db.pragma_update(None, "ignore_check_constraints", true)?;
    db.execute(&insert, [])?;
    db.pragma_update(None, "ignore_check_constraints", false)
}

/// A table that a feature adds later is in here by itself.
#[tokio::test]
async fn every_table_starts_the_30_days_and_is_emptied() {
    let rig = Rig::new(builders([])).await;
    let mut tables = rig.sql(|db| state::tables_about_people(db)).await;
    assert!(tables.len() > 10, "{tables:?}");
    tables.retain(|table| table != "roles_left");
    for table in tables.clone() {
        // Only this table names the person.
        let rig = Rig::new(builders([])).await;
        rig.join(OTHER, &[]);
        let name = table.clone();
        rig.sql(move |db| fill(db, &name)).await;
        rig.later(0).await;
        let expected = usize::from(table != "verification_met");
        assert_eq!(rig.counting().await.len(), expected, "{table}");
    }
    rig.join(OTHER, &[]);
    rig.sql(move |db| tables.iter().try_for_each(|table| fill(db, table)))
        .await;
    // Otherwise the check before a deletion takes the made-up values for damage.
    rig.sql(|db| db.pragma_update(None, "ignore_check_constraints", true))
        .await;
    rig.later(0).await;
    rig.pass(KEEP).await;
    assert_eq!(rig.tables(PERSON).await, ["verification_met"]);
}

// When the bot cannot know whether someone came back meanwhile.

/// Off from the leave until day 31. They came back on day 2 and left again on day 30.
#[tokio::test]
async fn a_long_time_off_starts_the_30_days_again() {
    let rig = linked_person().await;
    rig.leaves(PERSON).await;
    rig.fakes.clock.advance(31 * DAY);
    let rig = rig.restart(200, builders([])).await;
    rig.later(0).await;
    assert_eq!(
        rig.counting().await,
        [(PERSON, rig.fakes.clock.now())],
        "it starts again"
    );
    rig.pass(KEEP - FORGET_EVERY).await;
    assert!(rig.tables(PERSON).await.contains(&"members".to_owned()));
    rig.later(FORGET_EVERY).await;
    assert_eq!(rig.tables(PERSON).await, ["verification_met"]);
}

#[tokio::test]
async fn a_short_time_off_changes_nothing() {
    let rig = linked_person().await;
    rig.leaves(PERSON).await;
    let left_at = rig.fakes.clock.now();
    rig.fakes.clock.advance(COMPARE_EVERY + HOUR);
    let rig = rig.restart(200, builders([])).await;
    rig.later(0).await;
    assert_eq!(rig.counting().await, [(PERSON, left_at)]);
}

/// A computer without its own clock starts with the time at which it stopped.
#[tokio::test]
async fn a_clock_that_jumps_forward_deletes_nobody_early() {
    let rig = linked_person().await;
    rig.leave(PERSON);
    let mut rig = rig.restart(200, builders([])).await;
    let members = members(&mut rig);
    rig.later(COMPARE_EVERY).await;
    assert_eq!(rig.counting().await.len(), 1);
    // Also if the list cannot be read right after the jump.
    members.pages(Pages::Fail);
    rig.later(40 * DAY).await;
    assert_eq!(rig.counting().await.len(), 1);
    members.pages(Pages::Right);
    rig.later(REVIEW_RETRY).await;
    assert_eq!(rig.counting().await, [(PERSON, rig.fakes.clock.now())]);
}

#[tokio::test]
async fn a_leave_while_the_clock_is_behind_deletes_nobody_early() {
    // The clock is put right before the bot looks again, or after.
    for looks in [false, true] {
        let rig = linked_person().await;
        rig.fakes.clock.advance(-40 * DAY);
        rig.leaves(PERSON).await;
        if looks {
            rig.later(0).await;
            assert_eq!(rig.counting().await, [(PERSON, rig.fakes.clock.now())]);
        }
        rig.later(40 * DAY).await;
        assert_eq!(rig.counting().await, [(PERSON, rig.fakes.clock.now())]);
    }
}

/// Both faults are too small to start the 30 days again, but together they must not shorten them.
#[tokio::test]
async fn small_faults_of_the_clock_delete_nobody_early() {
    let rig = linked_person().await;
    // An hour behind when they leave.
    rig.later(-HOUR).await;
    rig.leaves(PERSON).await;
    let counting = rig.counting().await;
    // It is put right, and jumps ahead later.
    rig.later(COMPARE_EVERY + HOUR).await;
    rig.later(UNSURE_AFTER).await;
    assert_eq!(rig.counting().await, counting, "nothing started again");
    // In truth, only the first six hours have passed.
    rig.pass(30 * DAY - COMPARE_EVERY - FORGET_EVERY).await;
    assert!(rig.is_stored().await);
    rig.later(FORGET_EVERY).await;
    assert!(!rig.is_stored().await);
}

/// The whole list of members, every minute, would be a lot to ask of Discord.
#[tokio::test]
async fn the_list_of_members_is_not_read_every_minute() {
    let rig = linked_person().await;
    rig.leave(PERSON);
    rig.later(COMPARE_EVERY - 60).await;
    assert_eq!(rig.counting().await, []);
    rig.later(60).await;
    assert_eq!(rig.counting().await.len(), 1);
}

// What can go wrong around a deletion.

#[tokio::test]
async fn officers_still_hear_about_unsure_messages_after_the_channel_opens() {
    let mut rig = Rig::new(builders([])).await;
    rig.join(PERSON, &[]);
    rig.join(OTHER, &[]);
    let quirks = quirks(&mut rig, Fault::AnswerLost);
    let ask = press_by(PERSON, &[], "help:asked");
    rig.press(&ask).await.unwrap();
    quirks.set(Fault::None);
    rig.later(0).await;
    rig.leaves(PERSON).await;
    // At a start, notices are held back until the channel was checked.
    let privacy = Arc::new(Privacy(Mutex::new(Ok(()))));
    let channel = OfficerChannel::new(Id::new(CHANNEL), Audience::default(), privacy);
    let channel = Arc::new(channel);
    let outbound = rig.fakes.context.outbound.clone();
    rig.fakes.context.outbound = outbound.with_officer_channel(channel.clone());
    rig.pass(KEEP).await;
    rig.tick().await;
    assert_eq!(rig.tables(PERSON).await, [""; 0]);
    assert_eq!(rig.notices_with("still names them"), 0);

    let mut rig = rig.restart(200, builders([])).await;
    channel.note_connection(true);
    channel.check_when_due().await;
    let outbound = rig.fakes.context.outbound.clone();
    rig.fakes.context.outbound = outbound.with_officer_channel(channel);
    for _ in 0..5 {
        rig.tick().await;
        rig.later(FORGET_EVERY).await;
    }
    assert_eq!(rig.notices_with("still names them: 1"), 1, "exactly once");
}

#[tokio::test]
async fn officers_hear_once_about_unsure_messages_while_the_bot_cannot_save() {
    let mut rig = Rig::new(builders([])).await;
    let quirks = quirks(&mut rig, Fault::None);
    rig.sql(|db| db.execute("INSERT INTO roles_left_unsure VALUES (1)", []))
        .await;
    quirks.set(Fault::FullAtPost);
    rig.minutes(60).await;
    assert_eq!(rig.notices_with("still names them: 1"), 1);
}

/// Deleting by an index that lacks a row skips the row, without an error.
#[tokio::test]
async fn nobody_is_deleted_from_a_damaged_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bot.sqlite3");
    drop(Store::open(&path).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "INSERT INTO members VALUES (400, 'm-1', 0);
         CREATE TABLE things (discord_id INTEGER);
         CREATE INDEX things_person ON things (discord_id) WHERE discord_id <> 400;
         INSERT INTO things VALUES (400);
         PRAGMA writable_schema = ON;
         UPDATE sqlite_schema SET sql = 'CREATE INDEX things_person ON things (discord_id)
             WHERE discord_id IS NOT NULL'
         WHERE name = 'things_person';",
    )
    .unwrap();
    drop(db);
    let mut rig = Rig::new(builders([])).await;
    rig.fakes.context.store = Store::open(&path).unwrap();
    rig.join(OTHER, &[]);
    rig.later(0).await;
    rig.leaves(PERSON).await;
    rig.pass(KEEP).await;
    let tables = rig.tables(PERSON).await;
    assert!(tables.contains(&"members".to_owned()), "{tables:?}");

    rig.sql(|db| db.execute_batch("REINDEX things_person"))
        .await;
    rig.later(FORGET_EVERY).await;
    assert_eq!(rig.tables(PERSON).await, [""; 0]);
}

#[tokio::test]
async fn an_officers_answer_that_fails_is_made_up_for_by_a_notice() {
    const STUCK: &str = "CREATE TRIGGER stuck BEFORE DELETE ON roles_left_unsure
        BEGIN SELECT RAISE(ABORT, 'synthetic'); END";
    for (fault, stuck, notices) in [
        (Fault::AnswerRefused, false, 1),
        // The answer arrives, but the bot cannot save that.
        (Fault::None, true, 1),
        (Fault::None, false, 0),
    ] {
        let mut rig = Rig::new(builders([])).await;
        rig.join(PERSON, &[]);
        let quirks = quirks(&mut rig, Fault::AnswerLost);
        let ask = press_by(PERSON, &[], "help:asked");
        rig.press(&ask).await.unwrap();
        quirks.set(fault);
        if stuck {
            rig.sql(|db| db.execute_batch(STUCK)).await;
        }
        let forget = rig.press(&officer(&format!("forget:{PERSON}"))).await;
        assert_eq!(forget.is_err(), notices == 1, "{fault:?}");
        assert_eq!(rig.tables(PERSON).await, [""; 0]);
        quirks.set(Fault::None);
        rig.sql(|db| db.execute_batch("DROP TRIGGER IF EXISTS stuck"))
            .await;
        rig.minutes(10).await;
        let told = rig.notices_with("still names them: 1");
        assert_eq!(told, notices, "{fault:?}");
    }
}

#[tokio::test]
async fn what_does_not_fit_in_an_officers_answer_comes_in_a_notice() {
    let rig = Rig::new(builders([])).await;
    let many = i64::try_from(messages::LINKS).unwrap() + 1;
    rig.sql(move |db| {
        (1..=many).try_for_each(|request| {
            let insert = "INSERT INTO roles_requests
                (id, kind, discord_id, role_id, reason, created_at, tries, status)
                VALUES (?1, 'help', ?2, 1, 'asked', 0, 1, 'no')";
            let person = PERSON.cast_signed();
            db.execute(insert, [request, person]).map(drop)
        })
    })
    .await;
    rig.press(&officer(&format!("forget:{PERSON}")))
        .await
        .unwrap();
    let answer = rig.last_edit().text;
    assert!(answer.ends_with("names them: 1 2 3 4 5 6 7 8"), "{answer}");
    rig.tick().await;
    assert_eq!(rig.notices_with(&format!("still names them: {many}")), 1);
}

#[tokio::test]
async fn many_unsure_messages_are_all_named() {
    let rig = Rig::new(builders([])).await;
    let many = i64::try_from(messages::LINKS).unwrap() + 1;
    rig.sql(move |db| {
        (1..=many).try_for_each(|request| {
            let insert = "INSERT INTO roles_left_unsure VALUES (?1)";
            db.execute(insert, [request]).map(drop)
        })
    })
    .await;
    for _ in 0..3 {
        rig.tick().await;
    }
    assert_eq!(rig.notices_with("still names them: 1 2 3"), 1);
    assert_eq!(rig.notices_with(&format!("still names them: {many}")), 1);
}

#[tokio::test]
async fn one_failing_deletion_stops_no_other_and_officers_hear_of_it() {
    let rig = Rig::new(builders([])).await;
    rig.link_all(1..=3).await;
    rig.join(OTHER, &[]);
    rig.later(0).await;
    for person in 1..=3 {
        rig.leaves(person).await;
    }
    rig.sql(|db| {
        db.execute_batch(
            "CREATE TRIGGER fails BEFORE DELETE ON members WHEN OLD.discord_id = 1
             BEGIN SELECT RAISE(ABORT, 'synthetic'); END",
        )
    })
    .await;
    rig.pass(KEEP).await;
    let counting = rig.counting().await;
    assert_eq!(counting.iter().map(|one| one.0).collect::<Vec<_>>(), [1]);
    for _ in 0..90 {
        rig.tick().await;
        rig.later(60).await;
    }
    assert_eq!(rig.notices_with("**Problem: The bot's database**"), 1);

    rig.sql(|db| db.execute_batch("DROP TRIGGER fails")).await;
    rig.later(FORGET_EVERY).await;
    assert_eq!(rig.counting().await, []);
    rig.tick().await;
    assert_eq!(rig.notices_with("Solved"), 1);
}

#[tokio::test]
async fn a_role_that_was_waiting_for_someone_deleted_is_not_remembered() {
    let rig = linked_person().await;
    let waits = (Id::new(PERSON), Id::new(BUILDER));
    rig.roles.waiting().insert(waits, i64::MAX);
    rig.leaves(PERSON).await;
    rig.pass(KEEP).await;
    assert_eq!(rig.roles.waiting().get(&waits), None);
}

// The list of members.

#[tokio::test]
async fn being_on_the_list_ends_the_30_days_unless_they_left_after_it_was_read() {
    let rig = linked_person().await;
    rig.leaves(PERSON).await;
    let now = rig.fakes.clock.now();
    let present = BTreeSet::from([Id::new(PERSON)]);
    let store = &rig.fakes.context.store;
    list_seen(store, present, now, now).await.unwrap();
    assert_eq!(rig.counting().await, [(PERSON, now)]);
    // They come back, and the bot does not hear of it.
    rig.join(PERSON, &[]);
    rig.later(COMPARE_EVERY).await;
    assert_eq!(rig.counting().await, []);
}

/// 20 people with something stored, compared once, and then `missing` are gone from the list.
async fn shorter_list(missing: std::ops::RangeInclusive<u64>) -> (Rig, Arc<Members>) {
    let mut rig = Rig::new(builders([])).await;
    rig.link_all(1..=20).await;
    let members = members(&mut rig);
    rig.later(0).await;
    members.pages(Pages::Without(missing));
    members.one(Some(Ok(())));
    (rig, members)
}

#[tokio::test]
async fn an_officers_yes_is_kept_while_discord_does_not_answer() {
    // About everyone, or about one of them.
    for (one, unsure) in [(Err(TEMPORARY), None), (Ok(()), Some(6))] {
        let (rig, members) = shorter_list(1..=6).await;
        rig.later(COMPARE_EVERY).await;
        rig.tick().await;
        rig.press(&officer("accept:server:1")).await.unwrap();
        members.one(Some(one));
        members.unsure(unsure);
        rig.later(60).await;
        assert_eq!(rig.counting().await, []);
        members.one(Some(Ok(())));
        members.unsure(None);
        rig.later(CONFIRMED_RETRY).await;
        rig.tick().await;
        assert_eq!(rig.counting().await.len(), 6);
        assert_eq!(rig.notices_with("Problem: The list of people"), 1);
    }
}

#[tokio::test]
async fn an_officers_yes_to_a_wrong_list_starts_nothing() {
    let (rig, members) = shorter_list(1..=6).await;
    // Discord knows that they are there.
    members.one(None);
    rig.later(COMPARE_EVERY).await;
    rig.tick().await;
    rig.press(&officer("accept:server:1")).await.unwrap();
    rig.later(60).await;
    assert_eq!(rig.counting().await, []);
}

#[tokio::test]
async fn the_question_ends_when_the_list_is_right_again() {
    let (rig, members) = shorter_list(1..=6).await;
    rig.later(COMPARE_EVERY).await;
    rig.tick().await;
    members.pages(Pages::Right);
    // The question can wait for days, and the whole list is not read every minute meanwhile.
    rig.later(HOUR - 60).await;
    rig.tick().await;
    assert_eq!(rig.notices_with("Solved"), 0);
    rig.later(60).await;
    rig.tick().await;
    assert_eq!(rig.notices_with("Solved"), 1);
}

#[tokio::test]
async fn a_shorter_total_alone_raises_the_question() {
    let mut rig = linked_person().await;
    for stranger in 1..=20 {
        rig.join(stranger, &[]);
    }
    let members = members(&mut rig);
    rig.later(COMPARE_EVERY).await;
    for stranger in 1..=6 {
        rig.leave(stranger);
    }
    members.pages(Pages::Without(PERSON..=PERSON));
    members.one(Some(Ok(())));
    rig.later(COMPARE_EVERY).await;
    rig.tick().await;
    assert_eq!(rig.counting().await, []);
    assert_eq!(rig.notices_with("Problem: The list of people"), 1);
}

#[tokio::test]
async fn many_missing_people_alone_raise_the_question() {
    let (rig, _members) = shorter_list(1..=6).await;
    // The list is as long as before.
    for newcomer in 101..=106 {
        rig.join(newcomer, &[]);
    }
    rig.later(COMPARE_EVERY).await;
    rig.tick().await;
    assert_eq!(rig.counting().await, []);
    assert_eq!(rig.notices_with("Problem: The list of people"), 1);
}

#[tokio::test]
async fn people_who_count_already_do_not_hide_that_many_are_missing() {
    let mut rig = Rig::new(builders([])).await;
    rig.link_all(1..=30).await;
    let members = members(&mut rig);
    rig.later(0).await;
    for person in 21..=30 {
        rig.leaves(person).await;
    }
    for newcomer in 101..=115 {
        rig.join(newcomer, &[]);
    }
    members.pages(Pages::Without(1..=5));
    members.one(Some(Ok(())));
    rig.later(COMPARE_EVERY).await;
    rig.tick().await;
    assert_eq!(rig.counting().await.len(), 10);
    assert_eq!(rig.notices_with("Problem: The list of people"), 1);
}

#[tokio::test]
async fn a_server_that_shrinks_slowly_raises_no_question() {
    let rig = linked_person().await;
    for stranger in 1..=40 {
        rig.join(stranger, &[]);
    }
    rig.later(COMPARE_EVERY).await;
    for first in [1, 5, 9] {
        for stranger in first..first + 4 {
            rig.leave(stranger);
        }
        rig.later(COMPARE_EVERY).await;
    }
    rig.leave(PERSON);
    rig.later(COMPARE_EVERY).await;
    rig.tick().await;
    assert_eq!(rig.counting().await.len(), 1);
    assert_eq!(rig.notices_with("Problem: The list of people"), 0);
}

/// Or their data would stay until an officer answers.
#[tokio::test]
async fn a_few_missing_people_raise_no_question() {
    let rig = Rig::new(builders([])).await;
    rig.link_all(1..=20).await;
    rig.later(0).await;
    rig.leave(1);
    rig.leave(2);
    rig.later(COMPARE_EVERY).await;
    rig.tick().await;
    assert_eq!(rig.counting().await.len(), 2);
    assert_eq!(rig.notices_with("Problem: The list of people"), 0);
}

// Restarts, clocks and lists over months.

#[tokio::test]
async fn a_clock_that_is_a_little_behind_starts_nothing_again() {
    let (logs, _guard) = Logs::collect(Level::WARN);
    let rig = linked_person().await;
    rig.leaves(PERSON).await;
    let left_at = rig.fakes.clock.now();
    rig.fakes.clock.advance(-HOUR);
    rig.later(0).await;
    assert_eq!(rig.counting().await, [(PERSON, left_at)]);
    assert!(!logs.text().contains("start again"));
    // More than that does, and the log says so.
    rig.later(-HOUR - 1).await;
    assert_eq!(rig.counting().await, [(PERSON, rig.fakes.clock.now())]);
    assert!(logs.text().contains("start again"), "{}", logs.text());
}

impl Rig {
    async fn is_stored(&self) -> bool {
        self.tables(PERSON).await.contains(&"members".to_owned())
    }

    /// What a new start of the bot does not remember.
    fn forget_runs(&self) {
        *self.roles.last_runs.lock().unwrap() = LastRuns::default();
    }

    async fn summary(&self) -> String {
        let ask = from(command_json(officers::SUMMARY), OFFICER, &[OFFICER_ROLE]);
        self.press(&ask).await.unwrap();
        self.last_response().1
    }
}

/// The bot stops every day for `off` seconds, and starts with a clock that is `behind` for a few
/// minutes. Returns after how many days the person was deleted, if that was within 120.
async fn days_until_deleted(off: i64, behind: i64) -> (Rig, Option<i64>) {
    const STEP: i64 = 3 * HOUR;
    let rig = linked_person().await;
    rig.leaves(PERSON).await;
    let mut passed = 0;
    for _ in 0..120 {
        for _ in 0..(DAY - off) / STEP {
            rig.later(STEP).await;
            passed += STEP;
            if !rig.is_stored().await {
                return (rig, Some(passed / DAY));
            }
        }
        rig.fakes.clock.advance(off - behind);
        rig.forget_runs();
        for _ in 0..3 {
            rig.later(60).await;
        }
        rig.fakes.clock.advance(behind);
        passed += off + 180;
    }
    rig.later(0).await;
    (rig, None)
}

#[tokio::test]
async fn daily_restarts_delay_nothing() {
    for (off, behind) in [(300, 0), (300, 300), (300, HOUR), (3 * HOUR, 0)] {
        let (_, days) = days_until_deleted(off, behind).await;
        assert!(matches!(days, Some(30..=32)), "{off} {behind}: {days:?}");
    }
}

/// Then nobody is deleted, and officers can see why.
#[tokio::test]
async fn daily_long_outages_or_wrong_clocks_are_in_the_summary() {
    for (off, behind) in [(13 * HOUR, 0), (300, 40 * DAY)] {
        let (rig, days) = days_until_deleted(off, behind).await;
        assert_eq!(days, None, "{off} {behind}");
        let summary = rig.summary().await;
        assert!(summary.contains("bot will delete: 1\n"), "{summary}");
        assert!(summary.contains("the 30 days started again"), "{summary}");
    }
}

#[tokio::test]
async fn lists_that_often_fail_delay_nothing() {
    let mut rig = linked_person().await;
    let members = members(&mut rig);
    rig.leaves(PERSON).await;
    let mut hours = 0;
    while rig.is_stored().await {
        members.pages(if hours % 3 == 0 {
            Pages::Right
        } else {
            Pages::Fail
        });
        rig.later(HOUR).await;
        hours += 1;
        assert!(hours <= 32 * 24, "it takes too long");
    }
    assert!(hours >= 30 * 24, "{hours}");
}

#[tokio::test]
async fn the_summary_says_who_waits_and_why() {
    let reason = "The longest has been waiting";
    for (pages, one, expected) in [
        (Pages::Fail, None, "can't read the whole list"),
        (Pages::Empty, None, "can't read the whole list"),
        (Pages::Right, Some(Err(TEMPORARY)), "Discord does not say"),
    ] {
        let mut rig = linked_person().await;
        let members = members(&mut rig);
        assert!(rig.summary().await.contains("bot will delete: 0\n"));
        rig.leaves(PERSON).await;
        let left_at = rig.fakes.clock.now();
        members.pages(pages);
        members.one(one);
        rig.pass(59 * DAY).await;
        let summary = rig.summary().await;
        assert!(summary.contains("bot will delete: 1\n"), "{summary}");
        assert!(!summary.contains(reason), "{summary}");
        rig.pass(2 * DAY).await;
        let summary = rig.summary().await;
        let since = format!("{reason} since <t:{left_at}:D>");
        assert!(summary.contains(&since), "{summary}");
        assert!(summary.contains(expected), "{summary}");
    }
}

/// A number from 0 to `below`, the same in every run.
fn random(state: &mut u64, below: i64) -> i64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    (*state >> 1).cast_signed() % below
}

/// Someone leaves and returns at random, while the bot is on or off, with failing lists and a clock
/// that may stand still while the bot is off. Returns how often they were deleted.
async fn random_life(seed: u64) -> usize {
    let mut rig = linked_person().await;
    rig.sql(|db| db.execute_batch("PRAGMA synchronous = OFF"))
        .await;
    let members = members(&mut rig);
    let mut state = seed;
    let mut random = |below| random(&mut state, below);
    let stands_still = random(2) == 0;
    let (mut deleted, mut hours) = (0, 0);
    let (mut is_here, mut left, mut returned) = (true, 0, 0);
    let (mut off, mut behind, mut wrong) = (0, 0, 0);
    while hours < 150 * 24 {
        hours += 1;
        if off > 0 {
            off -= 1;
            if stands_still {
                behind += HOUR;
            } else {
                rig.fakes.clock.advance(HOUR);
            }
            if off == 0 {
                rig.forget_runs();
                wrong = random(4);
            }
        } else {
            rig.fakes.clock.advance(HOUR);
            if wrong > 0 {
                wrong -= 1;
            } else {
                rig.fakes.clock.advance(behind);
                behind = 0;
            }
            if random(300) == 0 {
                off = 1 + random(40);
            }
        }
        let is_seen = off == 0 && random(10) > 0;
        if is_here && random(60) == 0 {
            is_here = false;
            // The bot cannot know of a short visit that it did not see.
            if is_seen || hours - returned > 24 {
                left = hours;
            }
            if is_seen {
                rig.leaves(PERSON).await;
            } else {
                rig.leave(PERSON);
            }
        } else if !is_here && random(900) == 0 {
            is_here = true;
            returned = hours;
            if is_seen {
                rig.rejoins(PERSON).await;
            } else {
                rig.join(PERSON, &[]);
            }
        }
        if off > 0 {
            continue;
        }
        members.pages(if random(7) == 0 {
            Pages::Fail
        } else {
            Pages::Right
        });
        rig.later(0).await;
        if !rig.is_stored().await {
            assert!(!is_here, "{seed}: deleted while in the server");
            let kept = hours - left;
            assert!(kept >= 30 * 24, "{seed}: deleted after {kept} hours");
            deleted += 1;
            rig.link(PERSON, "m-1", true).await;
        }
    }
    deleted
}

async fn random_lives(seeds: [u64; 4]) {
    let mut deleted = 0;
    for seed in seeds {
        deleted += random_life(seed * 0x9E37_79B9).await;
    }
    assert!(
        deleted > 0,
        "this shows something only if someone is deleted"
    );
}

#[tokio::test]
async fn nobody_is_deleted_sooner_than_30_days_whatever_happens() {
    random_lives([1, 2, 3, 4]).await;
}

#[tokio::test]
async fn nobody_is_deleted_sooner_than_30_days_with_other_dice() {
    random_lives([5, 6, 7, 8]).await;
}
