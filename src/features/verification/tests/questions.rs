//! What the bot asks the website about accounts: after a start with an empty database, and when
//! someone joins.

use super::*;
use crate::outbound::Linked;

const HOLDERS: &str = "SELECT count(*) FROM members";
const NEVER: SendError = SendError::Refused("synthetic");

impl Bot {
    /// The website has stored this account.
    fn stored(&self, who: u64, membership: &str) {
        let mut links = self.fakes.world.links.lock().unwrap();
        links.insert(Id::new(who), membership.into());
    }

    fn asked(&self) -> Vec<Vec<u64>> {
        let questions = self.fakes.world.questions.lock().unwrap().clone();
        let ids = |people: Vec<Person>| people.into_iter().map(Id::get).collect();
        questions.into_iter().map(ids).collect()
    }

    fn silence(&mut self, error: SendError) {
        self.fakes.context.member_lookup = Arc::new(Broken(error));
    }

    fn answer_again(&mut self) {
        self.fakes.context.member_lookup = self.fakes.world.clone();
    }

    /// The first start is over, and then someone joins.
    async fn joins(&mut self, member: Member) {
        self.fakes.world.join(member.clone());
        self.send(joined(&member)).await.0.unwrap();
    }

    async fn after(&mut self, seconds: i64) -> Vec<Effect> {
        self.fakes.clock.advance(seconds);
        self.round().await
    }

    /// Lets this much time pass with a round every minute.
    async fn minutes(&mut self, minutes: i64) -> Vec<Effect> {
        let mut effects = Vec::new();
        for _ in 0..minutes {
            effects.extend(self.after(60).await);
        }
        effects
    }

    async fn started() -> Self {
        let mut bot = Self::new();
        bot.round().await;
        bot.fakes.clock.advance(60);
        bot
    }
}

// ---- Someone joins ----

#[tokio::test]
async fn someone_the_bot_knows_gets_the_role_on_joining() {
    let mut bot = Bot::started().await;
    bot.run("INSERT INTO members VALUES (401, 'm-1', 0)").await;
    bot.joins(newcomer(401, 60)).await;
    let effects = bot.round().await;
    assert_eq!(roles_given(&effects), 1);
    assert_eq!(bot.asked(), [[0; 0]; 0]);
    assert_eq!(bot.days(5).await, [], "no invitation");
    assert_eq!(roles_given(&bot.fakes.world.effects()), 1);
}

#[tokio::test]
async fn someone_only_the_website_knows_gets_the_role_and_a_link() {
    let mut bot = Bot::started().await;
    bot.stored(401, "m-1");
    bot.joins(newcomer(401, 60)).await;
    assert_eq!(roles_given(&bot.round().await), 1);
    let linked = "SELECT count(*) FROM members WHERE discord_id = 401 AND membership_id = 'm-1'";
    assert_eq!(bot.number(linked).await, 1);
    assert_eq!(bot.asked(), [[401]]);
    // Again, now without the website.
    bot.silence(NEVER);
    bot.send(left(401)).await.0.unwrap();
    bot.fakes.clock.advance(DAY);
    bot.joins(newcomer(401, DAY)).await;
    assert_eq!(roles_given(&bot.round().await), 1);
    assert_eq!(bot.days(5).await, [], "no invitation");
}

/// Also someone who was invited before, and whose data the bot deleted after they left.
#[tokio::test]
async fn someone_who_was_invited_before_gets_the_role_too() {
    let mut bot = Bot::new();
    bot.invited(401).await;
    bot.send(left(401)).await.0.unwrap();
    bot.run("DELETE FROM verification_people").await;
    bot.stored(401, "m-1");
    bot.fakes.clock.advance(40 * DAY);
    bot.joins(newcomer(401, 40 * DAY)).await;
    assert_eq!(roles_given(&bot.round().await), 1);
}

#[tokio::test]
async fn someone_the_website_does_not_know_is_invited_at_once() {
    let mut bot = Bot::started().await;
    bot.joins(newcomer(401, 60)).await;
    assert_eq!(messages(&bot.round().await), invite(401));
    bot.days(5).await;
    bot.restart();
    assert_eq!(bot.days(5).await, []);
    assert_eq!(bot.asked(), [[401]], "one question is enough");
}

#[tokio::test]
async fn while_the_website_is_silent_the_invitation_waits_ten_minutes() {
    let mut bot = Bot::started().await;
    bot.stored(401, "m-1");
    bot.silence(BROKEN);
    bot.joins(newcomer(401, 60)).await;
    bot.round().await;
    assert_eq!(messages(&bot.minutes(5).await), []);
    bot.answer_again();
    let effects = bot.minutes(3).await;
    assert_eq!((roles_given(&effects), messages(&effects)), (1, vec![]));

    bot.stored(402, "m-2");
    bot.silence(BROKEN);
    bot.joins(newcomer(402, 9 * 60)).await;
    assert_eq!(messages(&bot.minutes(9).await), []);
    assert_eq!(messages(&bot.minutes(2).await), invite(402));
    // It is still asked, and the role comes in the end.
    assert_eq!(roles_given(&bot.minutes(30).await), 0);
    bot.answer_again();
    let effects = bot.minutes(3).await;
    assert_eq!((roles_given(&effects), messages(&effects)), (1, vec![]));
}

/// As long as the website does not have the route.
#[tokio::test]
async fn a_refusal_holds_no_invitation_back() {
    let mut bot = Bot::started().await;
    bot.stored(401, "m-1");
    bot.silence(NEVER);
    bot.joins(newcomer(401, 60)).await;
    assert_eq!(messages(&bot.round().await), invite(401));
    bot.fakes.clock.advance(60);
    bot.joins(newcomer(402, 120)).await;
    assert_eq!(messages(&bot.round().await), invite(402));
    bot.answer_again();
    bot.minutes(60).await;
    assert_eq!(bot.asked(), [[0; 0]; 0], "too early");
    assert_eq!(roles_given(&bot.after(5 * 60 * 60).await), 1);
    assert_eq!(bot.asked(), [[401, 402]]);
}

#[tokio::test]
async fn the_role_comes_when_join_screening_ends() {
    let mut bot = Bot::started().await;
    bot.run("INSERT INTO members VALUES (401, 'm-1', 0)").await;
    bot.stored(402, "m-2");
    for who in [401, 402] {
        let mut pending = newcomer(who, 60);
        pending.pending = true;
        bot.joins(pending).await;
    }
    assert_eq!(roles_given(&bot.minutes(90).await), 0);
    for who in [401, 402] {
        bot.fakes.world.join(newcomer(who, 60));
        bot.send(updated(&newcomer(who, 60))).await.0.unwrap();
    }
    let effects = bot.round().await;
    assert_eq!((roles_given(&effects), messages(&effects)), (2, vec![]));
}

#[tokio::test]
async fn nobody_asks_about_bots_or_about_someone_who_joins_with_the_role() {
    let mut bot = Bot::started().await;
    let mut other_bot = newcomer(401, 60);
    other_bot.user.bot = true;
    let mut verified = newcomer(402, 60);
    verified.roles.push(Id::new(MEMBER_ROLE));
    for member in [other_bot, verified] {
        bot.stored(member.user.id.get(), "m-1");
        bot.joins(member).await;
    }
    assert_eq!(roles_given(&bot.minutes(5).await), 0);
    assert_eq!(bot.asked(), [[0; 0]; 0]);
}

#[tokio::test]
async fn practice_mode_gives_no_role_until_it_is_over() {
    let mut bot = Bot::with(Fakes::with_practice_mode(true));
    bot.round().await;
    bot.fakes.clock.advance(60);
    bot.run("INSERT INTO members VALUES (401, 'm-1', 0)").await;
    bot.stored(402, "m-2");
    for who in [401, 402] {
        bot.joins(newcomer(who, 60)).await;
    }
    bot.minutes(5).await;
    assert_eq!(bot.fakes.world.effects(), []);
    bot.restart();
    let effects = bot.after(DAY).await;
    assert_eq!((roles_given(&effects), messages(&effects)), (2, vec![]));
}

#[tokio::test]
async fn a_membership_of_another_account_changes_nothing() {
    let mut bot = Bot::started().await;
    bot.run("INSERT INTO members VALUES (402, 'm-1', 0)").await;
    bot.stored(401, "m-1");
    bot.joins(newcomer(401, 60)).await;
    let effects = bot.round().await;
    assert_eq!(roles_given(&effects), 0);
    assert_eq!(notices(&effects), [""; 0]);
    assert_eq!(messages(&effects), invite(401));
    let unchanged = "SELECT count(*) FROM members WHERE discord_id = 402 AND linked_at = 0";
    assert_eq!(
        (bot.number(unchanged).await, bot.number(HOLDERS).await),
        (1, 1)
    );
}

/// Someone leaves, or officers delete their data, while the website is asked.
struct Leaves(Arc<FakeWorld>, Store);

impl MemberLookup for Leaves {
    fn find<'a>(&'a self, _: &'a SecretString) -> Boxed<'a, Result<Option<String>, SendError>> {
        Box::pin(async { Ok(None) })
    }

    fn existing<'a>(&'a self, _: &'a [String]) -> Boxed<'a, Result<Existing, SendError>> {
        Box::pin(async { Ok(Existing::default()) })
    }

    fn display_name<'a>(&'a self, _: &'a str) -> Boxed<'a, Result<Option<String>, SendError>> {
        Box::pin(async { Ok(None) })
    }

    fn linked<'a>(&'a self, accounts: &'a [Person]) -> Boxed<'a, Result<Vec<Linked>, SendError>> {
        Box::pin(async move {
            let who = accounts[0];
            self.1.call(move |db| codes::left(db, who)).await.unwrap();
            self.0.linked(accounts).await
        })
    }
}

#[tokio::test]
async fn nothing_is_stored_about_someone_who_leaves_meanwhile() {
    let mut bot = Bot::started().await;
    let store = bot.fakes.context.store.clone();
    bot.fakes.context.member_lookup = Arc::new(Leaves(bot.fakes.world.clone(), store));
    bot.stored(401, "m-1");
    bot.joins(newcomer(401, 60)).await;
    assert_eq!(roles_given(&bot.round().await), 0);
    assert_eq!(bot.asked(), [[401]]);
    // This one leaves before the question.
    bot.stored(402, "m-2");
    bot.joins(newcomer(402, 60)).await;
    bot.send(left(402)).await.0.unwrap();
    bot.minutes(5).await;
    assert_eq!(bot.asked(), [[401]]);
    assert_eq!(bot.number(HOLDERS).await, 0);
}

#[tokio::test]
async fn many_joins_are_asked_about_a_hundred_at_a_time() {
    let mut bot = Bot::started().await;
    for who in 1001..=1250 {
        bot.joins(newcomer(who, 60)).await;
    }
    for asked in [100, 200, 250, 250] {
        bot.round().await;
        let people: std::collections::BTreeSet<_> = bot.asked().concat().into_iter().collect();
        assert_eq!(people.len(), asked);
    }
    assert_eq!(bot.asked().len(), 3);
}

#[tokio::test]
async fn a_question_survives_a_restart() {
    let mut bot = Bot::started().await;
    bot.stored(401, "m-1");
    bot.silence(BROKEN);
    bot.joins(newcomer(401, 60)).await;
    bot.round().await;
    bot.restart();
    bot.answer_again();
    let effects = bot.round().await;
    assert_eq!((roles_given(&effects), messages(&effects)), (1, vec![]));
}

#[tokio::test]
async fn whoever_joined_while_the_bot_was_off_gets_the_role() {
    let mut bot = Bot::started().await;
    bot.run("INSERT INTO members VALUES (401, 'm-1', 0)").await;
    bot.stored(402, "m-2");
    for who in [401, 402] {
        bot.fakes.world.join(newcomer(who, 60));
    }
    bot.restart();
    let effects = bot.round().await;
    assert_eq!((roles_given(&effects), messages(&effects)), (2, vec![]));
}

/// Also when officers' deletion of their data took the invitation along.
#[tokio::test]
async fn whoever_was_met_long_ago_and_returned_while_the_bot_was_off_gets_the_role() {
    let mut bot = Bot::new();
    bot.invited(401).await;
    bot.stored(401, "m-1");
    bot.send(left(401)).await.0.unwrap();
    bot.forget(401).await;
    bot.days(40).await;
    bot.fakes.clock.advance(60);
    bot.fakes.world.join(newcomer(401, 40 * DAY + 90));
    bot.restart();
    assert_eq!(roles_given(&bot.round().await), 1);
}

/// It is not known whether officers took their role.
#[tokio::test]
async fn whoever_returned_before_this_version_gets_nothing() {
    let mut bot = Bot::new();
    bot.run(
        "INSERT INTO verification_marks VALUES ('first_start', 1799000000);
         INSERT INTO members VALUES (401, 'm-1', 1799000000);",
    )
    .await;
    bot.stored(402, "m-2");
    for who in [401, 402] {
        bot.fakes.world.join(newcomer(who, -60));
    }
    bot.days(2).await;
    bot.restart();
    bot.days(2).await;
    assert_eq!(roles_given(&bot.fakes.world.effects()), 0);
    assert_eq!(bot.asked(), [[0; 0]; 0]);
}

/// The fake world does not change the member, so everyone here looks as if officers took it.
#[tokio::test]
async fn a_role_that_officers_took_is_not_given_back() {
    let mut bot = Bot::started().await;
    bot.run("INSERT INTO members VALUES (402, 'm-2', 0)").await;
    bot.stored(403, "m-3");
    for who in [402, 403] {
        bot.joins(newcomer(who, 60)).await;
    }
    assert_eq!(roles_given(&bot.round().await), 2);
    // Discord repeats an event, and the list of members is read again.
    for who in [402, 403] {
        bot.send(joined(&newcomer(who, 60))).await.0.unwrap();
    }
    bot.restart();
    bot.days(2).await;
    for who in [402, 403] {
        bot.send(joined(&newcomer(who, 60))).await.0.unwrap();
    }
    bot.days(2).await;
    assert_eq!(roles_given(&bot.fakes.world.effects()), 2);
}

impl Bot {
    /// Officers give someone the role and take it again.
    async fn officers_change_their_mind(&self, member: &Member) {
        let mut verified = member.clone();
        verified.roles.push(Id::new(MEMBER_ROLE));
        for member in [&verified, member] {
            self.fakes.world.join(member.clone());
            self.send(updated(member)).await.0.unwrap();
        }
    }
}

#[tokio::test]
async fn nor_is_one_that_officers_gave_and_took_before_the_bot_could_give_it() {
    let mut bot = Bot::started().await;
    bot.run("INSERT INTO members VALUES (401, 'm-1', 0), (403, 'm-3', 0)")
        .await;
    bot.stored(402, "m-2");
    bot.silence(BROKEN);
    // The first is in join screening, and the website does not answer about the second.
    let mut pending = newcomer(401, 60);
    pending.pending = true;
    bot.joins(pending.clone()).await;
    bot.joins(newcomer(402, 60)).await;
    bot.round().await;
    bot.officers_change_their_mind(&pending).await;
    bot.fakes.world.join(newcomer(401, 60));
    bot.officers_change_their_mind(&newcomer(402, 60)).await;
    // The bot missed that the third one joined.
    bot.officers_change_their_mind(&newcomer(403, 60)).await;
    bot.answer_again();
    bot.minutes(5).await;
    bot.restart();
    bot.days(2).await;
    assert_eq!(roles_given(&bot.fakes.world.effects()), 0);
}

#[tokio::test]
async fn an_old_event_does_nothing_after_a_deletion_but_a_return_does() {
    let mut bot = Bot::started().await;
    bot.stored(401, "m-1");
    bot.joins(newcomer(401, 60)).await;
    assert_eq!(roles_given(&bot.round().await), 1);
    bot.forget(401).await;
    bot.send(joined(&newcomer(401, 60))).await.0.unwrap();
    assert_eq!(roles_given(&bot.minutes(5).await), 0);
    bot.restart();
    bot.days(2).await;
    assert_eq!(roles_given(&bot.fakes.world.effects()), 1);
    assert_eq!(bot.number(HOLDERS).await, 0);

    bot.send(left(401)).await.0.unwrap();
    bot.fakes.clock.advance(60);
    bot.joins(newcomer(401, 2 * DAY + 400)).await;
    assert_eq!(roles_given(&bot.round().await), 1);
}

// ---- A start with an empty database ----

fn holder(who: u64) -> Member {
    member(who, &[MEMBER_ROLE])
}

fn told(found: &str, others: &str) -> String {
    format!(
        "The bot started with an empty database. It found the {found} with the Member role \
         again.{others}"
    )
}

#[tokio::test]
async fn an_empty_database_gets_the_links_back_once() {
    let mut bot = Bot::new();
    for who in 401..=406 {
        bot.fakes.world.join(holder(who));
    }
    let mut other_bot = holder(407);
    other_bot.user.bot = true;
    bot.fakes.world.join(other_bot);
    for (who, membership) in [(401, "m-1"), (402, "m-2"), (403, "m-3"), (400, "m-9")] {
        bot.stored(who, membership);
    }
    let effects = bot.round().await;
    let others = " For 3 others the bot could not restore a link, for example because officers \
                  gave them the role.";
    assert_eq!(notices(&effects), [told("memberships of 3 people", others)]);
    assert_eq!(bot.asked(), [[401, 402, 403, 404, 405, 406]]);
    assert_eq!(bot.number(HOLDERS).await, 3);
    bot.fakes.world.join(holder(408));
    bot.days(2).await;
    bot.restart();
    bot.days(2).await;
    assert_eq!(bot.asked().len(), 1);
    assert_eq!(bot.fakes.world.effects().len(), 1, "no role, no invitation");
}

#[tokio::test]
async fn the_notice_counts_one_person_right() {
    let one_other = " For 1 other the bot could not restore a link, for example because officers \
                     gave them the role.";
    for (people, stored, found, others) in [
        (1, 1, "membership of 1 person", ""),
        (2, 1, "membership of 1 person", one_other),
        (1, 0, "memberships of 0 people", one_other),
    ] {
        let mut bot = Bot::new();
        for who in 1..=people {
            bot.fakes.world.join(holder(who));
        }
        for who in 1..=stored {
            bot.stored(who, "m-1");
        }
        assert_eq!(notices(&bot.round().await), [told(found, others)]);
    }
}

#[tokio::test]
async fn without_anyone_with_the_role_there_is_nothing_to_tell() {
    let mut bot = Bot::new();
    bot.days(2).await;
    assert_eq!(bot.asked(), [[0; 0]; 0]);
    assert_eq!(bot.fakes.world.effects(), []);
}

#[tokio::test]
async fn a_database_from_before_reads_nothing_back() {
    let mut bot = Bot::new();
    bot.run("INSERT INTO verification_marks VALUES ('first_start', 1799000000)")
        .await;
    bot.fakes.world.join(holder(401));
    bot.stored(401, "m-1");
    bot.days(2).await;
    assert_eq!(bot.asked(), [[0; 0]; 0]);
    assert_eq!(bot.fakes.world.effects(), []);
}

#[tokio::test]
async fn reading_back_goes_on_after_a_restart_and_a_missing_route() {
    let mut bot = Bot::new();
    for who in 1001..=1250 {
        bot.fakes.world.join(holder(who));
        bot.stored(who, &format!("m-{who}"));
    }
    bot.silence(NEVER);
    bot.minutes(5).await;
    bot.answer_again();
    assert_eq!(notices(&bot.after(6 * 60 * 60).await), [""; 0]);
    assert_eq!(bot.number(HOLDERS).await, 100);
    bot.restart();
    let effects = bot.minutes(5).await;
    assert_eq!(
        notices(&effects),
        [told("memberships of 250 people", "")],
        "the people from before the restart count too"
    );
    assert_eq!(bot.asked().len(), 3);
}

/// The list is read again if a page of it failed. Nobody is counted twice.
#[tokio::test]
async fn the_notice_waits_until_the_whole_list_was_read() {
    let mut bot = Bot::new();
    for who in 1..=1500 {
        bot.fakes.world.join(holder(who));
    }
    bot.fakes.context.members = Arc::new(FirstPage(bot.fakes.world.clone()));
    assert_eq!(notices(&bot.minutes(4).await), [""; 0]);
    bot.fakes.context.members = bot.fakes.world.clone();
    let others = " For 1500 others the bot could not restore a link, for example because \
                  officers gave them the role.";
    assert_eq!(
        notices(&bot.minutes(30).await),
        [told("memberships of 0 people", others)]
    );
    assert_eq!(bot.asked().concat().len(), 1500);
}

#[tokio::test]
async fn a_deletion_during_the_reading_stands() {
    let mut bot = Bot::new();
    for who in 1..=1001 {
        bot.fakes.world.join(holder(who));
    }
    bot.stored(1, "m-1");
    bot.fakes.context.members = Arc::new(FirstPage(bot.fakes.world.clone()));
    bot.round().await;
    assert_eq!(bot.number(HOLDERS).await, 1);
    bot.forget(1).await;
    bot.fakes.context.members = bot.fakes.world.clone();
    assert_eq!(notices(&bot.minutes(20).await).len(), 1);
    assert_eq!(bot.number(HOLDERS).await, 0);
}

/// Discord answers only the first question about the list.
struct FirstPage(Arc<FakeWorld>);

impl crate::outbound::ServerMembers for FirstPage {
    fn fetch(&self, member: Person) -> Boxed<'_, Result<Option<Member>, SendError>> {
        self.0.fetch(member)
    }

    fn page(&self, after: Option<Person>) -> Boxed<'_, Result<Vec<Member>, SendError>> {
        if after.is_some() {
            return Box::pin(async { Err(BROKEN) });
        }
        self.0.page(after)
    }
}

#[tokio::test]
async fn in_practice_mode_the_links_come_back_and_the_notice_waits() {
    let mut bot = Bot::with(Fakes::with_practice_mode(true));
    bot.fakes.world.join(holder(401));
    bot.stored(401, "m-1");
    bot.minutes(5).await;
    assert_eq!(bot.number(HOLDERS).await, 1);
    assert_eq!(bot.fakes.world.effects(), []);
    bot.restart();
    let effects = bot.minutes(5).await;
    assert_eq!(notices(&effects), [told("membership of 1 person", "")]);
}

/// Only the kind of trouble, and never whose account it was.
#[tokio::test]
async fn a_failed_question_is_logged_without_ids() {
    let (logs, _guard) = Logs::collect(tracing::Level::DEBUG);
    let mut bot = Bot::started().await;
    bot.silence(NEVER);
    bot.joins(newcomer(987_654_321, 60)).await;
    bot.round().await;
    let logs = logs.text();
    assert!(logs.contains("later about accounts: synthetic"), "{logs}");
    assert!(!logs.contains("987654321"), "{logs}");
}
