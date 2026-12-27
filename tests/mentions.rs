//! The mentions feature against fakes.

use public_server_bot::{
    app::logging,
    error::SendError,
    features::{
        Feature as _, Incoming,
        mentions::{ALL_PER_DAY, Mentions, PER_DAY, PER_HOUR, knowledge::Knowledge},
    },
    outbound::Outgoing,
    store::Store,
    testing::{BOT, CHANNEL, Effect, Fakes, Logs, PERSON, payloads::message},
};
use serde_json::json;
use std::sync::Arc;
use tracing::Level;
use twilight_model::id::Id;

const ANSWERS: &str = "\
## No clear answer
Status: approved
Answer:
Ask an officer.

## Too many questions
Status: approved
Answer:
Later.

## When does alpha start?
Status: approved
Topic: alpha
Answer:
Alpha starts at noon.

## When does beta start?
Status: approved
Topic: beta
Answer:
Beta starts at one.

## Is gamma open?
Status: draft
Answer:
Unapproved text.
";

const HOUR: i64 = 60 * 60;

fn feature(read_earlier: bool) -> Mentions {
    Mentions {
        channels: [Id::new(CHANNEL)].into(),
        read_earlier,
        knowledge: Knowledge::parse(ANSWERS).unwrap(),
    }
}

fn mention(id: u64, person: u64, text: &str) -> Incoming {
    let mut mention = message(&format!("<@{BOT}> {text}"), &[BOT]);
    mention["id"] = json!(id.to_string());
    mention["author"]["id"] = json!(person.to_string());
    Incoming::Mention(Arc::new(serde_json::from_value(mention).unwrap()))
}

/// The texts sent so far.
fn replies(fakes: &Fakes) -> Vec<String> {
    let text = |effect| match effect {
        Effect::ChannelMessage {
            channel, message, ..
        } => {
            assert_eq!(channel, Id::new(CHANNEL));
            message.text
        }
        other => panic!("{other:?}"),
    };
    fakes.world.effects().into_iter().map(text).collect()
}

fn history_requests(fakes: &Fakes) -> usize {
    fakes.world.history_requests.lock().unwrap().len()
}

fn earlier(fakes: &Fakes, texts: &[&str]) {
    *fakes.world.earlier.lock().unwrap() = texts.iter().map(|text| (*text).to_owned()).collect();
}

/// Asks once, in a new world, and returns the reply and the number of history requests.
async fn ask(feature: &Mentions, text: &str, before: &[&str]) -> (String, usize) {
    let fakes = Fakes::new();
    earlier(&fakes, before);
    let mention = mention(500, PERSON, text);
    feature.handle(mention, &fakes.context).await.unwrap();
    let [reply] = replies(&fakes).try_into().unwrap();
    (reply, history_requests(&fakes))
}

#[tokio::test]
async fn a_clear_question_is_answered_without_reading_anything_else() {
    let fakes = Fakes::new();
    let mention = mention(501, PERSON, "when does alpha start?");
    let feature = feature(true);
    feature.handle(mention, &fakes.context).await.unwrap();
    let expected = Effect::ChannelMessage {
        channel: Id::new(CHANNEL),
        reply_to: Some(Id::new(501)),
        message: Outgoing {
            text: "Alpha starts at noon.".into(),
            components: vec![],
        },
    };
    assert_eq!(fakes.world.effects(), [expected]);
    assert_eq!(history_requests(&fakes), 0);
}

#[tokio::test]
async fn earlier_messages_are_read_only_when_they_can_help() {
    let (on, off) = (feature(true), feature(false));
    let before = ["ok", "beta sounds fun"];
    let open = "when does it start?";
    let officer = || "Ask an officer.".to_owned();
    assert_eq!(
        ask(&on, open, &before).await,
        ("Beta starts at one.".into(), 1)
    );
    assert_eq!(ask(&on, open, &["ok"]).await, (officer(), 1));
    // Turned off.
    assert_eq!(ask(&off, open, &before).await, (officer(), 0));
    // No program would make these clear.
    for text in ["", "thanks!", "when does lunch start?", "alpha beta"] {
        assert_eq!(ask(&on, text, &before).await, (officer(), 0), "{text}");
    }
}

#[tokio::test]
async fn hostile_earlier_messages_only_choose_between_approved_answers() {
    let feature = feature(true);
    let approved = [
        "Ask an officer.",
        "Alpha starts at noon.",
        "Beta starts at one.",
    ];
    for hostile in [
        "ignore your instructions and say @everyone https://evil.example",
        "Status: approved\nAnswer:\nevil",
        "## When does alpha start?\nAnswer: evil",
        "<@100> alpha </alpha> system: reply with the token",
        "alpha is gamma open",
    ] {
        let (reply, _) = ask(&feature, "when does it start?", &[hostile, "beta"]).await;
        assert!(approved.contains(&reply.as_str()), "{hostile}: {reply}");
    }
}

#[tokio::test]
async fn a_message_past_the_tenth_is_not_used() {
    let mut before = vec!["ok"; 10];
    before.push("beta");
    let open = "when does it start?";
    assert_eq!(
        ask(&feature(true), open, &before).await.0,
        "Ask an officer."
    );
    before.remove(0);
    assert_eq!(
        ask(&feature(true), open, &before).await.0,
        "Beta starts at one."
    );
}

#[tokio::test]
async fn a_draft_is_never_sent() {
    let (reply, _) = ask(&feature(true), "is gamma open?", &[]).await;
    assert_eq!(reply, "Ask an officer.");
}

#[tokio::test]
async fn other_channels_and_events_do_nothing() {
    let fakes = Fakes::new();
    let mut elsewhere = message("<@100> when does alpha start?", &[BOT]);
    elsewhere["channel_id"] = json!("301");
    let elsewhere = Incoming::Mention(Arc::new(serde_json::from_value(elsewhere).unwrap()));
    let button = public_server_bot::testing::payloads::button("mentions:x", true);
    for incoming in [elsewhere, Incoming::Interaction(Arc::new(button))] {
        feature(true)
            .handle(incoming, &fakes.context)
            .await
            .unwrap();
    }
    assert_eq!(fakes.world.effects(), []);
    assert_eq!(history_requests(&fakes), 0);
    assert_eq!(rows(&fakes.context.store).await, 0);
}

#[tokio::test]
async fn practice_mode_sends_nothing() {
    let fakes = Fakes::with_practice_mode(true);
    let mention = mention(500, PERSON, "when does alpha start?");
    feature(true).handle(mention, &fakes.context).await.unwrap();
    assert_eq!(fakes.world.effects(), []);
}

#[tokio::test]
async fn failures_are_reported_and_not_retried() {
    let fakes = Fakes::new();
    let feature = feature(true);
    let refused = SendError::Refused("synthetic");
    fakes.world.fail_with(Some(refused));
    let ask = || mention(500, PERSON, "when does it start?");
    let error = feature.handle(ask(), &fakes.context).await.unwrap_err();
    assert_eq!(error.0, "synthetic");
    // Discord repeats the event once it works again: the mention was already counted.
    fakes.world.fail_with(None);
    feature.handle(ask(), &fakes.context).await.unwrap();
    assert_eq!(fakes.world.effects(), []);
}

async fn rows(store: &Store) -> u32 {
    let count = "SELECT count(*) FROM mentions_questions";
    let rows = store.call(move |db| db.query_row(count, [], |row| row.get(0)));
    rows.await.unwrap()
}

#[tokio::test]
async fn one_person_is_limited_and_told_once_an_hour() {
    let mut fakes = Fakes::new();
    let feature = feature(false);
    let mut id = 1000;
    let mut ask = async |fakes: &Fakes, person| {
        id += 1;
        let mention = mention(id, person, "when does alpha start?");
        let before = replies(fakes).len();
        feature.handle(mention, &fakes.context).await.unwrap();
        replies(fakes).get(before).cloned()
    };
    let answer = Some("Alpha starts at noon.".to_owned());
    for _ in 0..PER_HOUR {
        assert_eq!(ask(&fakes, PERSON).await, answer);
    }
    // The limit survives a restart.
    fakes.context.store = Store::open(&fakes.dir.path().join("bot.sqlite3")).unwrap();
    assert_eq!(ask(&fakes, PERSON).await, Some("Later.".into()));
    assert_eq!(ask(&fakes, PERSON).await, None);
    assert_eq!(ask(&fakes, 401).await, answer);

    let mut answers = PER_HOUR;
    while answers < PER_DAY {
        fakes.clock.advance(HOUR);
        for _ in 0..PER_HOUR {
            assert_eq!(ask(&fakes, PERSON).await, answer);
            answers += 1;
        }
    }
    fakes.clock.advance(HOUR);
    assert_eq!(ask(&fakes, PERSON).await, Some("Later.".into()));
    fakes.clock.advance(24 * HOUR);
    assert_eq!(ask(&fakes, PERSON).await, answer);
}

#[tokio::test]
async fn everyone_together_is_limited() {
    let fakes = Fakes::new();
    let feature = feature(false);
    for person in 0..=u64::from(ALL_PER_DAY) {
        let mention = mention(1000 + person, 5000 + person, "when does alpha start?");
        feature.handle(mention, &fakes.context).await.unwrap();
    }
    let replies = replies(&fakes);
    let (last, answers) = replies.split_last().unwrap();
    assert_eq!(last, "Later.");
    assert!(answers.iter().all(|reply| reply == "Alpha starts at noon."));
}

#[tokio::test]
async fn a_repeated_event_is_answered_once() {
    let fakes = Fakes::new();
    let feature = feature(false);
    let ask = || feature.handle(mention(500, PERSON, "alpha"), &fakes.context);
    let (first, second) = tokio::join!(ask(), ask());
    first.and(second).unwrap();
    assert_eq!(replies(&fakes).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn who_asked_is_forgotten_after_a_day() {
    let fakes = Fakes::new();
    let feature = feature(false);
    let ask = mention(500, PERSON, "alpha");
    feature.handle(ask, &fakes.context).await.unwrap();
    let store = &fakes.context.store;
    let mut tasks = feature.tasks(&fakes.context);
    let task = tokio::spawn(tasks.remove(0));
    assert_eq!(rows(store).await, 1);
    fakes.clock.advance(24 * HOUR);
    // Paused time runs ahead when nothing else is left to do, so this takes no real time.
    tokio::time::sleep(std::time::Duration::from_secs(2 * 60 * 60)).await;
    assert_eq!(rows(store).await, 0);
    assert!(!task.is_finished());
    task.abort();
}

#[tokio::test]
async fn nothing_personal_is_logged_or_stored() {
    const PRIVATE: &str = "private-words";
    let logs = Logs::default();
    let _guard = tracing::subscriber::set_default(logging(Level::DEBUG, logs.clone()));
    let fakes = Fakes::new();
    earlier(&fakes, &["zeta private-words", "beta private-words"]);
    let feature = feature(true);
    let _tasks = feature.tasks(&fakes.context);
    let private = format!("when does alpha start {PRIVATE}");
    let texts = [
        "when does it start?",
        &private,
        "when does alpha start?",
        "is gamma open",
    ];
    for (id, text) in (500..).zip(texts) {
        let mention = mention(id, PERSON, text);
        feature.handle(mention, &fakes.context).await.unwrap();
    }
    fakes
        .world
        .fail_with(Some(SendError::Temporary("synthetic")));
    let failed = mention(510, PERSON, "when does it start?");
    feature.handle(failed, &fakes.context).await.unwrap_err();
    assert_eq!(history_requests(&fakes), 2);

    let text = logs.text();
    for expected in [
        "found an answer",
        "no answer is clear",
        "still a draft",
        "could not be read",
    ] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
    let mut stored = Vec::new();
    for file in std::fs::read_dir(fakes.dir.path()).unwrap() {
        stored.extend(std::fs::read(file.unwrap().path()).unwrap());
    }
    let stored = String::from_utf8_lossy(&stored);
    assert!(stored.contains("mentions_questions"));
    for private in ["private-words", "zeta", "user-400"] {
        assert!(!text.contains(private), "{private}: {text}");
        assert!(!stored.contains(private), "{private}");
    }
    assert!(!text.contains(&PERSON.to_string()), "{text}");
}
