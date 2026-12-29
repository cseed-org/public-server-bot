//! The feature against fakes: every button and form, the limits, restarts and failing services.

mod clock_and_texts;
mod links;
mod questions;

use super::*;
use crate::{
    error::SendError,
    features::custom_id,
    officer_channel::{Audience, ChannelPrivacy, NotPrivate, OfficerChannel},
    outbound::{
        Existing, Linked, Mail, MailSender, MemberLookup, NOT_SENT, Outbound, RoleAction, Senders,
    },
    store::Store,
    testing::{
        CHANNEL, Effect, FakeWorld, Fakes, Logs, PERSON,
        payloads::{button, command, form, member, member_json},
        privacy,
    },
};
use codes::Person;
use jobs::Rounds;
use serde_json::{Value, json};
use std::{
    fs,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use twilight_model::{
    gateway::payload::incoming::{MemberAdd, MemberRemove, MemberUpdate},
    guild::Member,
    http::interaction::InteractionResponseType,
    id::marker::MessageMarker,
    util::Timestamp,
};

const MEMBER_ROLE: u64 = 800;
const OFFICER_ROLE: u64 = 801;
const EMAIL: &str = "ada.synthetic@uw.edu";
const UNKNOWN: &str = "nobody@uw.edu";
const DAY: i64 = 24 * 60 * 60;
const BROKEN: SendError = SendError::Temporary("synthetic");

fn feature() -> Verification {
    feature_with(None)
}

fn feature_with(links: Option<Links>) -> Verification {
    Verification(Arc::new(Settings {
        member_role: Id::new(MEMBER_ROLE),
        officer_role: Id::new(OFFICER_ROLE),
        keys: Keys::new(
            &"synthetic-code-key".into(),
            &"synthetic-address-key".into(),
        ),
        texts: Texts::load(None, PRIVACY_URL).unwrap(),
        deliveries: Deliveries::default(),
        links,
    }))
}

struct Bot {
    feature: Verification,
    fakes: Fakes,
    rounds: Rounds,
}

impl Bot {
    /// `PERSON` is in the server, and `EMAIL` belongs to member `m-1`.
    fn new() -> Self {
        Self::with(Fakes::new())
    }

    fn with(fakes: Fakes) -> Self {
        fakes.world.join(member(PERSON, &[]));
        let bot = Self {
            feature: feature(),
            fakes,
            rounds: Rounds::default(),
        };
        bot.membership(EMAIL, "m-1");
        bot
    }

    fn membership(&self, email: &str, id: &str) {
        let mut memberships = self.fakes.world.memberships.lock().unwrap();
        memberships.insert(email.into(), id.into());
    }

    /// Sends an event and returns what it caused, the lookup and the email included.
    async fn send(&self, incoming: Incoming) -> (Result<(), Failure>, Vec<Effect>) {
        let before = self.fakes.world.effects().len();
        let mut result = self.feature.handle(incoming, &self.fakes.context).await;
        while let Some(delivery) = self.feature.0.deliveries.take().await {
            result = result.and(deliver(&self.feature, delivery, &self.fakes.context).await);
        }
        (result, self.fakes.world.effects().split_off(before))
    }

    async fn act(&self, interaction: Interaction) -> Vec<Effect> {
        let (result, effects) = self
            .send(Incoming::Interaction(Arc::new(interaction)))
            .await;
        result.unwrap();
        effects
    }

    async fn email(&self, who: u64, address: &str) -> Vec<Effect> {
        self.act(by(who, form("verification:email", &[("value", address)])))
            .await
    }

    async fn code(&self, who: u64, code: &str) -> Vec<Effect> {
        self.act(by(who, form("verification:code", &[("value", code)])))
            .await
    }

    async fn round(&mut self) -> Vec<Effect> {
        let before = self.fakes.world.effects().len();
        self.feature
            .round(&mut self.rounds, &self.fakes.context)
            .await;
        self.fakes.world.effects().split_off(before)
    }

    /// Stops the bot and starts it again with the same database file.
    fn restart(&mut self) {
        self.restart_with(false);
    }

    fn restart_with(&mut self, practice_mode: bool) {
        let store = Store::open(&self.fakes.dir.path().join("bot.sqlite3")).unwrap();
        self.fakes.context.store = store.clone();
        self.fakes.context.outbound = Outbound::new(
            senders(&self.fakes.world),
            practice_mode,
            store,
            self.fakes.clock.clone(),
        );
        self.feature = feature();
        self.rounds = Rounds::default();
    }

    async fn number(&self, sql: &'static str) -> i64 {
        let store = &self.fakes.context.store;
        store
            .call(move |db| db.query_row(sql, [], |row| row.get(0)))
            .await
            .unwrap()
    }

    async fn run(&self, sql: &'static str) {
        let store = &self.fakes.context.store;
        store.call(move |db| db.execute_batch(sql)).await.unwrap();
    }

    fn break_mail(&mut self, error: SendError) {
        let mut senders = senders(&self.fakes.world);
        senders.mail = Arc::new(Broken(error));
        self.use_senders(senders);
    }

    fn use_senders(&mut self, senders: Senders) {
        self.fakes.context.outbound = Outbound::new(
            senders,
            false,
            self.fakes.context.store.clone(),
            self.fakes.clock.clone(),
        );
    }
}

/// Does both halves of a request at once, without the jobs.
async fn deliver(
    feature: &Verification,
    delivery: journey::Delivery,
    context: &Context,
) -> Result<(), Failure> {
    match feature.look_up(delivery, context).await? {
        Some(mail) => feature.send_code(mail, context).await,
        None => Ok(()),
    }
}

fn senders(world: &Arc<FakeWorld>) -> Senders {
    Senders {
        direct_messages: world.clone(),
        channels: world.clone(),
        mail: world.clone(),
        accounts: world.clone(),
        roles: world.clone(),
        nicknames: world.clone(),
        officers: world.clone(),
    }
}

/// Fails at one service while the others work.
struct Broken(SendError);

impl MailSender for Broken {
    fn send<'a>(&'a self, _: &'a Mail) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async { Err(self.0) })
    }
}

impl MemberLookup for Broken {
    fn find<'a>(&'a self, _: &'a SecretString) -> Boxed<'a, Result<Option<String>, SendError>> {
        Box::pin(async { Err(self.0) })
    }

    fn existing<'a>(&'a self, _: &'a [String]) -> Boxed<'a, Result<Existing, SendError>> {
        Box::pin(async { Err(self.0) })
    }

    fn display_name<'a>(&'a self, _: &'a str) -> Boxed<'a, Result<Option<String>, SendError>> {
        Box::pin(async { Err(self.0) })
    }

    fn linked<'a>(&'a self, _: &'a [Person]) -> Boxed<'a, Result<Vec<Linked>, SendError>> {
        Box::pin(async { Err(self.0) })
    }
}

impl crate::outbound::RoleChanges for Broken {
    fn change<'a>(
        &'a self,
        _: crate::outbound::RoleChange,
        _: &'a std::sync::atomic::AtomicBool,
    ) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async { Err(self.0) })
    }

    fn check(&self, _: Role) -> Boxed<'_, Result<(), SendError>> {
        Box::pin(async { Err(self.0) })
    }
}

impl crate::outbound::DirectMessages for Broken {
    fn send<'a>(&'a self, _: Person, _: &'a Outgoing) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async { Err(self.0) })
    }
}

/// The same press from someone else.
fn by(who: u64, mut interaction: Interaction) -> Interaction {
    let user = member(who, &[]).user;
    if let Some(member) = &mut interaction.member {
        member.user = Some(user);
    } else {
        interaction.user = Some(user);
    }
    interaction
}

fn press(action: &str) -> Interaction {
    button(&custom_id(NAME, action), true)
}

fn edits(effects: &[Effect]) -> Vec<&Outgoing> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Edit(message) => Some(message),
            _ => None,
        })
        .collect()
}

/// The one answer that the person saw.
fn answer(effects: &[Effect]) -> &Outgoing {
    let edits = edits(effects);
    assert_eq!(edits.len(), 1, "{effects:?}");
    edits[0]
}

fn mailed(effects: &[Effect]) -> Option<(String, String)> {
    effects.iter().find_map(|effect| match effect {
        Effect::Mail { to, text, .. } => {
            let code: String = text
                .lines()
                .find(|line| line.len() == 7 && line.as_bytes()[3] == b' ')
                .unwrap()
                .replace(' ', "");
            Some((to.clone(), code))
        }
        _ => None,
    })
}

/// A six-digit code that is not `code`.
fn wrong(code: &str) -> &'static str {
    if code == "111111" { "222222" } else { "111111" }
}

fn buttons(message: &Outgoing) -> Vec<String> {
    let message = serde_json::to_value(&message.components).unwrap();
    let rows = message.as_array().unwrap().iter();
    rows.flat_map(|row| row["components"].as_array().unwrap().clone())
        .map(|button| button["custom_id"].as_str().unwrap().to_owned())
        .collect()
}

fn roles_given(effects: &[Effect]) -> usize {
    let is_role = |effect: &&Effect| {
        matches!(effect, Effect::Role(change)
            if change.action == RoleAction::Add && change.role == Id::new(MEMBER_ROLE))
    };
    effects.iter().filter(is_role).count()
}

fn notices(effects: &[Effect]) -> Vec<&str> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::OfficerNotice(message) => Some(message.text.as_str()),
            _ => None,
        })
        .collect()
}

fn messages(effects: &[Effect]) -> Vec<(u64, Vec<String>)> {
    let message = |effect: &Effect| match effect {
        Effect::DirectMessage(to, message) => Some((to.get(), buttons(message))),
        _ => None,
    };
    effects.iter().filter_map(message).collect()
}

// ---- The journey ----

#[tokio::test]
async fn a_member_verifies_and_sets_their_name() {
    let bot = Bot::new();
    let world = &bot.fakes.world;

    let opened = bot.act(press("start")).await;
    let [Effect::Response(form)] = opened.as_slice() else {
        panic!("{opened:?}");
    };
    assert_eq!(form.kind, InteractionResponseType::Modal);

    let sent = bot.email(PERSON, "  Ada.Synthetic+discord@UW.edu ").await;
    let [
        Effect::Response(thinking),
        Effect::Edit(told),
        Effect::Mail { .. },
    ] = sent.as_slice()
    else {
        panic!("{sent:?}");
    };
    let thinking = serde_json::to_value(thinking).unwrap();
    assert_eq!(thinking["type"], 5);
    assert_eq!(thinking["data"]["flags"], 64, "only this person may see it");
    assert_eq!(
        buttons(told),
        [
            "verification:enter",
            "verification:start",
            "roles:help:lapsed",
            "roles:help:asked"
        ]
    );
    // Never to the text as typed.
    let (to, code) = mailed(&sent).unwrap();
    assert_eq!(to, EMAIL);

    let opened = bot.act(press("enter")).await;
    assert!(matches!(opened.as_slice(), [Effect::Response(form)]
        if form.kind == InteractionResponseType::Modal));

    let done = bot.code(PERSON, &code).await;
    assert_eq!(roles_given(&done), 1);
    let told = answer(&done);
    let texts = &bot.feature.0.texts;
    assert!(told.text.starts_with(&texts.verified) && told.text.ends_with(&texts.welcome));
    assert_eq!(buttons(told), ["verification:nickname"]);
    let linked = "SELECT count(*) FROM members WHERE discord_id = 400 AND membership_id = 'm-1'";
    assert_eq!(bot.number(linked).await, 1);
    assert_eq!(
        bot.number("SELECT count(*) FROM verification_codes").await,
        0
    );
    assert_eq!(
        bot.number("SELECT count(*) FROM verification_roles_due")
            .await,
        0
    );

    world.join(member(PERSON, &[MEMBER_ROLE]));
    let named = bot.act(press("nickname")).await;
    assert!(named.contains(&Effect::Nickname(Id::new(PERSON), "Name of m-1".into())));
    assert_eq!(answer(&named).text, texts.nickname_set);
    // Verified people do not get more emails.
    let again = bot.email(PERSON, EMAIL).await;
    assert_eq!(answer(&again).text, texts.already_verified);
    assert!(mailed(&again).is_none());
}

#[tokio::test]
async fn in_a_direct_message_the_answers_stay() {
    let bot = Bot::new();
    let sent = bot.act(button("verification:remind", false)).await;
    let Effect::Response(thinking) = &sent[0] else {
        panic!("{sent:?}");
    };
    assert_eq!(
        serde_json::to_value(thinking).unwrap()["data"].get("flags"),
        None
    );
}

#[tokio::test]
async fn a_name_needs_a_verified_member() {
    let bot = Bot::new();
    let texts = &bot.feature.0.texts;
    let named = bot.act(press("nickname")).await;
    assert_eq!(answer(&named).text, texts.nickname_unknown);
    bot.run("INSERT INTO members VALUES (400, 'm-1', 0), (401, 'm-1b', 0)")
        .await;
    bot.membership("other@uw.edu", "m-1b");
    let gone = bot.act(by(401, press("nickname"))).await;
    assert_eq!(answer(&gone).text, texts.not_in_server);
    assert_eq!(gone.len(), 2, "{gone:?}");
}

#[tokio::test]
async fn unknown_buttons_do_nothing() {
    let bot = Bot::new();
    // A button's `custom_id` in a form, the other way round, and nonsense.
    for interaction in [
        press("email"),
        press("code"),
        press("other"),
        press(""),
        form("verification:start", &[]),
        form("verification:remind", &[]),
    ] {
        let incoming = Incoming::Interaction(Arc::new(interaction));
        let (result, effects) = bot.send(incoming).await;
        assert!(result.is_err());
        assert_eq!(effects, []);
    }
}

// ---- What the replies give away ----

/// Everything someone can do with an address, in an order that reaches every limit. Returns
/// everything they see, buttons included.
async fn seen_with(address: &str, bot: &Bot) -> Vec<Effect> {
    let mut seen = vec![bot.code(PERSON, "").await];
    for month in 0..2 {
        // One person can ask three times a day, and for one address three times a month.
        for tries in [2, 6, 1, 1] {
            seen.push(bot.email(PERSON, address).await);
            seen.push(bot.email(PERSON, address).await);
            for _ in 0..tries {
                // A real code is random, so no fixed guess can be right each time.
                seen.push(bot.code(PERSON, "not it").await);
            }
            bot.fakes.clock.advance(61);
        }
        bot.fakes.clock.advance(DAY);
        seen.push(bot.email(PERSON, address).await);
        // Other addresses count for the same person.
        for other in ["one", "two"] {
            let other = format!("{other}{month}@uw.edu");
            seen.push(bot.email(PERSON, &other).await);
            bot.fakes.clock.advance(61);
        }
        bot.fakes.clock.advance(601);
        seen.push(bot.code(PERSON, "123456").await);
        bot.fakes.clock.advance(31 * DAY);
    }
    let visible = |effect: &Effect| matches!(effect, Effect::Response(_) | Effect::Edit(_));
    seen.concat().into_iter().filter(visible).collect()
}

#[tokio::test]
async fn known_and_unknown_addresses_get_the_same_replies() {
    let bot = Bot::new();
    let known = seen_with(EMAIL, &bot).await;
    let effects = bot.fakes.world.effects();
    assert!(
        mailed(&effects).is_some(),
        "the known address must be mailed"
    );

    let bot = Bot::new();
    let unknown = seen_with(UNKNOWN, &bot).await;
    assert!(mailed(&bot.fakes.world.effects()).is_none());
    assert_eq!(known, unknown);

    // The script is worth something only if it met every reply. The other limits, which depend on
    // more than one person, have their own test below.
    let texts = &bot.feature.0.texts;
    for text in [
        &texts.code_sent,
        &texts.cooldown,
        &texts.person_limit,
        &texts.address_limit,
        &texts.no_code,
        &texts.out_of_tries,
        &texts.wrong_code.replace("{left}", "4"),
    ] {
        assert!(
            edits(&known).iter().any(|edit| edit.text == *text),
            "{text}"
        );
    }
    // Only a right code may lead to this one.
    for edit in edits(&known) {
        assert!(!buttons(edit).contains(&"roles:help:second-account".into()));
    }
}

/// Several people ask for one address until it is used up, on one day and later in the month.
/// Returns everything they see.
async fn asked_by_many(address: &str, bot: &Bot) -> Vec<Effect> {
    let mut seen = Vec::new();
    for day in 0..4 {
        for who in 0..5 {
            let who = 500 + 10 * day + who;
            bot.fakes.world.join(member(who, &[]));
            seen.push(bot.email(who, address).await);
            seen.push(bot.code(who, "not it").await);
        }
        bot.fakes.clock.advance(DAY);
    }
    bot.fakes.clock.advance(30 * DAY);
    seen.push(bot.email(500, address).await);
    seen.concat()
}

#[tokio::test]
async fn an_address_gets_four_emails_a_day_and_twelve_a_month() {
    let is_answer = |effect: &Effect| matches!(effect, Effect::Response(_) | Effect::Edit(_));
    let mut all = Vec::new();
    for address in [EMAIL, UNKNOWN] {
        let bot = Bot::new();
        let mut seen = asked_by_many(address, &bot).await;
        let emails = seen.iter().filter(|e| matches!(e, Effect::Mail { .. }));
        // Four on each of the first three days, none on the fourth, and one a month later.
        let expected = if address == EMAIL { 13 } else { 0 };
        assert_eq!(emails.count(), expected);
        seen.retain(is_answer);
        let accepted = edits(&seen)
            .iter()
            .filter(|edit| edit.text == bot.feature.0.texts.code_sent)
            .count();
        assert_eq!(accepted, 21, "{address}");
        all.push(seen);
    }
    assert_eq!(all[0], all[1]);
}

#[tokio::test]
async fn when_the_days_requests_are_used_up_known_and_unknown_addresses_look_the_same() {
    let mut all = Vec::new();
    for address in [EMAIL, UNKNOWN] {
        let mut bot = Bot::new();
        let lookup = Arc::new(Watching(bot.fakes.world.clone(), Mutex::new(false)));
        bot.fakes.context.member_lookup = lookup.clone();
        bot.run(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 40)
             INSERT INTO verification_requests (id, at, discord_id, address_hash)
             SELECT 'x' || i, 1800000000, 1, x'00' FROM n",
        )
        .await;
        let mut seen = bot.email(PERSON, address).await;
        assert_eq!(answer(&seen).text, bot.feature.0.texts.capacity);
        assert_eq!(seen.len(), 2, "{seen:?}");
        assert!(!*lookup.1.lock().unwrap(), "a refusal needs no lookup");
        // It was not counted, and nothing waits for a code.
        seen.extend(bot.code(PERSON, "123456").await);
        let kept = "SELECT count(*) FROM verification_requests WHERE discord_id = 400";
        assert_eq!(bot.number(kept).await, 0);
        all.push(seen);
    }
    assert_eq!(all[0], all[1]);
}

#[tokio::test]
async fn a_failing_mail_service_gives_nothing_away() {
    let mut bot = Bot::new();
    bot.break_mail(SendError::Refused("synthetic"));
    let incoming = Incoming::Interaction(Arc::new(form("verification:email", &[("value", EMAIL)])));
    let (result, known) = bot.send(incoming).await;
    assert!(result.is_err());
    assert_eq!(
        notices(&known),
        ["A verification email could not be sent: synthetic."]
    );
    let bot = Bot::new();
    let unknown = bot.email(PERSON, UNKNOWN).await;
    assert_eq!(known[..2], unknown[..]);
}

/// Records whether there was a lookup after the person had their answer.
struct Watching(Arc<FakeWorld>, Mutex<bool>);

impl MemberLookup for Watching {
    fn find<'a>(&'a self, _: &'a SecretString) -> Boxed<'a, Result<Option<String>, SendError>> {
        let answered = !edits(&self.0.effects()).is_empty();
        *self.1.lock().unwrap() = answered;
        Box::pin(async { Ok(None) })
    }

    fn existing<'a>(&'a self, _: &'a [String]) -> Boxed<'a, Result<Existing, SendError>> {
        Box::pin(async { Ok(Existing::default()) })
    }

    fn display_name<'a>(&'a self, _: &'a str) -> Boxed<'a, Result<Option<String>, SendError>> {
        Box::pin(async { Ok(None) })
    }

    fn linked<'a>(&'a self, _: &'a [Person]) -> Boxed<'a, Result<Vec<Linked>, SendError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

#[tokio::test]
async fn the_answer_comes_before_the_lookup() {
    let mut bot = Bot::new();
    let watching = Arc::new(Watching(bot.fakes.world.clone(), Mutex::new(false)));
    bot.fakes.context.member_lookup = watching.clone();
    bot.email(PERSON, EMAIL).await;
    assert!(*watching.1.lock().unwrap());
}

#[tokio::test]
async fn the_code_of_an_unknown_address_never_works() {
    let bot = Bot::new();
    bot.email(PERSON, UNKNOWN).await;
    // Make its code known, as if someone had guessed it.
    let keys = &bot.feature.0.keys;
    let (request, address_hash): (String, Vec<u8>) = bot
        .fakes
        .context
        .store
        .call(|db| {
            db.query_row(
                "SELECT id, address_hash FROM verification_codes",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
        })
        .await
        .unwrap();
    let binding = keys::Binding {
        request: &request,
        person: Id::new(PERSON),
        address_hash: &address_hash,
    };
    let hash = keys.code_hash(&binding, "123456");
    let store = &bot.fakes.context.store;
    store
        .call(move |db| db.execute("UPDATE verification_codes SET code_hash = ?1", [hash]))
        .await
        .unwrap();
    let guessed = bot.code(PERSON, "123456").await;
    let expected = bot.feature.0.texts.wrong_code.replace("{left}", "4");
    assert_eq!(answer(&guessed).text, expected);
    assert_eq!(roles_given(&guessed), 0);
}

// ---- Addresses and limits ----

#[tokio::test]
async fn a_bad_address_goes_nowhere() {
    let mut bot = Bot::new();
    // The attack found in review: the lookup would drop the tag and find `vic`.
    bot.membership("vic@uw.edu", "m-2");
    // A lookup would fail, and show it.
    bot.fakes.context.member_lookup = Arc::new(Broken(BROKEN));
    for address in ["vic+,mal@uw.edu", "vic@example.com", "", "\"vic\"@uw.edu"] {
        let refused = bot.email(PERSON, address).await;
        assert_eq!(answer(&refused).text, bot.feature.0.texts.bad_address);
        assert_eq!(refused.len(), 2, "{refused:?}");
    }
    assert_eq!(
        bot.number("SELECT count(*) FROM verification_requests")
            .await,
        0
    );
}

#[tokio::test]
async fn a_new_code_replaces_the_old_one_but_a_refused_request_does_not() {
    let bot = Bot::new();
    let texts = &bot.feature.0.texts;
    let (_, first) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    let early = bot.email(PERSON, EMAIL).await;
    assert_eq!(answer(&early).text, texts.cooldown);
    bot.fakes.clock.advance(61);
    let (_, second) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    assert_eq!(
        bot.number("SELECT count(*) FROM verification_codes").await,
        1
    );
    if first != second {
        assert_eq!(roles_given(&bot.code(PERSON, &first).await), 0);
    }
    bot.email(PERSON, EMAIL).await;
    assert_eq!(roles_given(&bot.code(PERSON, &second).await), 1);
}

#[tokio::test]
async fn a_code_lasts_ten_minutes() {
    let bot = Bot::new();
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    bot.fakes.clock.advance(599);
    let bot_late = Bot::new();
    let (_, late) = mailed(&bot_late.email(PERSON, EMAIL).await).unwrap();
    bot_late.fakes.clock.advance(600);
    assert_eq!(roles_given(&bot.code(PERSON, &code).await), 1);
    let expired = bot_late.code(PERSON, &late).await;
    assert_eq!(answer(&expired).text, bot_late.feature.0.texts.no_code);
}

#[tokio::test]
async fn a_code_allows_five_tries() {
    let bot = Bot::new();
    let texts = &bot.feature.0.texts;
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    for left in (1..5).rev() {
        let expected = texts.wrong_code.replace("{left}", &left.to_string());
        assert_eq!(answer(&bot.code(PERSON, wrong(&code)).await).text, expected);
    }
    let last = bot.code(PERSON, wrong(&code)).await;
    assert_eq!(answer(&last).text, texts.out_of_tries);
    assert_eq!(answer(&bot.code(PERSON, &code).await).text, texts.no_code);
}

#[tokio::test]
async fn a_code_works_only_for_the_person_who_asked() {
    let bot = Bot::new();
    bot.fakes.world.join(member(401, &[]));
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    bot.email(401, UNKNOWN).await;
    assert_eq!(roles_given(&bot.code(401, &code).await), 0);
    assert_eq!(roles_given(&bot.code(PERSON, &code).await), 1);
}

#[tokio::test]
async fn people_and_addresses_have_daily_and_monthly_limits() {
    let bot = Bot::new();
    let texts = &bot.feature.0.texts;
    let ask = async |who: u64, address: &str| {
        bot.fakes.world.join(member(who, &[]));
        bot.fakes.clock.advance(61);
        answer(&bot.email(who, address).await).text.clone()
    };
    for address in ["a@uw.edu", "b@uw.edu", "c@uw.edu"] {
        assert_eq!(ask(PERSON, address).await, texts.code_sent);
    }
    assert_eq!(ask(PERSON, "d@uw.edu").await, texts.person_limit);
    for who in [501, 502, 503, 504] {
        assert_eq!(ask(who, EMAIL).await, texts.code_sent);
    }
    let emails = || {
        let effects = bot.fakes.world.effects();
        let mails = effects.iter().filter(|e| matches!(e, Effect::Mail { .. }));
        mails.count()
    };
    assert_eq!(emails(), 4);
    // Written differently, it is still the same mailbox.
    assert_eq!(ask(505, "ADA.SYNTHETIC+x@uw.edu").await, texts.code_sent);
    assert_eq!(emails(), 4);
    bot.fakes.clock.advance(DAY);
    assert_eq!(ask(PERSON, "d@uw.edu").await, texts.code_sent);
    // Those that got no email do not count: four more on each of two days, and then none.
    for (first, sent) in [(506, [5, 6, 7, 8, 8]), (511, [9, 10, 11, 12, 12])] {
        for (who, sent) in (first..).zip(sent) {
            assert_eq!(ask(who, EMAIL).await, texts.code_sent);
            assert_eq!(emails(), sent);
        }
        bot.fakes.clock.advance(DAY);
    }
    assert_eq!(ask(516, EMAIL).await, texts.code_sent);
    assert_eq!(emails(), 12);
    bot.fakes.clock.advance(30 * DAY);
    assert_eq!(ask(517, EMAIL).await, texts.code_sent);
    assert_eq!(emails(), 13);
}

#[tokio::test]
async fn twenty_wrong_codes_need_an_officer_even_after_a_restart() {
    let mut bot = Bot::new();
    let texts = bot.feature.0.texts.clone();
    // Two codes for one address, which is all that one person can ask for.
    for _ in 0..2 {
        let (_, last) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
        for _ in 0..5 {
            bot.code(PERSON, wrong(&last)).await;
        }
        bot.fakes.clock.advance(DAY);
    }
    // Wrong codes for any other address count for the person too.
    for address in [UNKNOWN, OTHER] {
        bot.email(PERSON, address).await;
        for _ in 0..5 {
            bot.code(PERSON, "111111").await;
        }
        bot.fakes.clock.advance(61);
    }
    bot.restart();
    let refused = bot.email(PERSON, UNKNOWN).await;
    assert_eq!(answer(&refused).text, texts.locked);
    assert_eq!(buttons(answer(&refused)), ["roles:help:too-many-codes"]);
}

/// Several people's wrong codes at one address, and the officers hear of it.
#[tokio::test]
async fn an_address_locks_after_wrong_codes_from_several_people() {
    for (address, known) in [(EMAIL, true), (UNKNOWN, false)] {
        let bot = Bot::new();
        let hash = {
            let address = address::Address::parse(address).unwrap();
            bot.feature.0.keys.address_hash(&address)
        };
        // Three people with ten each count as 18.
        let add = move |db: &mut rusqlite::Connection, who: i64, count: i64| {
            db.execute(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?3)
                 INSERT INTO verification_failures (at, discord_id, address_hash)
                 SELECT 1800000000, ?1, ?2 FROM n",
                rusqlite::params![who, hash, count],
            )
        };
        let more = add.clone();
        let store = &bot.fakes.context.store;
        store
            .call(move |db| (501..504).try_for_each(|who| more(db, who, 10).map(drop)))
            .await
            .unwrap();
        let asked = bot.email(PERSON, address).await;
        assert_eq!(mailed(&asked).is_some(), known);
        assert_eq!(notices(&asked), [""; 0]);
        // The last two come from a fourth person, while the code is waiting.
        store.call(move |db| add(db, 504, 2)).await.unwrap();
        let code = mailed(&asked).map_or_else(|| "111111".to_owned(), |(_, code)| code);
        let locked = bot.code(PERSON, &code).await;
        let texts = &bot.feature.0.texts;
        assert_eq!(
            answer(&locked).text,
            texts.wrong_code.replace("{left}", "4")
        );
        assert_eq!(roles_given(&locked), 0);
        assert!(notices(&locked)[0].starts_with("Several Discord accounts"));
        assert!(
            matches!(locked.last(), Some(Effect::OfficerNotice(_))),
            "{locked:?}"
        );
        assert!(!notices(&locked)[0].contains('@'), "{locked:?}");
        bot.fakes.clock.advance(61);
        let next = bot.email(PERSON, address).await;
        assert_eq!(answer(&next).text, texts.code_sent);
        assert!(mailed(&next).is_none());
        assert_eq!(notices(&next), [""; 0], "told a moment ago");
    }
}

#[tokio::test]
async fn a_right_code_clears_the_wrong_ones() {
    let bot = Bot::new();
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    bot.code(PERSON, wrong(&code)).await;
    bot.code(PERSON, &code).await;
    let counted = "SELECT count(*) FROM verification_failures WHERE cleared = 0";
    assert_eq!(bot.number(counted).await, 0);
    // The officers' alert about a day's wrong codes still sees it.
    let rows = "SELECT count(*) FROM verification_failures";
    assert_eq!(bot.number(rows).await, 1);
    let mut bot = bot;
    bot.fakes.clock.advance(30 * DAY);
    bot.round().await;
    assert_eq!(bot.number(rows).await, 0);
}

#[tokio::test]
async fn a_right_code_clears_the_wrong_ones_of_someone_already_linked() {
    let bot = Bot::new();
    bot.run("INSERT INTO members VALUES (400, 'm-1', 0)").await;
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    bot.code(PERSON, wrong(&code)).await;
    bot.code(PERSON, &code).await;
    let counted = "SELECT count(*) FROM verification_failures WHERE cleared = 0";
    assert_eq!(bot.number(counted).await, 0);
}

/// Several people try the same address while its owner verifies. They see what they would see
/// with any other address.
#[tokio::test]
async fn verifying_changes_no_answer_to_others() {
    let texts = feature().0.texts.clone();
    let mut all = Vec::new();
    for address in [EMAIL, UNKNOWN] {
        let bot = Bot::new();
        let mut seen = Vec::new();
        for n in 0..5 {
            let who = 1000 + n;
            bot.fakes.world.join(member(who, &[]));
            if n == 3 {
                let owner = bot.email(PERSON, address).await;
                if let Some((_, code)) = mailed(&owner) {
                    assert_eq!(roles_given(&bot.code(PERSON, &code).await), 1);
                }
            }
            if n == 2 || n == 4 {
                bot.fakes.clock.advance(DAY);
            }
            seen.push(answer(&bot.email(who, address).await).text.clone());
            for _ in 0..5 {
                seen.push(answer(&bot.code(who, "not it").await).text.clone());
            }
        }
        assert!(seen.contains(&texts.out_of_tries));
        all.push(seen);
    }
    assert_eq!(all[0], all[1]);
}

/// The same when the owner had typed a wrong code too.
#[tokio::test]
async fn the_owners_own_wrong_code_still_counts_for_the_address() {
    for address in [EMAIL, UNKNOWN] {
        let bot = Bot::new();
        let parsed = address::Address::parse(address).unwrap();
        let hash = bot.feature.0.keys.address_hash(&parsed);
        // Three people with six each count as 18.
        let others = move |db: &mut rusqlite::Connection| {
            db.execute(
                "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 17)
                 INSERT INTO verification_failures (at, discord_id, address_hash)
                 SELECT 1800000000, 501 + i % 3, ?1 FROM n",
                [hash],
            )
        };
        bot.fakes.context.store.call(others).await.unwrap();
        let owner = bot.email(PERSON, address).await;
        bot.code(PERSON, "not it").await;
        if let Some((_, code)) = mailed(&owner) {
            assert_eq!(roles_given(&bot.code(PERSON, &code).await), 1);
        }
        bot.fakes.world.join(member(401, &[]));
        bot.email(401, address).await;
        let twentieth = bot.code(401, "not it").await;
        let texts = &bot.feature.0.texts;
        assert_eq!(
            answer(&twentieth).text,
            texts.wrong_code.replace("{left}", "4")
        );
        let next = bot.code(401, "not it").await;
        assert_eq!(answer(&next).text, texts.wrong_code.replace("{left}", "3"));
        assert!(notices(&next)[0].starts_with("Several"), "{address}");
    }
}

#[tokio::test]
async fn a_request_counts_for_exactly_a_day() {
    for (who, places) in [(PERSON, 40), (YOUNG, 20)] {
        let bot = Bot::new();
        bot.fakes.world.join(member(who, &[]));
        fill(&bot, places).await;
        bot.fakes.clock.advance(DAY - 60);
        let texts = &bot.feature.0.texts;
        assert_eq!(answer(&bot.email(who, EMAIL).await).text, texts.capacity);
        bot.fakes.clock.advance(60);
        assert_eq!(answer(&bot.email(who, EMAIL).await).text, texts.code_sent);
    }
}

#[tokio::test]
async fn officers_hear_when_several_accounts_use_up_an_address() {
    for address in [EMAIL, UNKNOWN] {
        let bot = Bot::new();
        for who in 501..=505 {
            bot.fakes.world.join(member(who, &[]));
            let seen = bot.email(who, address).await;
            let told = notices(&seen);
            if who < 505 {
                assert_eq!(told, [""; 0]);
                continue;
            }
            assert_eq!(answer(&seen).text, bot.feature.0.texts.code_sent);
            assert!(mailed(&seen).is_none());
            assert_eq!(told.len(), 1);
            assert!(told[0].starts_with("Several Discord accounts"), "{told:?}");
        }
    }
}

#[tokio::test]
async fn the_days_requests_are_capped_and_a_part_is_for_older_accounts() {
    let bot = Bot::new();
    let texts = &bot.feature.0.texts;
    // Made at the fake clock's time, so brand new.
    let young = ((1_800_000_000_000_u64 - 1_420_070_400_000) << 22) + 1;
    bot.fakes.world.join(member(young, &[]));
    let fill = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 19)
         INSERT INTO verification_requests (id, at, discord_id, address_hash)
         SELECT 'x' || hex(randomblob(8)), 1800000000, 1, x'00' FROM n";
    bot.run(fill).await;
    let part = bot.email(PERSON, EMAIL).await;
    assert!(mailed(&part).is_some());
    assert!(notices(&part)[0].contains(": 20 of today's 40"), "{part:?}");
    assert_eq!(
        answer(&bot.email(young, UNKNOWN).await).text,
        texts.capacity
    );

    bot.run(fill).await;
    bot.fakes.clock.advance(61);
    let last = bot.email(PERSON, EMAIL).await;
    assert!(mailed(&last).is_some());
    assert!(notices(&last)[0].starts_with("All of"), "{last:?}");
    bot.fakes.clock.advance(61);
    bot.membership(OTHER, "m-2");
    for address in [OTHER, UNKNOWN] {
        let full = bot.email(PERSON, address).await;
        assert_eq!(answer(&full).text, texts.capacity);
        assert!(mailed(&full).is_none());
    }
    bot.fakes.clock.advance(DAY);
    assert!(mailed(&bot.email(PERSON, OTHER).await).is_some());
}

/// Something else happens in the database while it looks up an address.
struct Crowded {
    store: Store,
    membership: Option<&'static str>,
    others: &'static str,
}

impl MemberLookup for Crowded {
    fn find<'a>(&'a self, _: &'a SecretString) -> Boxed<'a, Result<Option<String>, SendError>> {
        Box::pin(async move {
            let others = self.others;
            let done = self.store.call(move |db| db.execute_batch(others));
            done.await.unwrap();
            Ok(self.membership.map(str::to_owned))
        })
    }

    fn existing<'a>(&'a self, _: &'a [String]) -> Boxed<'a, Result<Existing, SendError>> {
        Box::pin(async { Ok(Existing::default()) })
    }

    fn display_name<'a>(&'a self, _: &'a str) -> Boxed<'a, Result<Option<String>, SendError>> {
        Box::pin(async { Ok(None) })
    }

    fn linked<'a>(&'a self, _: &'a [Person]) -> Boxed<'a, Result<Vec<Linked>, SendError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

#[tokio::test]
async fn an_accepted_request_keeps_its_place() {
    for who in [PERSON, YOUNG] {
        let mut bot = Bot::new();
        bot.fakes.world.join(member(who, &[]));
        bot.fakes.context.member_lookup = Arc::new(Crowded {
            store: bot.fakes.context.store.clone(),
            membership: Some("m-1"),
            others: "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 40)
                 INSERT INTO verification_requests (id, at, discord_id, address_hash)
                 SELECT 'x' || i, 1800000000, 1, x'00' FROM n",
        });
        assert!(mailed(&bot.email(who, EMAIL).await).is_some(), "{who}");
    }
}

#[tokio::test]
async fn many_wrong_codes_alert_the_officers_once() {
    let bot = Bot::new();
    bot.run(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 49)
         INSERT INTO verification_failures (at, discord_id) SELECT 1800000000, 1 FROM n",
    )
    .await;
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    let alerted = bot.code(PERSON, wrong(&code)).await;
    assert!(notices(&alerted)[0].contains("guessing"));
    assert!(notices(&bot.code(PERSON, wrong(&code)).await).is_empty());
    // Nor again a few hours later.
    bot.fakes.clock.advance(5 * 60 * 60);
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    assert!(notices(&bot.code(PERSON, wrong(&code)).await).is_empty());
}

/// Or the alert would come again and again, and nobody would look any more.
#[tokio::test]
async fn wrong_codes_of_earlier_days_raise_no_alert() {
    let bot = Bot::new();
    bot.run(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 60)
         INSERT INTO verification_failures (at, discord_id) SELECT 1800000000 - 86400, 1 FROM n",
    )
    .await;
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    assert!(notices(&bot.code(PERSON, wrong(&code)).await).is_empty());
}

#[tokio::test]
async fn address_hashes_are_deleted_after_thirty_days() {
    let mut bot = Bot::new();
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    bot.code(PERSON, wrong(&code)).await;
    bot.fakes.clock.advance(30 * DAY - 1);
    bot.round().await;
    let hashes = "SELECT (SELECT count(*) FROM verification_requests)
         + (SELECT count(address_hash) FROM verification_failures)";
    assert_eq!(bot.number(hashes).await, 2);
    assert_eq!(
        bot.number("SELECT count(*) FROM verification_codes").await,
        0
    );
    bot.fakes.clock.advance(DAY);
    bot.round().await;
    assert_eq!(bot.number(hashes).await, 0);
    // The count of wrong codes stays.
    assert_eq!(
        bot.number("SELECT count(*) FROM verification_failures")
            .await,
        1
    );
}

// ---- Deletion while the role is being given ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Moment {
    /// The bot has read that the role is owed, and looks at the person.
    Before,
    /// Discord is making the change.
    During,
}

/// Runs `sql` at one moment of giving an owed role. Discord then answers the change with `result`.
struct Meanwhile {
    world: Arc<FakeWorld>,
    store: Store,
    at: Moment,
    sql: &'static str,
    result: Result<(), SendError>,
}

impl Meanwhile {
    async fn reached(&self, moment: Moment) {
        let sql = self.sql;
        if moment == self.at {
            let run = move |db: &mut rusqlite::Connection| {
                let owed = "SELECT count(*) FROM verification_roles_due";
                let owed: i64 = db.query_row(owed, [], |row| row.get(0))?;
                if owed > 0 {
                    db.execute_batch(sql)
                } else {
                    Ok(())
                }
            };
            self.store.call(run).await.unwrap();
        }
    }
}

impl crate::outbound::ServerMembers for Meanwhile {
    fn fetch(&self, who: Person) -> Boxed<'_, Result<Option<Member>, SendError>> {
        Box::pin(async move {
            self.reached(Moment::Before).await;
            self.world.fetch(who).await
        })
    }

    fn page(&self, after: Option<Person>) -> Boxed<'_, Result<Vec<Member>, SendError>> {
        self.world.page(after)
    }
}

impl crate::outbound::RoleChanges for Meanwhile {
    fn change<'a>(
        &'a self,
        change: crate::outbound::RoleChange,
        practice_mode: &'a std::sync::atomic::AtomicBool,
    ) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            self.reached(Moment::During).await;
            let world = &*self.world;
            crate::outbound::RoleChanges::change(world, change, practice_mode).await?;
            self.result
        })
    }

    fn check(&self, role: Role) -> Boxed<'_, Result<(), SendError>> {
        self.world.check(role)
    }
}

/// What an officer's deletion does. The next change in the role log then uses the same ID again.
const DELETION: &str = "DELETE FROM verification_roles_due; DELETE FROM members;
     DELETE FROM role_log;
     INSERT INTO role_log (id, at, discord_id, role_id, action, reason, status)
     VALUES (1, 1800000000, 401, 800, 'add', 'synthetic', 'started')";

/// The background job, or the press itself, gives the role to someone who is linked.
async fn role_given_while(
    by_job: bool,
    at: Moment,
    sql: &'static str,
    result: Result<(), SendError>,
) -> (Bot, Vec<Effect>) {
    let mut bot = Bot::new();
    bot.round().await;
    let code = mailed(&bot.email(PERSON, EMAIL).await).unwrap().1;
    if by_job {
        bot.run(
            "INSERT INTO members VALUES (400, 'm-1', 0);
             INSERT INTO verification_roles_due (discord_id, due_at) VALUES (400, 0)",
        )
        .await;
    }
    let meanwhile = Arc::new(Meanwhile {
        world: bot.fakes.world.clone(),
        store: bot.fakes.context.store.clone(),
        at,
        sql,
        result,
    });
    bot.fakes.context.members = meanwhile.clone();
    let mut senders = senders(&bot.fakes.world);
    senders.roles = meanwhile;
    bot.use_senders(senders);
    let effects = if by_job {
        bot.round().await
    } else {
        bot.code(PERSON, &code).await
    };
    (bot, effects)
}

const LEFT_OVER: &str = "SELECT (SELECT count(*) FROM role_log WHERE discord_id = 400)
     + (SELECT count(*) FROM members) + (SELECT count(*) FROM verification_roles_due)";
const UNTOUCHED: &str = "SELECT count(*) FROM role_log WHERE discord_id = 401
     AND status = 'started'";

#[tokio::test]
async fn someone_deleted_just_before_gets_no_role_and_no_log_entry() {
    for by_job in [true, false] {
        let (bot, effects) = role_given_while(by_job, Moment::Before, DELETION, Ok(())).await;
        assert_eq!(bot.number(LEFT_OVER).await, 0, "{by_job}");
        assert_eq!(roles_given(&effects), 0, "{by_job}");
        assert_eq!(notices(&effects), [""; 0]);
        assert_eq!(bot.number(UNTOUCHED).await, 1);
    }
}

#[tokio::test]
async fn officers_hear_of_a_role_given_during_a_deletion() {
    let refused = SendError::Refused("synthetic");
    for by_job in [true, false] {
        for (result, told) in [(Ok(()), 1), (Err(BROKEN), 1), (Err(refused), 0)] {
            let (bot, effects) = role_given_while(by_job, Moment::During, DELETION, result).await;
            assert_eq!(bot.number(LEFT_OVER).await, 0, "{result:?}");
            assert_eq!(bot.number(UNTOUCHED).await, 1, "another person's entry");
            let notices = notices(&effects);
            assert_eq!(notices.len(), told, "{result:?}: {notices:?}");
            for notice in notices {
                assert!(notice.contains("may have the role now"), "{notice}");
                assert!(!notice.contains("400"), "{notice}");
            }
        }
    }
}

#[tokio::test]
async fn officers_hear_of_a_deletion_later_if_the_channel_is_not_private() {
    let mut bot = Bot::new();
    bot.round().await;
    bot.run(
        "INSERT INTO members VALUES (400, 'm-1', 0);
         INSERT INTO verification_roles_due (discord_id, due_at) VALUES (400, 0)",
    )
    .await;
    let mut senders = senders(&bot.fakes.world);
    senders.roles = Arc::new(Meanwhile {
        world: bot.fakes.world.clone(),
        store: bot.fakes.context.store.clone(),
        at: Moment::During,
        sql: DELETION,
        result: Ok(()),
    });
    bot.use_senders(senders);
    let (channel, privacy) = bot.hold_back();
    let at = bot.fakes.context.clock.now();
    assert_eq!(notices(&bot.round().await), [""; 0]);
    bot.fakes.clock.advance(DAY);
    bot.restart();
    bot.fakes.context.outbound = bot
        .fakes
        .context
        .outbound
        .clone()
        .with_officer_channel(channel.clone());
    assert_eq!(notices(&bot.round().await), [""; 0]);
    let kept = "SELECT count(*) FROM verification_marks WHERE name GLOB 'deleted_meanwhile*'";
    assert_eq!(bot.number(kept).await, 1);

    *privacy.0.lock().unwrap() = Ok(());
    channel.check_when_due().await;
    bot.fakes.clock.advance(60);
    let told = bot.round().await;
    let told = notices(&told);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("may have the role now"), "{}", told[0]);
    assert!(told[0].ends_with(&format!("deleted around <t:{at}:f>.")));
    assert_eq!(bot.number(kept).await, 0);
    assert_eq!(notices(&bot.round().await), [""; 0]);
}

/// Nothing brings these up again once the day's requests are used.
#[tokio::test]
async fn alerts_are_kept_until_the_officer_channel_is_private() {
    let mut bot = Bot::new();
    bot.round().await;
    bot.run(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 38)
         INSERT INTO verification_requests (id, at, discord_id, address_hash)
         SELECT 'x' || i, 1800000000, 1, x'00' FROM n",
    )
    .await;
    bot.hold_back();
    let start = bot.fakes.context.clock.now();
    for _ in 0..2 {
        assert_eq!(notices(&bot.email(PERSON, EMAIL).await), [""; 0]);
        bot.fakes.clock.advance(61);
    }
    bot.restart();
    let (channel, privacy) = bot.hold_back();
    channel.check_when_due().await;
    for _ in 0..3 {
        assert_eq!(notices(&bot.round().await), [""; 0]);
        bot.fakes.clock.advance(60);
    }
    *privacy.0.lock().unwrap() = Ok(());
    channel.note_change();
    channel.check_when_due().await;
    let told = bot.round().await;
    let mut told = notices(&told);
    told.sort_unstable();
    assert_eq!(told.len(), 2, "{told:?}");
    let young = format!("Held back since <t:{start}:f>: Discord accounts younger");
    assert!(told[0].starts_with(&young), "{told:?}");
    let full = format!("Held back since <t:{}:f>: All of today's 40", start + 61);
    assert!(told[1].starts_with(&full), "{told:?}");
    for _ in 0..3 {
        bot.fakes.clock.advance(60);
        assert_eq!(notices(&bot.round().await), [""; 0]);
    }
}

#[tokio::test]
async fn only_the_newest_alert_of_a_kind_is_kept() {
    let mut bot = Bot::new();
    bot.round().await;
    let (channel, privacy) = bot.hold_back();
    let (logs, _guard) = Logs::collect(tracing::Level::INFO);
    let context = &bot.fakes.context;
    for (name, text) in [("mail", "First"), ("role", "Other"), ("mail", "Second")] {
        bot.feature.alert(name, text, None, context).await;
        bot.fakes.clock.advance(DAY);
    }
    assert!(!logs.text().contains("officers could not be told"));
    *privacy.0.lock().unwrap() = Ok(());
    channel.check_when_due().await;
    let told = bot.round().await;
    let told = notices(&told);
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[0].ends_with(": Other.") && told[1].ends_with(": Second."));

    // One that cannot be kept is at least in the log.
    bot.hold_back();
    bot.run("PRAGMA query_only = 1").await;
    let context = &bot.fakes.context;
    bot.feature.alert("lookup", "Third", None, context).await;
    assert!(logs.text().contains("officers could not be told"));
}

/// After an unclear failure, officers may have it already.
#[tokio::test]
async fn an_alert_that_was_certainly_not_sent_is_kept() {
    for (error, told) in [(NOT_SENT, 1), (BROKEN, 0)] {
        let mut bot = Bot::new();
        bot.round().await;
        bot.fakes.world.fail_with(Some(error));
        let context = &bot.fakes.context;
        bot.feature.alert("mail", "Synthetic", None, context).await;
        bot.fakes.world.fail_with(None);
        assert_eq!(notices(&bot.round().await).len(), told, "{error}");
    }
}

#[tokio::test]
async fn a_refused_notice_is_tried_again_an_hour_later() {
    for (error, tries) in [(BROKEN, 60), (SendError::Refused("synthetic"), 1)] {
        let mut bot = Bot::new();
        bot.round().await;
        bot.run("INSERT INTO verification_marks VALUES ('deleted_meanwhile:1800000000', 0)")
            .await;
        let officers = Arc::new(Forgetful {
            fails: Mutex::new(Some(error)),
            nonces: Mutex::default(),
        });
        let mut senders = senders(&bot.fakes.world);
        senders.officers = officers.clone();
        bot.use_senders(senders);
        for _ in 0..60 {
            bot.round().await;
            bot.fakes.clock.advance(60);
        }
        let tried = || officers.nonces.lock().unwrap().len();
        assert_eq!(tried(), tries);
        bot.round().await;
        assert_eq!(tried(), tries + 1);
    }
}

/// Posts every notice. After that, the database cannot save any more.
struct FillsUp {
    store: Store,
    posted: Mutex<usize>,
}

impl crate::outbound::OfficerNotices for FillsUp {
    fn notify<'a>(
        &'a self,
        _: &'a Outgoing,
        _: Option<u64>,
    ) -> Boxed<'a, Result<Id<MessageMarker>, SendError>> {
        *self.posted.lock().unwrap() += 1;
        Box::pin(async {
            let full = |db: &mut rusqlite::Connection| db.execute_batch("PRAGMA query_only = 1");
            self.store.call(full).await.unwrap();
            Ok(Id::new(500))
        })
    }

    fn edit<'a>(
        &'a self,
        _: Id<MessageMarker>,
        _: &'a Outgoing,
    ) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn a_notice_is_not_repeated_while_the_bot_cannot_save() {
    for notice in [
        "INSERT INTO verification_marks VALUES ('deleted_meanwhile:1800000000', 0)",
        "INSERT INTO verification_notices VALUES (1, 400, 401, 1800000000, 0)",
    ] {
        let mut bot = Bot::new();
        bot.round().await;
        bot.run(notice).await;
        let officers = Arc::new(FillsUp {
            store: bot.fakes.context.store.clone(),
            posted: Mutex::default(),
        });
        let mut senders = senders(&bot.fakes.world);
        senders.officers = officers.clone();
        bot.use_senders(senders);
        for _ in 0..60 {
            bot.round().await;
            bot.fakes.clock.advance(60);
        }
        assert_eq!(*officers.posted.lock().unwrap(), 1, "{notice}");
    }
}

/// Leaving the server ends what the bot owes, but nobody has to check anything.
#[tokio::test]
async fn someone_who_leaves_meanwhile_is_no_deletion() {
    let leaves = "DELETE FROM verification_roles_due";
    let (bot, before) = role_given_while(true, Moment::Before, leaves, Ok(())).await;
    assert_eq!(roles_given(&before), 0);
    assert_eq!(notices(&before), [""; 0]);
    assert_eq!(bot.number("SELECT count(*) FROM role_log").await, 0);
    let (bot, during) = role_given_while(true, Moment::During, leaves, Ok(())).await;
    assert_eq!(notices(&during), [""; 0]);
    let done = "SELECT count(*) FROM role_log WHERE status = 'done'";
    assert_eq!(bot.number(done).await, 1);
}

// ---- Two at once, and two accounts ----

#[tokio::test]
async fn two_clicks_at_once_count_once() {
    let bot = Bot::new();
    let (one, two) = tokio::join!(bot.email(PERSON, EMAIL), bot.email(PERSON, EMAIL));
    drop((one, two));
    let effects = bot.fakes.world.effects();
    let mails = effects
        .iter()
        .filter(|effect| matches!(effect, Effect::Mail { .. }));
    assert_eq!(mails.count(), 1);

    let (_, code) = mailed(&effects).unwrap();
    tokio::join!(bot.code(PERSON, &code), bot.code(PERSON, &code));
    let effects = bot.fakes.world.effects();
    assert_eq!(roles_given(&effects), 1);
    let texts: Vec<_> = edits(&effects)
        .iter()
        .map(|edit| edit.text.clone())
        .collect();
    assert!(
        texts.contains(&bot.feature.0.texts.already_verified),
        "{texts:?}"
    );
    assert_eq!(bot.number("SELECT count(*) FROM members").await, 1);
}

#[tokio::test]
async fn one_membership_links_to_one_account() {
    let bot = Bot::new();
    bot.run("INSERT INTO members VALUES (401, 'm-1', 0)").await;
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    let refused = bot.code(PERSON, &code).await;
    assert_eq!(roles_given(&refused), 0);
    assert_eq!(answer(&refused).text, bot.feature.0.texts.other_account);
    assert_eq!(buttons(answer(&refused)), ["roles:help:second-account"]);
    let notice = notices(&refused)[0];
    assert!(
        notice.contains("<@400>") && notice.contains("<@401>"),
        "{notice}"
    );
    assert!(!notice.contains("uw.edu"), "{notice}");
    assert_eq!(bot.number("SELECT discord_id FROM members").await, 401);
    // Officers can be shown that this was proven, and not only claimed.
    let proven = "SELECT coalesce(sum(discord_id), 0) FROM verification_second_accounts";
    assert_eq!(bot.number(proven).await, 400);

    // Once the other person's data is deleted, this account can verify, and nothing is left over.
    bot.run("DELETE FROM members WHERE discord_id = 401").await;
    bot.fakes.clock.advance(61);
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    assert_eq!(roles_given(&bot.code(PERSON, &code).await), 1);
    assert_eq!(bot.number(proven).await, 0);

    // And one account to one membership.
    let bot = Bot::new();
    bot.run("INSERT INTO members VALUES (400, 'm-9', 0)").await;
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    let refused = bot.code(PERSON, &code).await;
    assert_eq!(roles_given(&refused), 0);
    assert!(notices(&refused)[0].contains("second membership"));
    assert_eq!(bot.number(proven).await, 0, "a different case");
}

/// The bot ran before with the first two migrations, and people used it.
#[tokio::test]
async fn a_database_from_before_the_notices_keeps_its_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bot.sqlite3");
    drop(Store::open(&path).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "DROP TRIGGER verification_notices_forget_linked;
         DROP TABLE verification_notices;
         DELETE FROM migrations WHERE owner = 'verification' AND number = 3;
         INSERT INTO members VALUES (401, 'm-1', 0);
         INSERT INTO verification_second_accounts VALUES (400, 1800000000);
         INSERT INTO verification_requests (id, at, discord_id, address_hash, used_up)
         VALUES ('r', 1800000000, 400, x'00', 1);",
    )
    .unwrap();
    drop(db);
    let store = Store::open(&path).unwrap();
    let counts = store.call(|db| {
        db.query_row(
            "SELECT (SELECT count(*) FROM members),
                 (SELECT count(*) FROM verification_second_accounts),
                 (SELECT sum(used_up) FROM verification_requests),
                 (SELECT count(*) FROM verification_notices)",
            [],
            |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?, row.get::<_, i64>(3)?]),
        )
    });
    assert_eq!(counts.await.unwrap(), [1, 1, 1, 0]);
}

/// Says that others can see the officer channel until told otherwise.
struct Privacy(Mutex<Result<(), NotPrivate>>);

impl ChannelPrivacy for Privacy {
    fn check<'a>(&'a self, _: &'a Audience) -> Boxed<'a, Result<(), NotPrivate>> {
        let answer = self.0.lock().unwrap().clone();
        Box::pin(async move { answer })
    }
}

impl Bot {
    /// Holds officer notices back from now on.
    fn hold_back(&mut self) -> (Arc<OfficerChannel>, Arc<Privacy>) {
        let seen = Err(NotPrivate::Unknown(BROKEN));
        let privacy = Arc::new(Privacy(Mutex::new(seen)));
        let channel = OfficerChannel::new(Id::new(CHANNEL), Audience::default(), privacy.clone());
        channel.note_connection(true);
        let channel = Arc::new(channel);
        let outbound = self.fakes.context.outbound.clone();
        self.fakes.context.outbound = outbound.with_officer_channel(channel.clone());
        (channel, privacy)
    }

    /// Someone enters the right code for `EMAIL`.
    async fn right_code(&self, who: u64) -> Vec<Effect> {
        let (_, code) = mailed(&self.email(who, EMAIL).await).unwrap();
        self.code(who, &code).await
    }
}

#[tokio::test]
async fn a_second_account_is_reported_once_the_officer_channel_is_private() {
    let mut bot = Bot::new();
    bot.run("INSERT INTO members VALUES (401, 'm-1', 0), (402, 'm-9', 0)")
        .await;
    bot.fakes.world.join(member(402, &[]));
    bot.hold_back();
    for who in [PERSON, 402] {
        let refused = bot.right_code(who).await;
        // The person hears the same as always.
        assert_eq!(answer(&refused).text, bot.feature.0.texts.other_account);
        assert_eq!(notices(&refused), [""; 0]);
    }
    bot.round().await;

    bot.restart();
    let (channel, privacy) = bot.hold_back();
    channel.check_when_due().await;
    let (logs, _guard) = Logs::collect(tracing::Level::INFO);
    for _ in 0..5 {
        assert_eq!(notices(&bot.round().await), [""; 0]);
        bot.fakes.clock.advance(DAY);
    }
    assert!(!logs.text().contains("second account"), "{}", logs.text());

    *privacy.0.lock().unwrap() = Ok(());
    channel.note_change();
    channel.check_when_due().await;
    let told = bot.round().await;
    let mut told = notices(&told);
    told.sort_unstable();
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[0].starts_with("<@400> entered the right code"));
    assert!(told[0].contains("linked to <@401>"), "{}", told[0]);
    assert!(told[1].starts_with("<@402> entered the right code"));
    for _ in 0..3 {
        bot.fakes.clock.advance(DAY);
        assert_eq!(notices(&bot.round().await), [""; 0]);
    }
}

#[tokio::test]
async fn a_notice_that_waits_goes_with_the_data_of_either_person() {
    const WAITING: &str = "SELECT count(*) FROM verification_notices";
    let started = async || {
        let mut bot = Bot::new();
        bot.run("INSERT INTO members VALUES (401, 'm-1', 0)").await;
        bot.round().await;
        bot.hold_back();
        // A second press does not make a second notice.
        for _ in 0..2 {
            bot.right_code(PERSON).await;
            bot.fakes.clock.advance(61);
        }
        assert_eq!(bot.number(WAITING).await, 1);
        bot
    };
    // The other person's data is deleted.
    let bot = started().await;
    bot.run("DELETE FROM members WHERE discord_id = 401").await;
    assert_eq!(bot.number(WAITING).await, 0);
    // This person leaves.
    let bot = started().await;
    bot.send(left(PERSON)).await.0.unwrap();
    assert_eq!(bot.number(WAITING).await, 0);
    // Nobody could be told for 30 days.
    for practice_mode in [false, true] {
        let mut bot = started().await;
        if practice_mode {
            bot.restart_with(true);
        }
        bot.fakes.clock.advance(29 * DAY);
        bot.round().await;
        assert_eq!(bot.number(WAITING).await, 1, "{practice_mode}");
        bot.fakes.clock.advance(DAY);
        bot.round().await;
        assert_eq!(bot.number(WAITING).await, 0, "{practice_mode}");
    }
}

/// Posts every notice, but loses the answers until told otherwise. Keeps the nonces.
struct Forgetful {
    fails: Mutex<Option<SendError>>,
    nonces: Mutex<Vec<Option<u64>>>,
}

impl crate::outbound::OfficerNotices for Forgetful {
    fn notify<'a>(
        &'a self,
        _: &'a Outgoing,
        nonce: Option<u64>,
    ) -> Boxed<'a, Result<Id<MessageMarker>, SendError>> {
        self.nonces.lock().unwrap().push(nonce);
        let result = self.fails.lock().unwrap().map_or(Ok(Id::new(500)), Err);
        Box::pin(async move { result })
    }

    fn edit<'a>(
        &'a self,
        _: Id<MessageMarker>,
        _: &'a Outgoing,
    ) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn a_lost_answer_does_not_repeat_the_notice_and_a_refusal_waits_longer() {
    for (error, wait) in [(BROKEN, 60), (SendError::Refused("synthetic"), 60 * 60)] {
        let mut bot = Bot::new();
        bot.run("INSERT INTO members VALUES (401, 'm-1', 0)").await;
        bot.round().await;
        let officers = Arc::new(Forgetful {
            fails: Mutex::new(Some(error)),
            nonces: Mutex::default(),
        });
        let mut senders = senders(&bot.fakes.world);
        senders.officers = officers.clone();
        bot.use_senders(senders);
        let tries = || officers.nonces.lock().unwrap().len();

        let refused = bot.right_code(PERSON).await;
        assert_eq!(answer(&refused).text, bot.feature.0.texts.other_account);
        assert_eq!(tries(), 1);
        bot.fakes.clock.advance(wait - 1);
        bot.round().await;
        assert_eq!(tries(), 1);
        *officers.fails.lock().unwrap() = None;
        bot.fakes.clock.advance(1);
        bot.round().await;
        assert_eq!(tries(), 2);
        // Told now. The next one is another message.
        bot.fakes.clock.advance(61);
        bot.right_code(PERSON).await;
        bot.round().await;
        let nonces = officers.nonces.lock().unwrap().clone();
        assert_eq!(nonces.len(), 3);
        assert!(nonces[0].is_some());
        assert_eq!(nonces[0], nonces[1], "Discord can tell that it is the same");
        assert_ne!(nonces[1], nonces[2]);
    }
}

#[tokio::test]
async fn a_proven_second_account_is_forgotten_after_leaving_or_thirty_days() {
    let proven = "SELECT count(*) FROM verification_second_accounts";
    let mut bot = Bot::new();
    bot.run("INSERT INTO verification_second_accounts VALUES (400, 1800000000), (401, 1800000000)")
        .await;
    bot.send(left(PERSON)).await.0.unwrap();
    assert_eq!(bot.number(proven).await, 1);
    bot.fakes.clock.advance(30 * DAY - 1);
    bot.round().await;
    assert_eq!(bot.number(proven).await, 1);
    bot.fakes.clock.advance(DAY);
    bot.round().await;
    assert_eq!(bot.number(proven).await, 0);
}

#[tokio::test]
async fn someone_who_came_back_gets_the_role_again() {
    let bot = Bot::new();
    bot.run("INSERT INTO members VALUES (400, 'm-1', 0)").await;
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    assert_eq!(roles_given(&bot.code(PERSON, &code).await), 1);
}

// ---- People who cannot verify now ----

#[tokio::test]
async fn only_people_who_finished_joining_can_verify() {
    let bot = Bot::new();
    let texts = &bot.feature.0.texts;
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    let mut pending = member(PERSON, &[]);
    pending.pending = true;
    bot.fakes.world.join(pending);
    assert_eq!(answer(&bot.code(PERSON, &code).await).text, texts.screening);
    bot.fakes.world.members.lock().unwrap().clear();
    assert_eq!(
        answer(&bot.code(PERSON, &code).await).text,
        texts.not_in_server
    );
    assert_eq!(
        answer(&bot.email(PERSON, EMAIL).await).text,
        texts.not_in_server
    );
    assert_eq!(roles_given(&bot.fakes.world.effects()), 0);
}

fn joined(member: &Member) -> Incoming {
    let id = Id::new(crate::testing::GUILD);
    let member = member.clone();
    Incoming::MemberJoined(Arc::new(MemberAdd {
        guild_id: id,
        member,
    }))
}

fn updated(member: &Member) -> Incoming {
    let mut update = serde_json::to_value(member).unwrap();
    update["guild_id"] = json!(crate::testing::GUILD.to_string());
    let update: MemberUpdate = serde_json::from_value(update).unwrap();
    Incoming::MemberUpdated(Arc::new(update))
}

fn left(who: u64) -> Incoming {
    let user = member(who, &[]).user;
    let guild_id = Id::new(crate::testing::GUILD);
    Incoming::MemberLeft(Arc::new(MemberRemove { guild_id, user }))
}

#[tokio::test]
async fn leaving_ends_a_verification() {
    let bot = Bot::new();
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    bot.send(left(PERSON)).await.0.unwrap();
    // Back again at once, but the code is gone.
    let old = bot.code(PERSON, &code).await;
    assert_eq!(answer(&old).text, bot.feature.0.texts.no_code);
}

// ---- Restarts ----

#[tokio::test]
async fn a_code_survives_a_restart() {
    let mut bot = Bot::new();
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    bot.code(PERSON, wrong(&code)).await;
    bot.restart();
    let retried = bot.code(PERSON, wrong(&code)).await;
    let expected = bot.feature.0.texts.wrong_code.replace("{left}", "3");
    assert_eq!(answer(&retried).text, expected, "tries are not given back");
    assert_eq!(roles_given(&bot.code(PERSON, &code).await), 1);
    assert_eq!(
        bot.fakes
            .world
            .effects()
            .iter()
            .filter(|effect| matches!(effect, Effect::Mail { .. }))
            .count(),
        1
    );
}

#[tokio::test]
async fn a_role_that_was_owed_is_given_after_a_restart() {
    let mut bot = Bot::new();
    // As if the bot had stopped between accepting the code and giving the role.
    bot.run(
        "INSERT INTO members VALUES (400, 'm-1', 0);
         INSERT INTO verification_roles_due (discord_id, due_at) VALUES (400, 0)",
    )
    .await;
    bot.restart();
    assert_eq!(roles_given(&bot.round().await), 1);
    bot.fakes.clock.advance(DAY);
    assert_eq!(roles_given(&bot.round().await), 0);
}

// ---- Failing services ----

#[tokio::test]
async fn a_failing_lookup_is_said_and_does_not_count_for_the_address() {
    for address in [EMAIL, UNKNOWN] {
        let mut bot = Bot::new();
        let working = bot.fakes.context.member_lookup.clone();
        let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
        bot.fakes.context.member_lookup = Arc::new(Broken(BROKEN));
        for (count, told) in [(1, 1), (2, 0)] {
            bot.fakes.clock.advance(61);
            let form = form("verification:email", &[("value", address)]);
            let (result, failed) = bot.send(Incoming::Interaction(Arc::new(form))).await;
            assert_eq!(result, Err(Failure("synthetic")));
            assert_eq!(edits(&failed)[1].text, bot.feature.0.texts.trouble);
            assert_eq!(notices(&failed).len(), told, "{count}");
        }
        let counted = "SELECT count(*) * 10 + count(address_hash) FROM verification_requests";
        assert_eq!(bot.number(counted).await, 31);
        // The earlier code still works.
        bot.fakes.context.member_lookup = working;
        assert_eq!(roles_given(&bot.code(PERSON, &code).await), 1);
    }
}

#[tokio::test]
async fn when_discord_fails_the_role_comes_later() {
    let mut bot = Bot::new();
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    let mut broken = senders(&bot.fakes.world);
    broken.roles = Arc::new(Broken(BROKEN));
    bot.use_senders(broken);
    let done = bot.code(PERSON, &code).await;
    assert!(
        answer(&done)
            .text
            .starts_with(&bot.feature.0.texts.role_delayed)
    );
    assert!(notices(&done)[0].contains("Member role"));
    // Still failing: tried again, but less and less often.
    for _ in 0..200 {
        bot.fakes.clock.advance(60);
        bot.round().await;
    }
    let tries = bot
        .number("SELECT count(*) FROM role_log WHERE status = 'failed'")
        .await;
    assert!((4..8).contains(&tries), "{tries}");
    bot.use_senders(senders(&bot.fakes.world));
    bot.fakes.clock.advance(6 * 60 * 60);
    assert_eq!(roles_given(&bot.round().await), 1);
    bot.fakes.clock.advance(DAY);
    assert_eq!(roles_given(&bot.round().await), 0);
}

#[tokio::test]
async fn when_everything_fails_nothing_is_counted_or_sent() {
    let mut bot = Bot::new();
    bot.fakes.world.fail_with(Some(BROKEN));
    for interaction in [
        press("start"),
        press("remind"),
        form("verification:email", &[("value", EMAIL)]),
        form("verification:code", &[("value", "123456")]),
        command(BUTTON_COMMAND),
    ] {
        let (result, _) = bot.send(Incoming::Interaction(Arc::new(interaction))).await;
        assert_eq!(result, Err(Failure("synthetic")));
    }
    bot.round().await;
    bot.fakes.world.fail_with(None);
    assert_eq!(bot.fakes.world.effects(), []);
    assert_eq!(
        bot.number("SELECT count(*) FROM verification_requests")
            .await,
        0
    );
}

/// Answers the first response, then fails, like an interaction that was lost midway.
struct LosesEdits(Arc<FakeWorld>);

impl crate::outbound::InteractionReplies for LosesEdits {
    fn respond<'a>(
        &'a self,
        to: &'a Interaction,
        response: &'a twilight_model::http::interaction::InteractionResponse,
    ) -> Boxed<'a, Result<(), SendError>> {
        self.0.respond(to, response)
    }

    fn edit<'a>(&'a self, _: &'a Interaction, _: &'a Outgoing) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async { Err(BROKEN) })
    }
}

#[tokio::test]
async fn a_request_that_could_not_be_answered_sends_nothing() {
    let mut bot = Bot::new();
    bot.fakes.context.interactions = Arc::new(LosesEdits(bot.fakes.world.clone()));
    let form = form("verification:email", &[("value", EMAIL)]);
    let (result, effects) = bot.send(Incoming::Interaction(Arc::new(form))).await;
    assert!(result.is_err());
    assert!(mailed(&effects).is_none());
    assert_eq!(
        bot.number("SELECT count(*) FROM verification_requests")
            .await,
        0
    );
}

// ---- Invitations and reminders ----

/// Someone who joined this many seconds after the fake clock's start.
fn newcomer(who: u64, after: i64) -> Member {
    let mut member = member(who, &[]);
    member.joined_at = Some(Timestamp::from_secs(1_800_000_000 + after).unwrap());
    member
}

const INVITE: [&str; 3] = [
    "verification:start",
    "verification:remind",
    "verification:decline",
];

fn invite(who: u64) -> Vec<(u64, Vec<String>)> {
    vec![(who, INVITE.map(str::to_owned).to_vec())]
}

impl Bot {
    /// What the officers' command does: every table with a person, except those ending in _met.
    async fn forget(&self, who: u64) {
        let tables = "SELECT group_concat(name) FROM sqlite_schema AS t WHERE type = 'table'
             AND EXISTS (SELECT 1 FROM pragma_table_info(t.name) WHERE name = 'discord_id')
             AND name NOT LIKE '%\\_met' ESCAPE '\\'";
        let store = &self.fakes.context.store;
        let forgotten = store.call(move |db| {
            let tables: String = db.query_row(tables, [], |row| row.get(0))?;
            assert!(tables.contains("verification_people"), "{tables}");
            for table in tables.split(',') {
                let delete = format!("DELETE FROM {table} WHERE discord_id = ?1");
                db.execute(&delete, [who.cast_signed()])?;
            }
            Ok(())
        });
        forgotten.await.unwrap();
    }

    /// Joins and gets the invitation.
    async fn invited(&mut self, who: u64) {
        self.round().await;
        self.fakes.clock.advance(60);
        let member = newcomer(who, 60);
        self.fakes.world.join(member.clone());
        self.send(joined(&member)).await.0.unwrap();
        assert_eq!(messages(&self.round().await), invite(who));
    }

    /// Every message in this many days, with three rounds a day.
    async fn days(&mut self, days: i64) -> Vec<(u64, Vec<String>)> {
        let mut effects = Vec::new();
        for _ in 0..days * 3 {
            self.fakes.clock.advance(DAY / 3);
            effects.extend(self.round().await);
        }
        messages(&effects)
    }
}

#[tokio::test]
async fn people_who_were_here_first_are_never_contacted() {
    let mut bot = Bot::new();
    bot.fakes.world.join(member(401, &[MEMBER_ROLE]));
    assert_eq!(bot.days(10).await, []);
    bot.restart();
    assert_eq!(bot.days(10).await, []);
}

#[tokio::test]
async fn a_new_person_gets_one_invitation() {
    let mut bot = Bot::new();
    bot.invited(401).await;
    assert_eq!(bot.days(10).await, []);
    // Neither a restart, a repeated event nor joining again brings another one.
    bot.restart();
    bot.send(joined(&newcomer(401, 60))).await.0.unwrap();
    bot.send(left(401)).await.0.unwrap();
    bot.send(joined(&newcomer(401, 11 * DAY))).await.0.unwrap();
    assert_eq!(bot.days(10).await, []);
}

#[tokio::test]
async fn an_invitation_waits_for_join_screening() {
    let mut bot = Bot::new();
    bot.round().await;
    for who in [401, 402] {
        let mut pending = newcomer(who, 60);
        pending.pending = true;
        bot.fakes.world.join(pending.clone());
        bot.send(joined(&pending)).await.0.unwrap();
        bot.send(updated(&pending)).await.0.unwrap();
    }
    bot.fakes.clock.advance(120);
    assert_eq!(messages(&bot.round().await), []);
    // One event arrives. The other is lost, and the regular check finds it.
    bot.fakes.world.join(newcomer(401, 60));
    bot.fakes.world.join(newcomer(402, 60));
    bot.send(updated(&newcomer(401, 60))).await.0.unwrap();
    assert_eq!(messages(&bot.round().await), invite(401));
    assert_eq!(messages(&bot.round().await), []);
    // The whole list of members is read every 6 hours, not more often.
    bot.fakes.clock.advance(6 * 60 * 60 - 180);
    assert_eq!(messages(&bot.round().await), []);
    bot.fakes.clock.advance(60);
    assert_eq!(messages(&bot.round().await), invite(402));
}

#[tokio::test]
async fn people_missed_during_downtime_are_invited_one_at_a_time() {
    let mut bot = Bot::new();
    bot.round().await;
    bot.fakes.clock.advance(DAY);
    for who in 401..=405 {
        bot.fakes.world.join(newcomer(who, 60));
    }
    bot.fakes.world.join({
        let mut verified = newcomer(406, 60);
        verified.roles.push(Id::new(MEMBER_ROLE));
        verified
    });
    let mut other_bot = member_json(407, &[]);
    other_bot["user"]["bot"] = json!(true);
    let mut other_bot: Member = serde_json::from_value::<Value>(other_bot)
        .and_then(serde_json::from_value)
        .unwrap();
    other_bot.joined_at = newcomer(407, 60).joined_at;
    bot.fakes.world.join(other_bot);
    bot.restart();
    for who in 401..=405 {
        assert_eq!(messages(&bot.round().await), invite(who));
    }
    assert_eq!(bot.days(5).await, []);
}

/// After officers deleted what the bot knew about someone, it must not greet them again.
#[tokio::test]
async fn a_forgotten_person_is_not_contacted_again() {
    let mut bot = Bot::new();
    bot.invited(401).await;
    bot.forget(401).await;
    bot.send(joined(&newcomer(401, 60))).await.0.unwrap();
    bot.restart();
    assert_eq!(bot.days(5).await, []);
    let kept = "SELECT count(*) FROM verification_people WHERE discord_id = 401";
    assert_eq!(
        bot.number(kept).await,
        0,
        "nothing is stored about them again"
    );
}

#[tokio::test]
async fn a_reminder_comes_once_and_only_if_asked_for() {
    let mut bot = Bot::new();
    bot.invited(401).await;
    let texts = bot.feature.0.texts.clone();
    for _ in 0..2 {
        let asked = bot.act(by(401, button("verification:remind", false))).await;
        assert_eq!(answer(&asked).text, texts.reminder_set);
    }
    bot.fakes.clock.advance(3 * DAY - 60);
    assert_eq!(messages(&bot.round().await), []);
    bot.restart();
    bot.fakes.clock.advance(60);
    let reminder = vec![(401, vec!["verification:start".to_owned()])];
    assert_eq!(messages(&bot.round().await), reminder);
    let asked = bot.act(by(401, button("verification:remind", false))).await;
    assert_eq!(answer(&asked).text, texts.reminder_used);
    assert_eq!(bot.days(10).await, []);
}

/// They must not get the invitation a second time instead.
#[tokio::test]
async fn a_reminder_waits_for_join_screening_too() {
    let mut bot = Bot::new();
    bot.invited(401).await;
    bot.act(by(401, press("remind"))).await;
    // They left and came back meanwhile, and the bot missed the events.
    let mut pending = newcomer(401, 60);
    pending.pending = true;
    bot.fakes.world.join(pending);
    assert_eq!(bot.days(4).await, []);
    bot.fakes.world.join(newcomer(401, 60));
    bot.send(updated(&newcomer(401, 60))).await.0.unwrap();
    let reminder = vec![(401, vec!["verification:start".to_owned()])];
    assert_eq!(bot.days(1).await, reminder);
}

/// PRIVACY.md says so. Here the event about leaving was lost.
#[tokio::test]
async fn leaving_ends_a_reminder() {
    let mut bot = Bot::new();
    bot.invited(401).await;
    bot.act(by(401, press("remind"))).await;
    let gone = Id::new(401);
    bot.fakes.world.members.lock().unwrap().remove(&gone);
    assert_eq!(bot.days(4).await, []);
    bot.fakes.world.join(newcomer(401, 5 * DAY));
    bot.send(joined(&newcomer(401, 5 * DAY))).await.0.unwrap();
    assert_eq!(bot.days(1).await, []);
}

#[tokio::test]
async fn no_thanks_and_verifying_both_cancel_the_reminder() {
    let mut bot = Bot::new();
    bot.invited(401).await;
    bot.act(by(401, press("remind"))).await;
    let declined = bot.act(by(401, press("decline"))).await;
    assert_eq!(answer(&declined).text, bot.feature.0.texts.declined);
    assert_eq!(bot.days(5).await, []);

    let mut bot = Bot::new();
    bot.invited(401).await;
    bot.act(by(401, press("remind"))).await;
    let mut verified = newcomer(401, 60);
    verified.roles.push(Id::new(MEMBER_ROLE));
    bot.fakes.world.join(verified);
    assert_eq!(bot.days(5).await, []);
}

/// Lets a new person join while direct messages fail, and returns the bot.
async fn joined_with_broken_messages(error: SendError) -> Bot {
    let mut bot = Bot::new();
    bot.round().await;
    let mut broken = senders(&bot.fakes.world);
    broken.direct_messages = Arc::new(Broken(error));
    bot.use_senders(broken);
    bot.fakes.clock.advance(60);
    bot.fakes.world.join(newcomer(401, 60));
    bot.send(joined(&newcomer(401, 60))).await.0.unwrap();
    bot
}

#[tokio::test]
async fn closed_messages_are_never_tried_again() {
    let mut bot = joined_with_broken_messages(SendError::Closed).await;
    bot.round().await;
    bot.use_senders(senders(&bot.fakes.world));
    assert_eq!(bot.days(5).await, []);
}

#[tokio::test]
async fn when_discord_limits_messages_all_of_them_stop_for_a_day() {
    let mut bot = joined_with_broken_messages(SendError::Limited).await;
    let limited = bot.round().await;
    assert!(notices(&limited)[0].contains("paused"), "{limited:?}");
    bot.use_senders(senders(&bot.fakes.world));
    bot.restart();
    bot.fakes.clock.advance(DAY - 1);
    assert_eq!(messages(&bot.round().await), []);
    bot.fakes.clock.advance(1);
    assert_eq!(messages(&bot.round().await), invite(401));
}

#[tokio::test]
async fn an_unclear_failure_is_never_tried_again() {
    let mut bot = joined_with_broken_messages(BROKEN).await;
    bot.round().await;
    bot.use_senders(senders(&bot.fakes.world));
    assert_eq!(bot.days(5).await, []);
}

#[tokio::test]
async fn a_message_that_was_certainly_not_sent_is_tried_again() {
    let mut bot = joined_with_broken_messages(NOT_SENT).await;
    let failed = bot.round().await;
    // Officers hear nothing, and nobody else has to wait.
    assert_eq!(failed, []);
    bot.use_senders(senders(&bot.fakes.world));
    bot.fakes.world.join(newcomer(402, 60));
    bot.send(joined(&newcomer(402, 60))).await.0.unwrap();
    assert_eq!(messages(&bot.round().await), invite(402));
    assert_eq!(bot.days(5).await, invite(401));
}

#[tokio::test]
async fn an_outage_before_sending_does_not_use_up_the_invitation() {
    let mut bot = Bot::new();
    bot.round().await;
    bot.fakes.clock.advance(60);
    bot.fakes.world.join(newcomer(401, 60));
    bot.send(joined(&newcomer(401, 60))).await.0.unwrap();
    bot.fakes.world.fail_with(Some(BROKEN));
    for _ in 0..10 {
        bot.round().await;
        bot.fakes.clock.advance(10 * 60);
    }
    bot.fakes.world.fail_with(None);
    assert_eq!(messages(&bot.round().await), invite(401));
}

#[tokio::test]
async fn a_message_that_may_have_been_sent_is_not_repeated_after_a_restart() {
    let mut bot = Bot::new();
    bot.round().await;
    bot.run(
        "INSERT INTO verification_people VALUES
         (401, 'inviting', 0), (402, 'reminding', 0)",
    )
    .await;
    bot.fakes.world.join(newcomer(401, 60));
    bot.fakes.world.join(newcomer(402, 60));
    bot.restart();
    assert_eq!(bot.days(5).await, []);
}

#[tokio::test]
async fn someone_who_left_is_not_contacted() {
    let mut bot = Bot::new();
    bot.round().await;
    bot.send(joined(&newcomer(401, 60))).await.0.unwrap();
    // The event about leaving was lost.
    assert_eq!(messages(&bot.round().await), []);
    // Never contacted, so coming back starts over.
    bot.fakes.clock.advance(DAY);
    bot.fakes.world.join(newcomer(401, DAY));
    bot.send(joined(&newcomer(401, DAY))).await.0.unwrap();
    assert_eq!(messages(&bot.round().await), invite(401));
}

#[tokio::test]
async fn nothing_is_kept_about_someone_who_left_uncontacted() {
    const UNCONTACTED: &str =
        "SELECT (SELECT count(*) FROM verification_people WHERE discord_id = 401)
         + (SELECT count(*) FROM verification_met WHERE discord_id = 401)";
    let mut bot = Bot::new();
    bot.invited(402).await;
    bot.send(joined(&newcomer(401, 60))).await.0.unwrap();
    assert_eq!(bot.number(UNCONTACTED).await, 2);
    bot.send(left(401)).await.0.unwrap();
    assert_eq!(bot.number(UNCONTACTED).await, 0);
    // Someone who was contacted stays known, so that they are not invited twice.
    bot.send(left(402)).await.0.unwrap();
    let met = "SELECT count(*) FROM verification_met WHERE discord_id = 402";
    assert_eq!(bot.number(met).await, 1);
}

// ---- Practice mode, the command and settings ----

#[tokio::test]
async fn people_from_the_old_bot_get_no_invitation() {
    let mut bot = Bot::new();
    // 401 said STOP, 402 was only met and 403 already had an invitation cancelled.
    bot.run(
        "INSERT INTO verification_met VALUES (401), (402), (403);
         INSERT INTO verification_people VALUES (401, 'declined', 0), (403, 'seen', 0);",
    )
    .await;
    bot.restart();
    bot.round().await;
    for who in [401, 402, 403, 404] {
        bot.fakes.world.join(newcomer(who, 60));
        bot.send(joined(&newcomer(who, 60))).await.0.unwrap();
    }
    assert_eq!(bot.days(5).await, invite(404));
    for who in [401, 402, 403] {
        bot.send(left(who)).await.0.unwrap();
        bot.send(joined(&newcomer(who, 6 * DAY))).await.0.unwrap();
    }
    assert_eq!(bot.days(5).await, []);
}

#[tokio::test]
async fn practice_mode_contacts_nobody() {
    let mut bot = Bot::with(Fakes::with_practice_mode(true));
    bot.round().await;
    bot.fakes.clock.advance(60);
    bot.fakes.world.join(newcomer(401, 60));
    bot.send(joined(&newcomer(401, 60))).await.0.unwrap();
    bot.round().await;
    assert_eq!(bot.fakes.world.effects(), []);
    // The person who pressed is answered, but gets no email.
    let sent = bot.email(PERSON, EMAIL).await;
    assert_eq!(answer(&sent).text, bot.feature.0.texts.code_sent);
    assert_eq!(sent.len(), 2);
    let posted = bot.act(officer_command_press()).await;
    assert!(answer(&posted).text.contains("Practice mode"));
    assert_eq!(posted.len(), 2);
}

#[tokio::test]
async fn practice_mode_uses_up_no_invitation_and_no_reminder() {
    let mut bot = Bot::with(Fakes::with_practice_mode(true));
    // Here at the very first start, so never contacted.
    bot.fakes.world.join(newcomer(399, 0));
    bot.round().await;
    for who in [401, 402, 403, 404] {
        bot.fakes.world.join(newcomer(who, 60));
        bot.send(joined(&newcomer(who, 60))).await.0.unwrap();
    }
    bot.act(by(402, press("remind"))).await;
    bot.act(by(403, press("decline"))).await;
    // Discord sends no event for this one to the bot.
    bot.fakes
        .world
        .members
        .lock()
        .unwrap()
        .remove(&Id::new(404));
    bot.restart_with(true);
    assert_eq!(bot.days(5).await, []);
    let practiced = "SELECT count(*) FROM verification_people
         WHERE stage IN ('invite_practiced', 'reminder_practiced')";
    assert_eq!(bot.number(practiced).await, 2);

    bot.restart();
    let reminder = (402, vec!["verification:start".to_owned()]);
    assert_eq!(messages(&bot.round().await).len(), 1, "one for each round");
    let mut sent = messages(&bot.fakes.world.effects());
    sent.extend(messages(&bot.round().await));
    sent.sort();
    assert_eq!(sent, [invite(401), vec![reminder]].concat());
    bot.restart();
    assert_eq!(bot.days(5).await, []);
}

fn officer_command_press() -> Interaction {
    let mut press = command(BUTTON_COMMAND);
    press.member.as_mut().unwrap().roles = vec![Id::new(OFFICER_ROLE)];
    press
}

#[tokio::test]
async fn only_officers_can_post_the_button() {
    let bot = Bot::new();
    let refused = bot.act(command(BUTTON_COMMAND)).await;
    assert!(answer(&refused).text.contains("Only officers"));
    assert_eq!(refused.len(), 2);
    let posted = bot.act(officer_command_press()).await;
    let Effect::ChannelMessage {
        channel,
        reply_to: None,
        message,
    } = &posted[1]
    else {
        panic!("{posted:?}");
    };
    assert_eq!(channel.get(), CHANNEL);
    assert_eq!(buttons(message), ["verification:start", "roles:help:asked"]);
    let [command] = bot.feature.commands().try_into().unwrap();
    assert_eq!(command.name, BUTTON_COMMAND);
}

/// Registers with these settings. A value that starts with `file:` is written to a file.
fn register_with(changes: &[(&'static str, &str)]) -> (Registry, String) {
    let dir = tempfile::tempdir().unwrap();
    let mut settings: std::collections::HashMap<&str, String> = [
        ("VERIFICATION_MEMBER_ROLE_ID", "800"),
        ("VERIFICATION_OFFICER_ROLE_ID", "801"),
        ("VERIFICATION_LOOKUP_URL", "https://example.com/"),
        ("VERIFICATION_LOOKUP_TOKEN_FILE", "file:lookup"),
        ("VERIFICATION_RESEND_KEY_FILE", "file:resend"),
        ("VERIFICATION_EMAIL_FROM", "cseed <bot@example.com>"),
        (
            "VERIFICATION_CODE_KEY_FILE",
            "file:synthetic-code-key-0123456789abcdef",
        ),
        (
            "VERIFICATION_ADDRESS_KEY_FILE",
            "file:synthetic-address-key-0123456789abc",
        ),
    ]
    .into_iter()
    .chain(changes.iter().copied())
    .map(|(name, value)| (name, value.to_owned()))
    .collect();
    for (name, value) in &mut settings {
        if let Some(contents) = value.strip_prefix("file:") {
            let path = dir.path().join(name);
            fs::write(&path, contents).unwrap();
            *value = path.to_str().unwrap().to_owned();
        }
    }
    let get = |name: &str| settings.get(name).cloned();
    let mut reader = Reader::new(&get);
    let mut registry = Registry::default();
    register(&mut reader, &mut registry);
    (registry, reader.finish().to_string())
}

const NO_PROBLEMS: &str = "invalid settings:";

#[test]
fn it_is_on_with_all_settings_and_off_with_none() {
    let (registry, problems) = register_with(&[]);
    assert_eq!(problems, NO_PROBLEMS);
    assert_eq!(registry.features.len(), 1);
    assert!(registry.mail.is_some() && registry.member_lookup.is_some());
    assert!(registry.account_list.is_none(), "its secret is optional");
    let (registry, problems) = register_with(&[("VERIFICATION_LINK_TOKEN_FILE", "file:link")]);
    assert_eq!(problems, NO_PROBLEMS);
    assert!(registry.account_list.is_some());

    let nothing = |_: &str| None;
    let mut reader = Reader::new(&nothing);
    let mut registry = Registry::default();
    register(&mut reader, &mut registry);
    assert_eq!(reader.finish().to_string(), NO_PROBLEMS);
    assert!(registry.features.is_empty() && registry.mail.is_none());
}

#[test]
fn bad_settings_are_named() {
    for (name, value) in [
        ("VERIFICATION_MEMBER_ROLE_ID", ""),
        ("VERIFICATION_OFFICER_ROLE_ID", "wrong"),
        ("VERIFICATION_LOOKUP_URL", "http://example.com"),
        ("VERIFICATION_LOOKUP_TOKEN_FILE", "missing"),
        ("VERIFICATION_LINK_TOKEN_FILE", "missing"),
        ("VERIFICATION_RESEND_KEY_FILE", ""),
        ("VERIFICATION_EMAIL_FROM", "wrong"),
        ("VERIFICATION_CODE_KEY_FILE", "file:short"),
        // The same as the other key.
        (
            "VERIFICATION_ADDRESS_KEY_FILE",
            "file:synthetic-code-key-0123456789abcdef",
        ),
        ("VERIFICATION_MESSAGES_FILE", "missing"),
        ("VERIFICATION_PRIVACY_URL", "http://example.com"),
        ("VERIFICATION_PRIVACY_URL", "https://"),
        ("VERIFICATION_PRIVACY_URL", "https://example.com/a page"),
    ] {
        let (_, problems) = register_with(&[(name, value)]);
        assert_eq!(problems.lines().count(), 2, "{problems}");
        assert!(problems.contains(name), "{problems}");
    }
}

// ---- Privacy ----

#[test]
fn the_default_privacy_link_leads_to_a_file() {
    assert!(is_page(PRIVACY_URL));
    let path = PRIVACY_URL
        .strip_prefix("https://github.com/cseed-org/public-server-bot/blob/main/")
        .unwrap();
    let page = fs::read_to_string(format!("{}/{path}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    assert!(page.starts_with("# Privacy"), "{path}");
}

#[tokio::test]
async fn no_address_or_code_is_logged_or_stored() {
    let (logs, _guard) = Logs::collect(tracing::Level::DEBUG);
    let mut bot = Bot::new();
    bot.run("INSERT INTO members VALUES (401, 'm-1', 0)").await;
    bot.email(PERSON, "nobody@example.com").await;
    let (_, first) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    bot.code(PERSON, wrong(&first)).await;
    bot.code(PERSON, &first).await;
    bot.fakes.clock.advance(61);
    bot.break_mail(SendError::Refused("synthetic"));
    let incoming = Incoming::Interaction(Arc::new(form("verification:email", &[("value", EMAIL)])));
    bot.send(incoming).await.0.unwrap_err();
    bot.round().await;

    // The checks must be able to find something.
    tracing::info!("the logs work");
    let dir = bot.fakes.dir.path();
    let logs = logs.text();
    let canary = privacy::leaks(&logs, dir, &["the logs work", "verification_codes"]);
    assert!(canary.len() >= 2, "{canary:?}");
    let private = [
        "ada.synthetic",
        "nobody@example.com",
        first.as_str(),
        "synthetic-code-key",
        "synthetic-address-key",
    ];
    assert_eq!(privacy::leaks(&logs, dir, &private), [""; 0]);
}

// ---- Found in review ----

/// The victim's address in these tests.
const OTHER: &str = "victim@uw.edu";

#[tokio::test]
async fn proving_another_address_does_not_clear_guesses_at_this_one() {
    let bot = Bot::new();
    bot.run("INSERT INTO members VALUES (401, 'm-1', 0)").await;
    bot.membership(OTHER, "m-2");
    let mut guesses = 0;
    for _ in 0..6 {
        if let Some((_, real)) = mailed(&bot.email(PERSON, OTHER).await) {
            for _ in 0..5 {
                bot.code(PERSON, wrong(&real)).await;
                guesses += 1;
            }
        }
        bot.fakes.clock.advance(61);
        // Their own address, which is linked to their other account.
        if let Some((_, own)) = mailed(&bot.email(PERSON, EMAIL).await) {
            let proved = bot.code(PERSON, &own).await;
            assert_eq!(answer(&proved).text, bot.feature.0.texts.other_account);
        }
        bot.fakes.clock.advance(DAY);
    }
    let counted = "SELECT count(*) FROM verification_failures WHERE address_hash IS NOT NULL";
    assert_eq!(bot.number(counted).await, guesses);
    assert!((1..=20).contains(&guesses), "{guesses}");
}

#[tokio::test]
async fn notices_that_wait_are_sent_after_practice_mode() {
    let mut bot = Bot::new();
    bot.run("INSERT INTO members VALUES (401, 'm-1', 0)").await;
    bot.round().await;
    bot.hold_back();
    let at = bot.fakes.context.clock.now();
    bot.right_code(PERSON).await;
    let context = &bot.fakes.context;
    bot.feature.alert("mail", "Synthetic", None, context).await;
    bot.run("INSERT INTO verification_marks VALUES ('deleted_meanwhile:1800000000', 0)")
        .await;
    let mut told = Vec::new();
    // It is switched on and off several times.
    for practice_mode in [true, true, false, true, false] {
        bot.restart_with(practice_mode);
        for _ in 0..3 {
            bot.fakes.clock.advance(60);
            let effects = bot.round().await;
            let notices = notices(&effects);
            assert!(!practice_mode || notices.is_empty(), "{notices:?}");
            told.extend(notices.into_iter().map(str::to_owned));
        }
    }
    let alert = format!("Held back since <t:{at}:f>: Synthetic.");
    for text in ["linked to <@401>", "may have the role now", &alert] {
        let times = told.iter().filter(|told| told.contains(text)).count();
        assert_eq!(times, 1, "{text}: {told:?}");
    }
}

#[tokio::test]
async fn an_alert_in_practice_mode_does_not_silence_the_next_real_one() {
    let mut bot = Bot::with(Fakes::with_practice_mode(true));
    bot.round().await;
    let context = &bot.fakes.context;
    bot.feature.alert("mail", "First", None, context).await;
    bot.restart();
    assert_eq!(notices(&bot.round().await), [""; 0]);
    let context = &bot.fakes.context;
    bot.feature.alert("mail", "Second", None, context).await;
    assert_eq!(notices(&bot.fakes.world.effects()), ["Second."]);
}

#[tokio::test]
async fn practice_mode_keeps_a_role_that_is_owed() {
    let mut bot = Bot::new();
    bot.run(
        "INSERT INTO members VALUES (400, 'm-1', 0);
         INSERT INTO verification_roles_due (discord_id, due_at) VALUES (400, 0)",
    )
    .await;
    bot.restart_with(true);
    assert_eq!(roles_given(&bot.round().await), 0);
    bot.restart();
    bot.fakes.clock.advance(DAY);
    assert_eq!(roles_given(&bot.round().await), 1);
}

/// Discord posts the message, but its answer is lost.
struct LosesAnswers(Arc<FakeWorld>);

impl crate::outbound::DirectMessages for LosesAnswers {
    fn send<'a>(&'a self, to: Person, text: &'a Outgoing) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            crate::outbound::DirectMessages::send(&*self.0, to, text).await?;
            Err(SendError::Temporary("Discord could not be reached"))
        })
    }
}

#[tokio::test]
async fn a_lost_answer_repeats_neither_the_invitation_nor_the_reminder() {
    let mut bot = Bot::new();
    bot.round().await;
    let mut senders = senders(&bot.fakes.world);
    senders.direct_messages = Arc::new(LosesAnswers(bot.fakes.world.clone()));
    bot.use_senders(senders);
    bot.fakes.clock.advance(60);
    bot.fakes.world.join(newcomer(401, 60));
    bot.send(joined(&newcomer(401, 60))).await.0.unwrap();
    assert_eq!(bot.days(5).await, invite(401));
    bot.act(by(401, press("remind"))).await;
    assert_eq!(bot.days(10).await.len(), 1);
}

#[tokio::test]
async fn someone_linked_without_the_role_can_ask_for_a_new_code() {
    let bot = Bot::new();
    bot.run("INSERT INTO members VALUES (400, 'm-1', 0)").await;
    mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    bot.fakes.clock.advance(601);
    let seen = bot.code(PERSON, "123456").await;
    assert_eq!(answer(&seen).text, bot.feature.0.texts.no_code);
    assert!(buttons(answer(&seen)).contains(&"verification:start".into()));
}

#[tokio::test]
async fn after_the_last_try_nobody_is_told_that_the_code_still_works() {
    let bot = Bot::new();
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    for _ in 0..5 {
        bot.code(PERSON, wrong(&code)).await;
    }
    let early = bot.email(PERSON, EMAIL).await;
    let texts = &bot.feature.0.texts;
    assert_eq!(answer(&early).text, texts.cooldown);
    // The code may have no tries left, so both of these must say so.
    for text in [&texts.cooldown, &texts.person_limit] {
        assert!(text.contains("If you still have tries left"), "{text}");
    }
}

#[tokio::test]
async fn every_accepted_request_counts_the_same() {
    for address in [EMAIL, UNKNOWN] {
        let mut bot = Bot::new();
        bot.break_mail(SendError::Refused("synthetic"));
        for who in 1000..1040 {
            bot.fakes.world.join(member(who, &[]));
            let typed = if who == 1000 { address } else { "other@uw.edu" };
            let typed = typed.replace("other", &format!("other{who}"));
            let form = by(who, form("verification:email", &[("value", &typed)]));
            let (_, effects) = bot.send(Incoming::Interaction(Arc::new(form))).await;
            assert_eq!(answer(&effects).text, bot.feature.0.texts.code_sent);
        }
        let full = bot.email(PERSON, "last@uw.edu").await;
        assert_eq!(answer(&full).text, bot.feature.0.texts.capacity);
    }
}

#[tokio::test]
async fn one_account_cannot_lock_the_owner_of_an_address_out() {
    let bot = Bot::new();
    bot.fakes.world.join(member(401, &[]));
    let mut sent = 0;
    for _ in 0..2 {
        for _ in 0..3 {
            if let Some((_, code)) = mailed(&bot.email(401, EMAIL).await) {
                sent += 1;
                for _ in 0..5 {
                    bot.code(401, wrong(&code)).await;
                }
            }
            bot.fakes.clock.advance(61);
        }
        bot.fakes.clock.advance(DAY);
    }
    assert_eq!(sent, 3);
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    assert_eq!(roles_given(&bot.code(PERSON, &code).await), 1);
}

#[tokio::test]
async fn when_too_many_lookups_wait_everyone_is_asked_to_try_later() {
    let bot = Bot::new();
    let ask = async |who: u64, address: &str| {
        bot.fakes.world.join(member(who, &[]));
        let before = bot.fakes.world.effects().len();
        let form = by(who, form("verification:email", &[("value", address)]));
        let incoming = Incoming::Interaction(Arc::new(form));
        let context = &bot.fakes.context;
        bot.feature.handle(incoming, context).await.unwrap();
        answer(&bot.fakes.world.effects().split_off(before))
            .text
            .clone()
    };
    let texts = &bot.feature.0.texts;
    // More than can wait on one day, so this can only come from a mistake.
    let places = || (0..deliveries::WAITING).map(|_| bot.feature.0.deliveries.place().unwrap());
    let mut taken: Vec<_> = places().collect();
    let requests = "SELECT count(*) FROM verification_requests";
    let counted = bot.number(requests).await;
    assert_eq!(ask(PERSON, EMAIL).await, texts.trouble);
    assert_eq!(ask(PERSON, UNKNOWN).await, texts.trouble);
    assert_eq!(
        bot.number(requests).await,
        counted,
        "a refusal costs nothing"
    );
    // Once one has ended, there is a place again.
    taken.pop();
    assert_eq!(ask(PERSON, EMAIL).await, texts.code_sent);
}

#[tokio::test]
async fn a_request_that_a_restart_cut_off_still_counts() {
    let mut bot = Bot::new();
    let form = form("verification:email", &[("value", EMAIL)]);
    let incoming = Incoming::Interaction(Arc::new(form));
    bot.feature
        .handle(incoming, &bot.fakes.context)
        .await
        .unwrap();
    bot.restart();
    bot.round().await;
    let kept = "SELECT (SELECT count(*) FROM verification_requests) * 10
         + (SELECT count(*) FROM verification_codes)";
    assert_eq!(bot.number(kept).await, 10);
    bot.fakes.clock.advance(61);
    assert!(mailed(&bot.email(PERSON, EMAIL).await).is_some());
}

/// While the mail service refuses everything, two people ask twice each. Only a member's address
/// gets as far as the mail service, and nothing they see may show that.
#[tokio::test]
async fn an_email_outage_gives_nothing_away() {
    let mut all = Vec::new();
    for address in [EMAIL, UNKNOWN] {
        let mut bot = Bot::new();
        bot.fakes.world.join(member(401, &[]));
        bot.break_mail(SendError::Refused("Resend's email quota is used up"));
        let mut seen = Vec::new();
        for (who, typed) in [
            (PERSON, address),
            (PERSON, "other@uw.edu"),
            (401, address),
            (401, "other@uw.edu"),
        ] {
            let form = by(who, form("verification:email", &[("value", typed)]));
            let (_, effects) = bot.send(Incoming::Interaction(Arc::new(form))).await;
            seen.extend(effects);
        }
        seen.retain(|effect| matches!(effect, Effect::Response(_) | Effect::Edit(_)));
        assert_eq!(seen.len(), 8);
        all.push(seen);
    }
    assert_eq!(all[0], all[1]);
}

#[tokio::test]
async fn the_owner_of_an_address_can_ask_three_times_a_month() {
    let bot = Bot::new();
    let mut got = 0;
    for _ in 0..25 {
        let seen = bot.email(PERSON, EMAIL).await;
        got += i32::from(mailed(&seen).is_some());
        assert_eq!(notices(&seen), [""; 0], "it was one person, not several");
        bot.fakes.clock.advance(DAY);
    }
    assert_eq!(got, 3);
}

/// One person's wrong codes count only in part, so an address can get more than 20. The limit of
/// twelve codes a month, with five tries each, still keeps it at 60 at most.
#[tokio::test]
async fn many_accounts_get_at_most_sixty_guesses_a_month() {
    let bot = Bot::new();
    let mut guesses = 0;
    for day in 0..10 {
        for n in 0..3 {
            let who = 1000 + day * 10 + n;
            bot.fakes.world.join(member(who, &[]));
            while let Some((_, code)) = mailed(&bot.email(who, EMAIL).await) {
                for _ in 0..5 {
                    let seen = bot.code(who, wrong(&code)).await;
                    assert_eq!(roles_given(&seen), 0);
                    guesses += 1;
                }
                bot.fakes.clock.advance(61);
            }
        }
        bot.fakes.clock.advance(DAY);
    }
    assert!((20..=60).contains(&guesses), "{guesses}");
}

/// One person can use up their own share of an address, but not the owner's day.
#[tokio::test]
async fn one_account_leaves_the_owner_a_code_on_the_same_day() {
    let bot = Bot::new();
    bot.fakes.world.join(member(401, &[]));
    for _ in 0..3 {
        assert!(mailed(&bot.email(401, EMAIL).await).is_some());
        bot.fakes.clock.advance(61);
    }
    let owner = bot.email(PERSON, EMAIL).await;
    assert!(mailed(&owner).is_some());
}

#[tokio::test]
async fn the_owner_still_gets_a_code_after_two_others_used_their_share() {
    let bot = Bot::new();
    // Four requests on the first day, which is all the address gets, and two on the second.
    for (who, times, wait) in [(401, 3, 0), (402, 1, DAY), (402, 2, 0)] {
        bot.fakes.world.join(member(who, &[]));
        for _ in 0..times {
            let (_, code) = mailed(&bot.email(who, EMAIL).await).unwrap();
            for _ in 0..5 {
                bot.code(who, wrong(&code)).await;
            }
            bot.fakes.clock.advance(61);
        }
        bot.fakes.clock.advance(wait);
    }
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    assert_eq!(roles_given(&bot.code(PERSON, &code).await), 1);
}

/// Officers hear of each limit once a day, whatever became of the requests.
#[tokio::test]
async fn officers_hear_once_a_day_when_the_requests_are_used_up() {
    for address in [EMAIL, UNKNOWN] {
        let bot = Bot::new();
        let fill = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 18)
             INSERT INTO verification_requests (id, at, discord_id, address_hash)
             SELECT 'x' || hex(randomblob(8)), 1800000000, 1, x'00' FROM n";
        bot.run(fill).await;
        bot.fakes.world.join(member(401, &[]));
        let mut told = Vec::new();
        // The 19th, 20th and 21st, then the 40th.
        for (who, wait) in [(PERSON, 61), (PERSON, 7 * 60 * 60), (401, 61)] {
            let seen = bot.email(who, address).await;
            told.push(notices(&seen).join("|"));
            bot.fakes.clock.advance(wait);
        }
        bot.run(fill).await;
        let last = bot.email(PERSON, address).await;
        told.push(notices(&last).join("|"));
        assert_eq!(
            told,
            [
                "",
                "Discord accounts younger than 30 days can get no more codes today: 20 of today's \
                 40 requests for codes are used. The rest are kept for older accounts.",
                "",
                "All of today's 40 requests for codes are used. People can still press Get help.",
            ]
        );
    }
}

/// What can go wrong with one request. None of it may show whose address it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Trouble {
    None,
    MailRefused,
    MailUnclear,
    LookupFails,
    Restart,
}

/// Asks for a code while `trouble` lasts, and returns what the person sees.
async fn ask_during(bot: &mut Bot, who: u64, address: &str, trouble: Trouble) -> Vec<Effect> {
    let working = bot.fakes.context.member_lookup.clone();
    match trouble {
        Trouble::MailRefused => bot.break_mail(SendError::Refused("synthetic")),
        Trouble::MailUnclear => bot.break_mail(BROKEN),
        Trouble::LookupFails => bot.fakes.context.member_lookup = Arc::new(Broken(BROKEN)),
        Trouble::None | Trouble::Restart => {}
    }
    let form = by(who, form("verification:email", &[("value", address)]));
    let incoming = Incoming::Interaction(Arc::new(form));
    let mut seen = if trouble == Trouble::Restart {
        let before = bot.fakes.world.effects().len();
        let handled = bot.feature.handle(incoming, &bot.fakes.context).await;
        handled.unwrap();
        bot.restart();
        bot.round().await;
        bot.fakes.world.effects().split_off(before)
    } else {
        bot.send(incoming).await.1
    };
    bot.fakes.context.member_lookup = working;
    bot.use_senders(senders(&bot.fakes.world));
    seen.retain(|effect| matches!(effect, Effect::Response(_) | Effect::Edit(_)));
    seen
}

/// One place is left, for everyone or for new accounts. Whoever asks takes it, and the next
/// person's answer is the same whatever the address was.
#[tokio::test]
async fn the_last_place_is_used_up_by_any_address() {
    for (who, places) in [(PERSON, 40), (YOUNG, 20)] {
        for trouble in [
            Trouble::None,
            Trouble::MailRefused,
            Trouble::MailUnclear,
            Trouble::LookupFails,
            Trouble::Restart,
        ] {
            let mut all = Vec::new();
            for address in [EMAIL, UNKNOWN] {
                let mut bot = Bot::new();
                bot.fakes.world.join(member(who, &[]));
                bot.fakes.world.join(member(who + 1, &[]));
                bot.round().await;
                fill(&bot, places - 1).await;
                let mut seen = ask_during(&mut bot, who, address, trouble).await;
                let next = ask_during(&mut bot, who + 1, "next@uw.edu", Trouble::None).await;
                assert_eq!(
                    answer(&next).text,
                    bot.feature.0.texts.capacity,
                    "{trouble:?}"
                );
                seen.extend(next);
                all.push(seen);
            }
            assert_eq!(all[0], all[1], "{trouble:?}");
        }
    }
}

/// Adds requests by others, made now.
async fn fill(bot: &Bot, count: i64) {
    let now = bot.fakes.context.clock.now();
    let add = move |db: &mut rusqlite::Connection| {
        db.execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
             INSERT INTO verification_requests (id, at, discord_id, address_hash)
             SELECT 'x' || hex(randomblob(8)), ?2, 1, x'00' FROM n",
            [count, now],
        )
    };
    bot.fakes.context.store.call(add).await.unwrap();
}

/// The same random days twice, once with a member's address and once with an unknown one in its
/// place. Nobody may ever see a difference, in any answer.
#[tokio::test]
async fn swapping_a_members_address_for_an_unknown_one_changes_no_answer() {
    let mut met = std::collections::BTreeSet::new();
    for seed in 1..=12_u64 {
        let mut all = Vec::new();
        for target in [EMAIL, UNKNOWN] {
            let mut state = seed;
            let mut next = |limit: u64| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (state >> 33) % limit
            };
            let mut bot = Bot::new();
            bot.membership(OTHER, "m-2");
            let people: Vec<u64> = (1000..1012).chain(YOUNG..YOUNG + 6).collect();
            for who in &people {
                bot.fakes.world.join(member(*who, &[]));
            }
            bot.round().await;
            let mut seen = Vec::new();
            for _ in 0..50 {
                let wait = [1, 5, 61, 61, 3600, DAY / 2][usize::try_from(next(6)).unwrap()];
                bot.fakes.clock.advance(wait);
                let who = people[usize::try_from(next(18)).unwrap()];
                let typed = match next(4) {
                    0 | 1 => target.to_owned(),
                    2 => OTHER.to_owned(),
                    _ => format!("someone{}@uw.edu", next(30)),
                };
                let trouble = [
                    Trouble::None,
                    Trouble::None,
                    Trouble::MailRefused,
                    Trouble::MailUnclear,
                    Trouble::LookupFails,
                    Trouble::Restart,
                ][usize::try_from(next(6)).unwrap()];
                match next(8) {
                    // A real code is random, so no fixed guess can be right each time.
                    0 | 1 => seen.extend(
                        edits(&bot.code(who, "not it").await)
                            .into_iter()
                            .cloned()
                            .map(Effect::Edit),
                    ),
                    2 => fill(&bot, 1 + i64::try_from(next(8)).unwrap()).await,
                    _ => seen.extend(ask_during(&mut bot, who, &typed, trouble).await),
                }
            }
            met.extend(edits(&seen).iter().map(|edit| edit.text.clone()));
            all.push(seen);
        }
        assert_eq!(all[0], all[1], "seed {seed}");
    }
    let texts = feature().0.texts.clone();
    for text in [
        texts.code_sent,
        texts.cooldown,
        texts.capacity,
        texts.trouble,
        texts.no_code,
    ] {
        assert!(met.contains(&text), "never seen: {text}");
    }
}

/// What one person sees in random days with this address, while others ask for codes, type wrong
/// ones and verify with `others_use`. Also returns how often officers heard of a used-up address,
/// and how often this person had a code and entered one while the tries for its address were used up.
async fn days_with_others(
    seed: u64,
    address: &str,
    others_use: &str,
) -> (Vec<Effect>, usize, usize) {
    let (mut alerts, mut locked) = (0, 0);
    let mut state = seed;
    let mut next = |limit: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(state >> 33).unwrap() % limit
    };
    let mut bot = Bot::new();
    bot.round().await;
    let owner = 900;
    bot.fakes.world.join(member(owner, &[]));
    let mut others = 1000_u64;
    let mut seen = Vec::new();
    for step in 0..40 {
        // In half of the runs, several people soon use up the tries.
        if seed.is_multiple_of(2) && step == 5 {
            for who in 801..=804 {
                bot.fakes.world.join(member(who, &[]));
                bot.email(who, others_use).await;
                for _ in 0..5 {
                    bot.code(who, "not it").await;
                }
            }
        }
        let wait = [1, 61, 61, 300, 3600, DAY / 3][next(6)];
        bot.fakes.clock.advance(wait);
        let trouble = [
            Trouble::None,
            Trouble::None,
            Trouble::None,
            Trouble::MailRefused,
            Trouble::LookupFails,
            Trouble::Restart,
        ][next(6)];
        let act = next(10);
        match act {
            0..3 => {
                others += 1;
                bot.fakes.world.join(member(others, &[]));
                let effects = bot.email(others, others_use).await;
                let several = |text: &&str| text.starts_with("Several");
                alerts += notices(&effects).into_iter().filter(several).count();
                for _ in 0..next(6) {
                    bot.code(others, "not it").await;
                }
            }
            3..6 => {
                let typed = if act == 3 { "mine@uw.edu" } else { address };
                seen.extend(ask_during(&mut bot, PERSON, typed, trouble).await);
            }
            6..9 => {
                for _ in 0..=next(5) {
                    locked += usize::from(waits_at_a_locked_address(&bot, PERSON).await);
                    let effects = bot.code(PERSON, "not it").await;
                    seen.extend(edits(&effects).into_iter().cloned().map(Effect::Edit));
                }
            }
            // An officer deletes what the bot stores about one of the others.
            _ if step % 2 == 0 => {
                let gone = others.cast_signed();
                let delete = move |db: &mut rusqlite::Connection| {
                    for table in ["requests", "failures", "codes"] {
                        let table = format!("verification_{table}");
                        let sql = format!("DELETE FROM {table} WHERE discord_id = ?1");
                        db.execute(&sql, [gone])?;
                    }
                    Ok(())
                };
                bot.fakes.context.store.call(delete).await.unwrap();
            }
            _ => {
                let asked = bot.email(owner, others_use).await;
                if let Some((_, code)) = mailed(&asked) {
                    bot.code(owner, &code).await;
                }
            }
        }
    }
    (seen, alerts, locked)
}

/// Whether this person has a code, may still try, and its address has too many wrong codes.
async fn waits_at_a_locked_address(bot: &Bot, who: u64) -> bool {
    let (who, now) = (who.cast_signed(), bot.fakes.context.clock.now());
    let sql = "SELECT count(*) FROM verification_codes AS code
         WHERE discord_id = ?1 AND ready = 1 AND expires_at > ?2
         AND (SELECT count(*) FROM verification_failures
              WHERE discord_id = ?1 AND cleared = 0) < 20
         AND (SELECT sum(min(wrong, 6)) FROM (
                  SELECT count(*) AS wrong FROM verification_failures
                  WHERE address_hash = code.address_hash GROUP BY discord_id)) >= 20";
    let look = move |db: &mut rusqlite::Connection| db.query_row(sql, [who, now], |row| row.get(0));
    let found: i64 = bot.fakes.context.store.call(look).await.unwrap();
    found > 0
}

/// It is the same whether the others use the address that this person uses or another one, and
/// whether that address belongs to a member or not.
#[tokio::test]
async fn what_others_do_changes_no_answer() {
    let mut met = std::collections::BTreeSet::new();
    let (mut alerts, mut locked) = (0, [0, 0]);
    for seed in 1..=6 {
        // At the same time, because each has its own database.
        let all = tokio::join!(
            days_with_others(seed, EMAIL, EMAIL),
            days_with_others(seed, EMAIL, "elsewhere@uw.edu"),
            days_with_others(seed, UNKNOWN, UNKNOWN),
            days_with_others(seed, UNKNOWN, "elsewhere@uw.edu"),
        );
        assert_eq!(all.0.0, all.1.0, "seed {seed}");
        assert_eq!(all.0.0, all.2.0, "seed {seed}");
        assert_eq!(all.0.0, all.3.0, "seed {seed}");
        met.extend(edits(&all.0.0).iter().map(|edit| edit.text.clone()));
        alerts += all.0.1;
        locked[0] += all.0.2;
        locked[1] += all.2.2;
    }
    let texts = feature().0.texts.clone();
    assert!(alerts > 0, "no address was ever used up");
    assert!(
        locked.iter().all(|times| *times > 0),
        "no code was entered while its address was locked"
    );
    for text in [
        texts.code_sent,
        texts.cooldown,
        texts.no_code,
        texts.trouble,
        texts.out_of_tries,
        texts.wrong_code.replace("{left}", "4"),
    ] {
        assert!(met.contains(&text), "never seen: {text}");
    }
}

/// Others used up an address, with requests or with wrong codes. The next person gets the usual
/// answers, no email, and no role. Only officers hear of it, after the answer.
#[tokio::test]
async fn an_address_that_others_used_up_gets_the_usual_answers() {
    for address in [EMAIL, UNKNOWN] {
        let mut all = Vec::new();
        for (people, codes) in [(0, 0), (4, 0), (4, 5)] {
            let bot = Bot::new();
            for who in 501..501 + people {
                bot.fakes.world.join(member(who, &[]));
                bot.email(who, address).await;
                for _ in 0..codes {
                    bot.code(who, "not it").await;
                }
            }
            // The day's limit is over, so only wrong codes can still count.
            if codes > 0 {
                bot.fakes.clock.advance(DAY);
            }
            let used_up = people > 0;
            let mut seen = bot.email(PERSON, address).await;
            assert_eq!(mailed(&seen).is_some(), address == EMAIL && !used_up);
            assert_eq!(notices(&seen).len(), usize::from(used_up));
            if used_up {
                assert!(
                    matches!(seen.last(), Some(Effect::OfficerNotice(_))),
                    "{seen:?}"
                );
            }
            for _ in 0..6 {
                seen.extend(bot.code(PERSON, "not it").await);
            }
            seen.retain(|effect| matches!(effect, Effect::Response(_) | Effect::Edit(_)));
            all.push(seen);
        }
        assert_eq!(all[0], all[1]);
        assert_eq!(all[0], all[2]);
    }
}

/// Others used up an address for a day. Asking again on that day counts for the person who asks and
/// for everyone's day, but does not keep the address used up for longer.
#[tokio::test]
async fn asking_at_a_used_up_address_does_not_use_up_more_of_it() {
    for times in 0..=3 {
        let bot = Bot::new();
        let texts = &bot.feature.0.texts;
        for who in 501..=504 {
            bot.fakes.world.join(member(who, &[]));
            assert!(mailed(&bot.email(who, EMAIL).await).is_some());
        }
        for _ in 0..times {
            assert!(mailed(&bot.email(PERSON, EMAIL).await).is_none());
            bot.fakes.clock.advance(61);
        }
        fill(&bot, 36 - times).await;
        bot.fakes.world.join(member(505, &[]));
        let full = bot.email(505, UNKNOWN).await;
        assert_eq!(answer(&full).text, texts.capacity, "{times}");

        bot.fakes.clock.advance(DAY);
        let next = bot.email(PERSON, EMAIL).await;
        if times < 3 {
            assert!(mailed(&next).is_some(), "{times}");
        } else {
            assert_eq!(answer(&next).text, texts.address_limit);
            // It is only this person's own share.
            assert!(mailed(&bot.email(505, EMAIL).await).is_some());
        }
    }
}

/// Codes that cannot work do not count towards an address's lock: neither one from a request at a
/// used-up address, nor any code while the address is locked.
#[tokio::test]
async fn trying_a_code_that_cannot_work_does_not_lock_the_address() {
    // Wrong codes from before, how long ago, and how many days later the address is free again.
    for (before, ago, free) in [(18, 0, 1), (20, 20, 11)] {
        let bot = Bot::new();
        let hash = {
            let address = address::Address::parse(EMAIL).unwrap();
            bot.feature.0.keys.address_hash(&address)
        };
        for who in 501..=504 {
            bot.fakes.world.join(member(who, &[]));
            assert!(mailed(&bot.email(who, EMAIL).await).is_some());
        }
        let at = bot.fakes.context.clock.now() - ago * DAY;
        let add = move |db: &mut rusqlite::Connection| {
            db.execute(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
                 INSERT INTO verification_failures (at, discord_id, address_hash)
                 SELECT ?2, 601 + i % 4, ?3 FROM n",
                rusqlite::params![before, at, hash],
            )
        };
        bot.fakes.context.store.call(add).await.unwrap();
        // The four have codes from before the lock. The others only get ones that never work.
        let people = if before < 20 { 505..=506 } else { 501..=504 };
        for who in people {
            if who > 504 {
                bot.fakes.world.join(member(who, &[]));
                assert!(mailed(&bot.email(who, EMAIL).await).is_none());
            }
            for left in (1..5).rev() {
                let expected = texts_left(&bot, left);
                assert_eq!(answer(&bot.code(who, "not it").await).text, expected);
            }
            bot.code(who, "not it").await;
            let own = "SELECT count(*) FROM verification_failures WHERE discord_id > 500
                 AND discord_id < 600";
            assert_eq!(bot.number(own).await % 5, 0, "each counts for the person");
            assert!(bot.number(own).await > 0);
        }
        bot.fakes.clock.advance(free * DAY);
        let now = bot.fakes.context.clock.now();
        let clean_up = move |db: &mut rusqlite::Connection| codes::clean_up(db, now);
        bot.fakes.context.store.call(clean_up).await.unwrap();
        assert!(
            mailed(&bot.email(PERSON, EMAIL).await).is_some(),
            "{before}"
        );
    }
}

fn texts_left(bot: &Bot, left: i64) -> String {
    let text = &bot.feature.0.texts.wrong_code;
    text.replace("{left}", &left.to_string())
}

/// Resend hangs, and more emails wait for it than are sent at once. Other requests go on.
#[tokio::test]
async fn a_hanging_mail_service_gives_nothing_away() {
    let mut seen = Vec::new();
    for target in [EMAIL, UNKNOWN] {
        let mut bot = Bot::new();
        let mail = Arc::new(SlowMail::default());
        let mut slow = senders(&bot.fakes.world);
        slow.mail = mail.clone();
        bot.use_senders(slow);
        let _jobs = start_jobs(&bot).await;
        for n in 0..10 {
            let address = format!("known{n}@uw.edu");
            bot.membership(&address, &format!("k-{n}"));
            press_email(&bot, 1000 + n, &address).await;
        }
        press_email(&bot, 1010, target).await;
        press_email(&bot, 1011, "nobody@uw.edu").await;
        let ready = "SELECT count(*) FROM verification_codes WHERE ready = 1";
        crate::testing::within(async {
            while bot.number(ready).await < 12 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await;
        let before = bot.fakes.world.effects().len();
        let form = by(1011, form("verification:code", &[("value", "not it")]));
        let incoming = Incoming::Interaction(Arc::new(form));
        let handled = bot.feature.handle(incoming, &bot.fakes.context).await;
        handled.unwrap();
        let effects = bot.fakes.world.effects().split_off(before);
        seen.push(answer(&effects).text.clone());
    }
    let texts = &feature().0.texts;
    assert_eq!(seen[0], texts.wrong_code.replace("{left}", "4"));
    assert_eq!(seen[0], seen[1]);
}

#[tokio::test]
async fn stopping_waits_for_every_email_that_is_under_way() {
    let mut bot = Bot::new();
    let mail = Arc::new(SlowMail::default());
    let mut slow = senders(&bot.fakes.world);
    slow.mail = mail.clone();
    bot.use_senders(slow);
    let jobs = start_jobs(&bot).await;
    for n in 0..10 {
        let address = format!("known{n}@uw.edu");
        bot.membership(&address, &format!("k-{n}"));
        press_email(&bot, 1000 + n, &address).await;
    }
    let ready = "SELECT count(*) FROM verification_codes WHERE ready = 1";
    crate::testing::within(async {
        while bot.number(ready).await < 10 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await;
    crate::testing::until(|| mail.started.load(Ordering::SeqCst) == 8).await;
    // Now every lookup has ended, and only emails are left to wait for.
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    drop(jobs);
    let mut finish = bot.feature.finish(&bot.fakes.context);
    let a_while = async {
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
    };
    tokio::select! {
        biased;
        () = &mut finish => panic!("it did not wait"),
        () = a_while => {}
    }
    mail.release.add_permits(10);
    crate::testing::within(finish).await;
    assert_eq!(mail.sent.load(Ordering::SeqCst), 10);
}

/// Sends an email only once `release` has a permit for it.
struct SlowMail {
    started: AtomicUsize,
    release: tokio::sync::Semaphore,
    sent: AtomicUsize,
}

impl Default for SlowMail {
    fn default() -> Self {
        Self {
            started: AtomicUsize::new(0),
            release: tokio::sync::Semaphore::new(0),
            sent: AtomicUsize::new(0),
        }
    }
}

impl MailSender for SlowMail {
    fn send<'a>(&'a self, _: &'a Mail) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async {
            self.started.fetch_add(1, Ordering::SeqCst);
            self.release.acquire().await.unwrap().forget();
            self.sent.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }
}

/// Starts the feature's jobs, and waits until the first round has cleaned up.
async fn start_jobs(bot: &Bot) -> tokio::task::JoinSet<()> {
    let mut jobs = tokio::task::JoinSet::new();
    for job in bot.feature.tasks(&bot.fakes.context) {
        jobs.spawn(job);
    }
    let started = "SELECT count(*) FROM verification_marks";
    crate::testing::within(async {
        while bot.number(started).await == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await;
    jobs
}

/// Sends the email form, and leaves the rest to the jobs.
async fn press_email(bot: &Bot, who: u64, address: &str) {
    bot.fakes.world.join(member(who, &[]));
    let form = by(who, form("verification:email", &[("value", address)]));
    let incoming = Incoming::Interaction(Arc::new(form));
    let context = &bot.fakes.context;
    bot.feature.handle(incoming, context).await.unwrap();
}

#[tokio::test]
async fn a_role_from_long_ago_is_not_the_answer_to_an_expired_code() {
    let bot = Bot::new();
    bot.run(
        "INSERT INTO members VALUES (400, 'm-1', 0);
         INSERT INTO role_log (at, discord_id, role_id, action, reason, status)
         VALUES (1799999400, 400, 800, 'add', 'verified by email', 'done')",
    )
    .await;
    let seen = bot.code(PERSON, "123456").await;
    assert_eq!(answer(&seen).text, bot.feature.0.texts.no_code);
    bot.run("UPDATE role_log SET at = at + 1").await;
    let seen = bot.code(PERSON, "123456").await;
    assert_eq!(answer(&seen).text, bot.feature.0.texts.already_verified);
}

/// Crashes on the first address and finds the others.
struct Crashes(Mutex<bool>);

impl MemberLookup for Crashes {
    fn find<'a>(&'a self, _: &'a SecretString) -> Boxed<'a, Result<Option<String>, SendError>> {
        Box::pin(async {
            let first = !std::mem::replace(&mut *self.0.lock().unwrap(), true);
            assert!(!first, "a synthetic crash about {EMAIL}");
            Ok(Some("m-1".to_owned()))
        })
    }

    fn existing<'a>(&'a self, _: &'a [String]) -> Boxed<'a, Result<Existing, SendError>> {
        Box::pin(async { Ok(Existing::default()) })
    }

    fn display_name<'a>(&'a self, _: &'a str) -> Boxed<'a, Result<Option<String>, SendError>> {
        Box::pin(async { Ok(None) })
    }

    fn linked<'a>(&'a self, _: &'a [Person]) -> Boxed<'a, Result<Vec<Linked>, SendError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

#[tokio::test]
async fn a_crash_in_one_request_ends_neither_the_bot_nor_the_others() {
    let (logs, _guard) = Logs::collect(tracing::Level::DEBUG);
    let mut bot = Bot::new();
    bot.fakes.world.join(member(401, &[]));
    bot.fakes.context.member_lookup = Arc::new(Crashes(Mutex::new(false)));
    let context = &bot.fakes.context;
    let mut jobs = tokio::task::JoinSet::new();
    for job in bot.feature.tasks(context) {
        jobs.spawn(job);
    }
    for (who, count) in [(PERSON, 1), (401, 2)] {
        let form = by(who, form("verification:email", &[("value", EMAIL)]));
        let incoming = Incoming::Interaction(Arc::new(form));
        bot.feature.handle(incoming, context).await.unwrap();
        let line = "a request for a code has ended";
        crate::testing::until(|| logs.text().matches(line).count() >= count).await;
    }
    assert!(mailed(&bot.fakes.world.effects()).is_some());
    assert!(
        jobs.try_join_next().is_none(),
        "a job that ends stops the bot"
    );
    let text = logs.text();
    assert!(text.contains("a request for a code crashed"), "{text}");
    assert!(
        !text.contains("synthetic crash") && !text.contains(EMAIL),
        "{text}"
    );
}

/// A handler can add a request after the job that starts them was dropped.
#[tokio::test]
async fn requests_that_still_wait_end_when_the_bot_stops() {
    let bot = Bot::new();
    let context = &bot.fakes.context;
    // More than run at the same time.
    for n in 0..10_u64 {
        let who = 1000 + n;
        bot.fakes.world.join(member(who, &[]));
        let address = format!("p{n}@uw.edu");
        bot.membership(&address, &format!("x-{n}"));
        let form = by(who, form("verification:email", &[("value", &address)]));
        let incoming = Incoming::Interaction(Arc::new(form));
        bot.feature.handle(incoming, context).await.unwrap();
    }
    assert!(mailed(&bot.fakes.world.effects()).is_none());
    bot.feature.finish(context).await;
    let effects = bot.fakes.world.effects();
    let mails = effects.iter().filter(|e| matches!(e, Effect::Mail { .. }));
    assert_eq!(mails.count(), 10);
}

// ---- Lines that no test noticed ----

#[tokio::test]
async fn each_email_has_its_own_key_and_names_who_asked() {
    let bot = Bot::new();
    let mut asked = form("verification:email", &[("value", EMAIL)]);
    asked.member.as_mut().unwrap().user.as_mut().unwrap().name = "synthetic_asker".into();
    let mut keys = Vec::new();
    for _ in 0..2 {
        for effect in bot.act(asked.clone()).await {
            let Effect::Mail {
                text,
                idempotency_key,
                ..
            } = effect
            else {
                continue;
            };
            assert!(text.contains("\"synthetic_asker\""), "{text}");
            keys.push(idempotency_key);
        }
        bot.fakes.clock.advance(61);
    }
    assert_eq!(keys.len(), 2);
    assert_ne!(keys[0], keys[1], "Resend would drop the second email");
}

#[tokio::test]
async fn a_locked_person_cannot_even_use_a_right_code() {
    let bot = Bot::new();
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    bot.run(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 20)
         INSERT INTO verification_failures (at, discord_id) SELECT 0, 400 FROM n",
    )
    .await;
    let seen = bot.code(PERSON, &code).await;
    assert_eq!(answer(&seen).text, bot.feature.0.texts.locked);
    assert_eq!(roles_given(&seen), 0);
    assert_eq!(notices(&seen), [""; 0], "it was one person, not several");
}

/// An ID made at the fake clock's time.
const YOUNG: u64 = ((1_800_000_000_000 - 1_420_070_400_000) << 22) + 1;

#[tokio::test]
async fn someone_who_leaves_during_the_lookup_gets_no_email() {
    let mut bot = Bot::new();
    // The same as `codes::left`, which the event runs.
    bot.fakes.context.member_lookup = Arc::new(Crowded {
        store: bot.fakes.context.store.clone(),
        membership: Some("m-1"),
        others: "DELETE FROM verification_codes WHERE discord_id = 400",
    });
    assert!(mailed(&bot.email(PERSON, EMAIL).await).is_none());
}

#[tokio::test]
async fn an_owed_role_waits_for_join_screening() {
    let mut bot = Bot::new();
    bot.run(
        "INSERT INTO members VALUES (400, 'm-1', 0);
         INSERT INTO verification_roles_due (discord_id, due_at) VALUES (400, 0)",
    )
    .await;
    let mut pending = member(PERSON, &[]);
    pending.pending = true;
    bot.fakes.world.join(pending);
    assert_eq!(roles_given(&bot.round().await), 0);
    bot.fakes.world.join(member(PERSON, &[]));
    bot.fakes.clock.advance(DAY);
    assert_eq!(roles_given(&bot.round().await), 1);
}

#[tokio::test]
async fn someone_back_in_join_screening_is_not_messaged_yet() {
    let mut bot = Bot::new();
    bot.round().await;
    bot.fakes.clock.advance(60);
    bot.send(joined(&newcomer(401, 60))).await.0.unwrap();
    // They came back meanwhile, and the bot missed the events.
    let mut pending = newcomer(401, 60);
    pending.pending = true;
    bot.fakes.world.join(pending);
    assert_eq!(messages(&bot.round().await), []);
    bot.fakes.world.join(newcomer(401, 60));
    bot.send(updated(&newcomer(401, 60))).await.0.unwrap();
    assert_eq!(messages(&bot.round().await), invite(401));
}

#[tokio::test]
async fn a_code_cannot_be_tried_before_its_lookup_ends() {
    let bot = Bot::new();
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    bot.run("UPDATE verification_codes SET ready = 0").await;
    let early = bot.code(PERSON, &code).await;
    assert_eq!(answer(&early).text, bot.feature.0.texts.no_code);
    let tries = "SELECT sum(tries) FROM verification_codes";
    assert_eq!(bot.number(tries).await, 0);
}

// ---- Random order ----

/// Two people do the same random things, one with a member's address and one without. Until a
/// right code is entered they must see the same, and no limit may ever be passed.
#[test]
fn random_sequences_keep_the_limits_and_give_nothing_away() {
    use codes::{Request, begin, enter, ready};
    let keys = Keys::new(
        &"synthetic-code-key".into(),
        &"synthetic-address-key".into(),
    );
    let address = keys.address_hash(&address::Address::parse(EMAIL).unwrap());
    let mut most = 0;
    for seed in 1..=60_u64 {
        let mut state = seed;
        let mut next = |limit: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) % limit
        };
        let mut worlds = [Some("m-1"), None].map(|membership| {
            let db = rusqlite::Connection::open_in_memory().unwrap();
            db.execute_batch(include_str!("../../../migrations/0001_base.sql"))
                .unwrap();
            for migration in MIGRATIONS {
                db.execute_batch(migration).unwrap();
            }
            (db, membership)
        });
        let mut now = 1_800_000_000;
        let mut asked: Vec<(i64, Person, bool)> = Vec::new();
        for step in 0..150 {
            now += [1, 30, 61, 300, 3600, DAY / 2][usize::try_from(next(6)).unwrap()];
            let person: Person = Id::new(PERSON + next(5));
            let asks = next(3) == 0;
            let results = worlds.each_mut().map(|(db, membership)| {
                if !asks {
                    return format!("{:?}", enter(db, &keys, person, "000000", now).unwrap());
                }
                let id = format!("{seed}-{step}");
                let binding = keys::Binding {
                    request: &id,
                    person,
                    address_hash: &address,
                };
                let request = Request {
                    // Not the code that is tried above, so a try is always wrong.
                    code_hash: keys.code_hash(&binding, "999999"),
                    id: id.clone(),
                    person,
                    address_hash: address.clone(),
                };
                let begun = begin(db, &request, 40, now).unwrap();
                if let Ok(begun) = &begun {
                    let known = membership.filter(|_| !begun.used_up);
                    assert_eq!(known.is_some(), ready(db, &id, known, now).unwrap());
                }
                format!("{begun:?}")
            });
            assert_eq!(results[0], results[1], "seed {seed}, step {step}");
            if asks && results[0].starts_with("Ok") {
                asked.push((now, person, results[0].contains("used_up: false")));
            }
        }
        for (index, (at, person, _)) in asked.iter().enumerate() {
            let earlier = &asked[..=index];
            let within = |period: i64| earlier.iter().filter(move |other| other.0 > at - period);
            let sent = |period: i64| within(period).filter(|other| other.2).count();
            assert!(sent(DAY) <= 4 && sent(30 * DAY) <= 12, "seed {seed}");
            most = most.max(sent(30 * DAY));
            let own = within(30 * DAY).filter(|other| other.1 == *person);
            assert!(own.count() <= 3, "seed {seed}");
        }
        for (db, _) in &worlds {
            let wrong: i64 = db
                .query_row(
                    "SELECT coalesce(max(wrong), 0) FROM (SELECT count(*) AS wrong
                     FROM verification_failures GROUP BY discord_id)",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(wrong <= 20, "seed {seed}: {wrong}");
        }
    }
    assert_eq!(most, 12, "the month's limit must be reached");
}
