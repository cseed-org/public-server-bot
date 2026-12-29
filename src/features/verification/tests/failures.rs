//! What happens when Discord does not take an answer, or the website refuses one entry of many.

use super::*;
use crate::outbound::{AccountList, InteractionReplies, Linked, MemberAccount};
use crate::testing::Logs;
use std::sync::atomic::{AtomicUsize, Ordering};
use tracing::Level;
use twilight_model::http::interaction::InteractionResponse;

const LATE: SendError = SendError::Refused("Discord stopped waiting for this answer");
const GONE: SendError = SendError::Refused("the message to change is gone");
const REJECTED: SendError = SendError::Refused("the website does not accept what the bot asked");

/// Discord's answers to a button or form.
#[derive(Default)]
struct Replies {
    respond: Option<SendError>,
    edit: Option<SendError>,
    /// How many edits work before `edit` fails.
    edits_first: Mutex<u32>,
}

impl InteractionReplies for Replies {
    fn respond<'a>(
        &'a self,
        _: &'a Interaction,
        _: &'a InteractionResponse,
    ) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async { self.respond.map_or(Ok(()), Err) })
    }

    fn edit<'a>(&'a self, _: &'a Interaction, _: &'a Outgoing) -> Boxed<'a, Result<(), SendError>> {
        let mut first = self.edits_first.lock().unwrap();
        let result = if *first > 0 { None } else { self.edit };
        *first = first.saturating_sub(1);
        Box::pin(async move { result.map_or(Ok(()), Err) })
    }
}

impl Bot {
    fn replies(&mut self, replies: Replies) {
        self.fakes.context.interactions = Arc::new(replies);
    }

    async fn form(&self, id: &str, value: &str) -> (Result<(), Failure>, Vec<Effect>) {
        let form = form(id, &[("value", value)]);
        self.send(Incoming::Interaction(Arc::new(form))).await
    }
}

fn edit_fails(error: SendError) -> Replies {
    Replies {
        edit: Some(error),
        ..Replies::default()
    }
}

const REQUESTS: &str = "SELECT count(*) FROM verification_requests";

#[tokio::test]
async fn a_code_is_sent_even_if_the_answer_cannot_be_shown() {
    for (error, expected) in [(GONE, Ok(())), (BROKEN, Err(Failure("synthetic")))] {
        let mut bot = Bot::new();
        bot.replies(edit_fails(error));
        let (result, effects) = bot.form("verification:email", EMAIL).await;
        assert_eq!(result, expected);
        assert!(mailed(&effects).is_some(), "{error}: {effects:?}");
        assert_eq!(bot.number(REQUESTS).await, 1);
    }
}

#[tokio::test]
async fn a_dismissed_answer_is_no_error() {
    let mut bot = Bot::new();
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    bot.replies(edit_fails(GONE));
    let (logs, _guard) = Logs::collect(Level::DEBUG);
    let (result, effects) = bot.form("verification:code", &code).await;
    assert_eq!(result, Ok(()));
    assert_eq!(roles_given(&effects), 1);
    let logs = logs.text();
    assert!(logs.contains("INFO"), "{logs}");
    assert!(!logs.contains("WARN") && !logs.contains("ERROR"), "{logs}");
}

#[tokio::test]
async fn a_failed_first_response_is_logged_with_the_age_of_the_interaction() {
    let mut bot = Bot::new();
    bot.replies(Replies {
        respond: Some(LATE),
        ..Replies::default()
    });
    // Five seconds old, by the time in its ID.
    let made = (1_800_000_000_000_u64 - 1_420_070_400_000 - 5000) << 22;
    let mut old_form = form("verification:email", &[("value", EMAIL)]);
    old_form.id = Id::new(made);
    let mut old_press = press("start");
    old_press.id = Id::new(made);
    for old in [old_form, old_press] {
        let (logs, _guard) = Logs::collect(Level::DEBUG);
        let (result, effects) = bot.send(Incoming::Interaction(Arc::new(old))).await;
        assert_eq!(result, Err(Failure::from(LATE)));
        assert_eq!(effects, []);
        let logs = logs.text();
        for part in [
            "the first response",
            "age_at_handler_ms=5000",
            "age_at_send_ms=5000",
        ] {
            assert!(logs.contains(part), "{part}: {logs}");
        }
    }
    assert_eq!(bot.number(REQUESTS).await, 0);
}

#[tokio::test]
async fn a_failure_is_kept_when_it_cannot_be_said_either() {
    // The lookup fails, and the edit that would say so.
    let mut bot = Bot::new();
    bot.fakes.context.member_lookup = Arc::new(Broken(REJECTED));
    let mut replies = edit_fails(BROKEN);
    replies.edits_first = Mutex::new(1);
    bot.replies(replies);
    let (result, _) = bot.form("verification:email", EMAIL).await;
    assert_eq!(result, Err(Failure::from(REJECTED)));

    // The work behind a button fails, and the edit that would say so.
    for error in [GONE, BROKEN] {
        let mut bot = Bot::new();
        bot.replies(edit_fails(error));
        bot.fakes.world.fail_with(Some(REJECTED));
        let (result, _) = bot.form("verification:code", "123456").await;
        assert_eq!(result, Err(Failure::from(REJECTED)), "{error}");
    }
}

/// A website that refuses every request with a certain entry in it, and counts them.
struct Picky {
    world: Arc<FakeWorld>,
    refuses: Option<u64>,
    requests: AtomicUsize,
}

impl Picky {
    /// `None` refuses every request.
    fn new(bot: &Bot, refuses: Option<u64>) -> Arc<Self> {
        Arc::new(Self {
            world: bot.fakes.world.clone(),
            refuses,
            requests: AtomicUsize::new(0),
        })
    }

    fn check(&self, mut accounts: impl Iterator<Item = u64>) -> Result<(), SendError> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        let bad = accounts.any(|account| self.refuses.is_none_or(|bad| bad == account));
        if bad { Err(REJECTED) } else { Ok(()) }
    }
}

impl AccountList for Picky {
    fn save<'a>(&'a self, accounts: &'a [MemberAccount]) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            self.check(accounts.iter().map(|one| one.account.get()))?;
            AccountList::save(&*self.world, accounts).await
        })
    }
}

impl MemberLookup for Picky {
    fn find<'a>(&'a self, email: &'a SecretString) -> Boxed<'a, Result<Option<String>, SendError>> {
        self.world.find(email)
    }

    fn display_name<'a>(&'a self, id: &'a str) -> Boxed<'a, Result<Option<String>, SendError>> {
        self.world.display_name(id)
    }

    fn linked<'a>(&'a self, accounts: &'a [Person]) -> Boxed<'a, Result<Vec<Linked>, SendError>> {
        Box::pin(async move {
            self.check(accounts.iter().map(|one| one.get()))?;
            self.world.linked(accounts).await
        })
    }
}

#[tokio::test]
async fn one_refused_account_does_not_keep_the_others_from_the_website() {
    for (refuses, sent) in [(Some(410), 24), (None, 0)] {
        let mut bot = Bot::new();
        bot.feature = feature_with(Some(Links::default()));
        for who in 400..425 {
            bot.fakes.world.join(member(who, &[MEMBER_ROLE]));
        }
        bot.run(
            "WITH RECURSIVE n(i) AS (SELECT 400 UNION ALL SELECT i + 1 FROM n WHERE i < 424)
             INSERT INTO members SELECT i, 'm-' || i, 0 FROM n",
        )
        .await;
        let website = Picky::new(&bot, refuses);
        let mut broken = senders(&bot.fakes.world);
        broken.accounts = website.clone();
        bot.use_senders(broken);
        let effects = bot.round().await;
        let saved: usize = effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Accounts(accounts) => Some(accounts.len()),
                _ => None,
            })
            .sum();
        assert_eq!(saved, sent);
        assert!(website.requests.load(Ordering::SeqCst) <= 20);
    }
}

#[tokio::test]
async fn one_refused_account_does_not_keep_the_others_from_an_answer() {
    for (refuses, given, waiting) in [(Some(402), 2, 0), (None, 0, 3)] {
        let mut bot = Bot::new();
        bot.round().await;
        bot.fakes.clock.advance(60);
        for who in 401..404 {
            let mut links = bot.fakes.world.links.lock().unwrap();
            links.insert(Id::new(who), format!("m-{who}"));
        }
        for who in 401..404 {
            let mut newcomer = member(who, &[]);
            let at = Timestamp::from_secs(bot.fakes.context.clock.now() - 30);
            newcomer.joined_at = Some(at.unwrap());
            bot.fakes.world.join(newcomer.clone());
            bot.send(joined(&newcomer)).await.0.unwrap();
        }
        let website = Picky::new(&bot, refuses);
        bot.fakes.context.member_lookup = website.clone();
        assert_eq!(roles_given(&bot.round().await), given);
        let questions = "SELECT count(*) FROM verification_questions";
        assert_eq!(bot.number(questions).await, waiting);
        assert!(website.requests.load(Ordering::SeqCst) <= 20);
    }
}
