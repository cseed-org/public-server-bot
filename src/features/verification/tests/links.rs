//! The accounts that the bot sends to the website's membership list.

use super::*;
use crate::{
    outbound::{AccountList, MemberAccount},
    testing::http::{self, FakeHttp},
};

/// Membership, account and username.
type Saved = (String, u64, String);

const NOBODY: [Saved; 0] = [];
const LINKED: &str = "INSERT INTO members VALUES (400, 'm-1', 0)";

impl AccountList for Broken {
    fn save<'a>(&'a self, _: &'a [MemberAccount]) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async { Err(self.0) })
    }
}

impl Bot {
    /// With the website's secret for this set up.
    fn linking(fakes: Fakes) -> Self {
        let mut bot = Self::with(fakes);
        bot.feature = linking_feature();
        bot
    }

    fn restart_linking(&mut self, practice_mode: bool) {
        self.restart_with(practice_mode);
        self.feature = linking_feature();
    }

    fn break_links(&mut self, error: SendError) {
        let mut senders = senders(&self.fakes.world);
        senders.accounts = Arc::new(Broken(error));
        self.use_senders(senders);
    }

    fn rename(&self, who: u64, name: &str) {
        let mut member = member(who, &[MEMBER_ROLE]);
        member.user.name = name.into();
        self.fakes.world.join(member);
    }
}

fn linking_feature() -> Verification {
    feature_with(Some(Links::default()))
}

/// What reached the website.
fn saved(effects: &[Effect]) -> Vec<Saved> {
    let saved = effects.iter().filter_map(|effect| match effect {
        Effect::Accounts(accounts) => Some(accounts.clone()),
        _ => None,
    });
    saved.flatten().collect()
}

fn account(name: &str) -> Saved {
    ("m-1".into(), PERSON, name.into())
}

#[tokio::test]
async fn an_account_is_sent_after_the_person_has_verified() {
    let mut bot = Bot::linking(Fakes::new());
    assert_eq!(saved(&bot.round().await), NOBODY);
    let code = mailed(&bot.email(PERSON, EMAIL).await).unwrap().1;
    bot.code(PERSON, wrong(&code)).await;
    assert_eq!(saved(&bot.round().await), NOBODY);
    let answered = bot.code(PERSON, &code).await;
    assert_eq!(saved(&answered), NOBODY, "nobody waits for the website");
    assert_eq!(saved(&bot.round().await), [account("user-400")]);
    assert_eq!(saved(&bot.round().await), NOBODY);
}

#[tokio::test]
async fn without_the_secret_nothing_is_sent() {
    let mut bot = Bot::new();
    bot.run(LINKED).await;
    assert_eq!(saved(&bot.round().await), NOBODY);
    bot.run("DELETE FROM members").await;
    let code = mailed(&bot.email(PERSON, EMAIL).await).unwrap().1;
    assert_eq!(roles_given(&bot.code(PERSON, &code).await), 1);
    assert_eq!(saved(&bot.round().await), NOBODY);
}

#[tokio::test]
async fn everyone_who_verified_before_is_sent_a_few_at_a_time() {
    let mut bot = Bot::linking(Fakes::new());
    // Person 460 has left the server, and 400 has not verified.
    bot.run(
        "WITH RECURSIVE people(id) AS
             (SELECT 401 UNION ALL SELECT id + 1 FROM people WHERE id < 460)
         INSERT INTO members SELECT id, 'm-' || id, 0 FROM people",
    )
    .await;
    for who in 401..460 {
        bot.rename(who, &format!("name{who}"));
    }
    let mut all = Vec::new();
    for expected in [25, 25, 9, 0] {
        let sent = saved(&bot.round().await);
        assert_eq!(sent.len(), expected);
        all.extend(sent);
    }
    let everyone = (401..460).map(|who| (format!("m-{who}"), who, format!("name{who}")));
    assert_eq!(all, everyone.collect::<Vec<_>>());
}

/// The website refuses a whole request for one of these.
#[tokio::test]
async fn an_odd_username_does_not_keep_the_others_from_being_sent() {
    let mut bot = Bot::linking(Fakes::new());
    bot.run(
        "INSERT INTO members VALUES (401, 'm-1', 0), (402, 'm-2', 0), (403, 'm-3', 0),
             (404, 'm-4', 0), (405, 'm-5', 0)",
    )
    .await;
    let longest = "\u{1F98A}".repeat(32);
    bot.rename(401, "");
    bot.rename(402, "line\nbreak");
    bot.rename(403, &format!("{longest}x"));
    bot.rename(404, &longest);
    bot.rename(405, "x");
    let expected: [Saved; 2] = [
        ("m-4".into(), 404, longest),
        ("m-5".into(), 405, "x".into()),
    ];
    assert_eq!(saved(&bot.round().await), expected);
}

/// It takes 8 KB at most.
#[tokio::test]
async fn the_longest_names_and_ids_fit_in_one_request() {
    let server = FakeHttp::start(vec![("/links", 200, json!({"ok": true}))]).await;
    let accounts = Accounts::new(http::client(), server.url.clone(), "synthetic".into());
    let longest = MemberAccount {
        membership: "m".repeat(64),
        account: Id::new(u64::MAX),
        username: "\u{1F98A}".repeat(32),
    };
    let links = Links::default();
    for id in 1..=100 {
        links.put_back([(Id::new(id), String::new())].into(), 0);
    }
    let batch = vec![longest; links.take(0).len()];
    assert!(batch.len() > 1);
    accounts.save(&batch).await.unwrap();
    let sent = server.requests()[0].body.len();
    assert!(sent <= 8 * 1024, "{sent}");
}

#[tokio::test]
async fn a_new_username_is_sent_with_the_next_check() {
    let mut bot = Bot::linking(Fakes::new());
    bot.run(LINKED).await;
    assert_eq!(saved(&bot.round().await), [account("user-400")]);
    bot.rename(PERSON, "newname");
    bot.fakes.clock.advance(6 * 60 * 60 - 1);
    assert_eq!(saved(&bot.round().await), NOBODY);
    bot.fakes.clock.advance(1);
    assert_eq!(saved(&bot.round().await), [account("newname")]);
}

#[tokio::test]
async fn while_the_website_is_down_people_still_verify_and_are_sent_later() {
    let mut bot = Bot::linking(Fakes::new());
    bot.round().await;
    bot.break_links(BROKEN);
    let code = mailed(&bot.email(PERSON, EMAIL).await).unwrap().1;
    let answered = bot.code(PERSON, &code).await;
    assert_eq!(roles_given(&answered), 1);
    assert!(
        answer(&answered)
            .text
            .starts_with(&bot.feature.0.texts.verified)
    );
    bot.round().await;

    let working = senders(&bot.fakes.world);
    bot.use_senders(working);
    bot.fakes.clock.advance(5 * 60 - 1);
    assert_eq!(saved(&bot.round().await), NOBODY, "too early");
    bot.fakes.clock.advance(1);
    assert_eq!(saved(&bot.round().await), [account("user-400")]);
}

#[tokio::test]
async fn a_newer_username_wins_over_one_that_waits() {
    let mut bot = Bot::linking(Fakes::new());
    bot.run(LINKED).await;
    let links = bot.feature.0.links.as_ref().unwrap();
    bot.feature.link_soon(&member(PERSON, &[]).user);
    let old = links.take(0);
    let mut renamed = member(PERSON, &[]).user;
    renamed.name = "newname".into();
    bot.feature.link_soon(&renamed);
    links.put_back(old, 0);
    bot.feature.send_links(&bot.fakes.context).await.unwrap();
    assert_eq!(saved(&bot.fakes.world.effects()), [account("newname")]);
    bot.rename(PERSON, "newname");
    assert_eq!(saved(&bot.round().await), [account("newname")]);
}

#[tokio::test]
async fn what_the_website_refuses_waits_for_the_next_check() {
    let mut bot = Bot::linking(Fakes::new());
    bot.run(LINKED).await;
    bot.break_links(SendError::Refused("synthetic"));
    bot.round().await;
    let working = senders(&bot.fakes.world);
    bot.use_senders(working);
    bot.fakes.clock.advance(60 * 60);
    assert_eq!(saved(&bot.round().await), NOBODY);
    bot.fakes.clock.advance(5 * 60 * 60);
    assert_eq!(saved(&bot.round().await), [account("user-400")]);
}

#[tokio::test]
async fn practice_mode_sends_nothing_until_it_is_over() {
    let mut bot = Bot::linking(Fakes::with_practice_mode(true));
    bot.run(LINKED).await;
    assert_eq!(saved(&bot.round().await), NOBODY);
    bot.restart_linking(false);
    assert_eq!(saved(&bot.round().await), [account("user-400")]);
}

#[tokio::test]
async fn an_account_that_officers_deleted_meanwhile_is_not_sent() {
    let mut bot = Bot::linking(Fakes::new());
    bot.round().await;
    let code = mailed(&bot.email(PERSON, EMAIL).await).unwrap().1;
    bot.code(PERSON, &code).await;
    bot.run("DELETE FROM members").await;
    let effects = bot.round().await;
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Accounts(_))),
        "{effects:?}"
    );
    // Nor with the regular check, and they cannot verify again while they have the role.
    bot.rename(PERSON, "user-400");
    bot.fakes.clock.advance(6 * 60 * 60);
    assert_eq!(saved(&bot.round().await), NOBODY);
    let again = bot.email(PERSON, EMAIL).await;
    assert_eq!(answer(&again).text, bot.feature.0.texts.already_verified);
}

#[tokio::test]
async fn usernames_are_neither_logged_nor_stored() {
    let (logs, _guard) = Logs::collect(tracing::Level::DEBUG);
    let mut bot = Bot::linking(Fakes::new());
    bot.run(LINKED).await;
    bot.rename(PERSON, "syntheticname");
    bot.break_links(BROKEN);
    bot.round().await;
    let working = senders(&bot.fakes.world);
    bot.use_senders(working);
    bot.fakes.clock.advance(5 * 60);
    assert_eq!(saved(&bot.round().await), [account("syntheticname")]);
    let logs = logs.text();
    let failed = "Discord accounts will be sent to the website later: synthetic";
    assert!(logs.contains(failed), "{logs}");
    let dir = bot.fakes.dir.path();
    assert_eq!(privacy::leaks(&logs, dir, &["syntheticname"]), [""; 0]);
}
