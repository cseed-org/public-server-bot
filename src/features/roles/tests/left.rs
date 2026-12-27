//! People who left the server: what is stored about them is deleted after 30 days.

use super::*;
use crate::features::roles::left::{COMPARE_EVERY, FORGET_EVERY, KEEP, forget_left};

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
}

impl Members {
    fn pages(&self, pages: Pages) {
        *self.pages.lock().unwrap() = pages;
    }

    fn one(&self, answer: Option<Result<(), SendError>>) {
        *self.one.lock().unwrap() = answer;
    }
}

impl ServerMembers for Members {
    fn fetch(&self, person: Id<UserMarker>) -> Boxed<'_, Result<Option<Member>, SendError>> {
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
    rig.later(KEEP - FORGET_EVERY).await;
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
    rig.later(29 * DAY).await;
    rig.rejoins(PERSON).await;
    assert_eq!(rig.tables(PERSON).await, ["members", "verification_met"]);
    rig.later(2 * DAY).await;
    assert_eq!(rig.tables(PERSON).await, ["members", "verification_met"]);
    // Leaving again starts another 30 days.
    rig.leaves(PERSON).await;
    rig.later(KEEP - FORGET_EVERY).await;
    assert!(rig.tables(PERSON).await.contains(&"members".to_owned()));
    rig.later(FORGET_EVERY).await;
    assert_eq!(rig.tables(PERSON).await, ["verification_met"]);
}

#[tokio::test]
async fn someone_who_returns_on_day_31_starts_afresh() {
    let rig = linked_person().await;
    rig.leaves(PERSON).await;
    rig.later(31 * DAY).await;
    rig.rejoins(PERSON).await;
    assert_eq!(rig.tables(PERSON).await, ["verification_met"]);
    // The membership is free, also for another account.
    rig.link(OTHER, "m-1", true).await;
    rig.link(PERSON, "m-2", true).await;
    rig.later(31 * DAY).await;
    assert_eq!(rig.tables(PERSON).await, ["members", "verification_met"]);
}

#[tokio::test]
async fn a_return_that_the_bot_missed_is_noticed_before_deleting() {
    // The bot is off from the leave until after day 30. The list is unusable, or not.
    for pages in [Pages::Right, Pages::Fail] {
        let mut rig = linked_person().await;
        let members = members(&mut rig);
        rig.leaves(PERSON).await;
        rig.join(PERSON, &[]);
        members.pages(pages.clone());
        rig.later(31 * DAY).await;
        assert_eq!(
            rig.tables(PERSON).await,
            ["members", "verification_met"],
            "{pages:?}"
        );
    }
}

#[tokio::test]
async fn an_older_leave_does_not_shorten_a_later_one() {
    let rig = linked_person().await;
    rig.leaves(PERSON).await;
    // They come back and leave again, and the bot sees only the second leave.
    rig.fakes.clock.advance(20 * DAY);
    rig.leaves(PERSON).await;
    rig.later(20 * DAY).await;
    assert!(rig.tables(PERSON).await.contains(&"members".to_owned()));
    rig.later(10 * DAY).await;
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
    for _ in 0..29 {
        rig.later(DAY).await;
        assert_eq!(rig.counting().await, [(PERSON, noticed)]);
    }
    rig.later(DAY).await;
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
        rig.later(KEEP).await;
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
        rig.fakes.clock.advance(KEEP);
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
    rig.fakes.clock.advance(KEEP);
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
    rig.leaves(PERSON).await;
    rig.later(KEEP).await;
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
        matches!(&edits[..], [Effect::OfficerEdit(_, message)] if *message == messages::redacted(1)),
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
    rig.leaves(PERSON).await;
    rig.later(KEEP).await;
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
    rig.leaves(OFFICER).await;
    rig.later(KEEP).await;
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
    rig.later(KEEP).await;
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
    rig.later(0).await;
    rig.later(KEEP).await;
    assert_eq!(rig.tables(PERSON).await, ["verification_met"]);
}
