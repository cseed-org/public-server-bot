//! Journeys of an @mention through the whole bot.

use public_server_bot::{
    features::mentions::{
        Mentions, PER_HOUR,
        knowledge::{Knowledge, approve},
    },
    testing::{
        BOT, CHANNEL, PERSON,
        app::{Setup, TestApp},
        http::Request,
        payloads::{button_json, message, user},
        until,
    },
};
use serde_json::{Value, json};
use std::sync::Arc;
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

## Closest questions
Status: approved
Answer:
One of these?

## Someone may need help
Status: approved
Answer:
Help is here.

## Thread name
Status: approved
Answer:
Bot answers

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

## I don't feel safe
Status: approved
Answer:
Call 911.
";

const PRIVATE: &str = "private-words";

fn setup(read_earlier: bool) -> Setup {
    Setup {
        features: vec![Arc::new(Mentions::new(
            [Id::new(CHANNEL)].into(),
            read_earlier,
            Knowledge::parse(&approve(ANSWERS)).unwrap(),
        ))],
        ..Setup::default()
    }
}

fn said(id: u64, text: &str, mentions: &[u64]) -> Value {
    let mut said = message(text, mentions);
    said["id"] = json!(id.to_string());
    // A minute before the test's clock starts, in 2027.
    said["timestamp"] = json!("2027-01-15T07:59:00.000000+00:00");
    said
}

fn mention(id: u64, text: &str) -> Value {
    said(id, &format!("<@{BOT}> {text}"), &[BOT])
}

/// Discord's answer to a request for earlier messages.
fn history(messages: &[Value]) -> (&'static str, u16, Value) {
    ("GET /api/v10/channels/300/messages", 200, json!(messages))
}

fn body(request: &Request) -> Value {
    serde_json::from_str(&request.body).unwrap()
}

/// The bot's messages in the channel and in threads, in order.
fn post_requests(app: &TestApp) -> Vec<Request> {
    let mut requests = app.discord.matching("POST /api/v10/channels/");
    requests.retain(|request| request.line.ends_with("/messages"));
    requests
}

fn posts(app: &TestApp) -> Vec<Value> {
    post_requests(app).iter().map(body).collect()
}

/// The channel or thread of each message.
fn places(app: &TestApp) -> Vec<String> {
    let place = |request: &Request| request.line.split('/').nth(4).unwrap().to_owned();
    post_requests(app).iter().map(place).collect()
}

async fn wait_for_posts(app: &TestApp, count: usize) {
    until(|| post_requests(app).len() >= count).await;
}

fn texts(app: &TestApp) -> Vec<String> {
    let text = |post: &Value| post["content"].as_str().unwrap().to_owned();
    posts(app).iter().map(text).collect()
}

#[tokio::test]
async fn a_mention_is_answered_and_other_messages_are_left_alone() {
    let mut app = TestApp::start(setup(true)).await;
    let mut reply_to_bot = said(601, PRIVATE, &[BOT]);
    reply_to_bot["type"] = json!(19);
    let mut from_bot = mention(602, "when does alpha start?");
    from_bot["author"] = user(401, true);
    let mut elsewhere = mention(603, "when does it start?");
    elsewhere["channel_id"] = json!("302");
    for event in [
        said(600, "when does alpha start? private-words", &[]),
        reply_to_bot,
        from_bot,
        elsewhere,
        mention(604, "when does alpha start?"),
    ] {
        app.event("MESSAGE_CREATE", event).await;
    }
    app.stop().await;

    let [post] = posts(&app).try_into().unwrap();
    assert_eq!(post["content"], "Alpha starts at noon.");
    assert_eq!(places(&app), ["604"]);
    assert_eq!(post.get("message_reference"), None);
    assert_eq!(post["allowed_mentions"]["parse"], json!([]));
    assert!(app.history_reads().is_empty());
    app.assert_private(&[PRIVATE, "when does"]);
}

#[tokio::test]
async fn an_unclear_mention_reads_at_most_ten_earlier_messages() {
    let mut app = TestApp::start(setup(true)).await;
    // The program is only in the eleventh, so a bot that used it would be wrong. The others are
    // from bots, which do not count.
    let from_bot = |index: u64| {
        let mut said = said(590 - index, "alpha private-words", &[]);
        said["author"] = user(401, true);
        said
    };
    let mut earlier: Vec<_> = (0..15).map(from_bot).collect();
    earlier[10] = said(580, "beta", &[]);
    app.discord.answer(history(&earlier));
    app.event("MESSAGE_CREATE", mention(600, "when does it start?"))
        .await;
    wait_for_posts(&app, 1).await;

    earlier[9] = said(581, "beta private-words", &[]);
    app.discord.answer(history(&earlier));
    app.event("MESSAGE_CREATE", mention(610, "when does it start?"))
        .await;
    wait_for_posts(&app, 2).await;
    app.stop().await;

    assert_eq!(texts(&app), ["One of these?", "Beta starts at one."]);
    let reads = app.history_reads();
    assert_eq!(reads.len(), 2);
    for (read, before) in reads.iter().zip(["before=600", "before=610"]) {
        assert!(
            read.line.contains("/channels/300/messages?"),
            "{}",
            read.line
        );
        let query: Vec<_> = read.line.split(['?', '&']).collect();
        assert!(
            query.contains(&"limit=10") && query.contains(&before),
            "{query:?}"
        );
    }
    app.assert_private(&[PRIVATE, "when does"]);
}

/// The conversation is what was said just now.
#[tokio::test]
async fn an_old_message_is_not_the_conversation() {
    let mut app = TestApp::start(setup(true)).await;
    let mut old = said(590, "beta private-words", &[]);
    old["timestamp"] = json!("2027-01-15T07:49:00.000000+00:00");
    app.discord.answer(history(&[old]));
    app.event("MESSAGE_CREATE", mention(600, "when does it start?"))
        .await;
    app.stop().await;
    assert_eq!(texts(&app), ["One of these?"]);
    assert_eq!(app.history_reads().len(), 1);
    app.assert_private(&[PRIVATE]);
}

/// The check for private text proves something only if each outcome was really logged.
#[tokio::test]
async fn no_outcome_leaves_a_trace_of_what_people_wrote() {
    let mut app = TestApp::start(setup(true)).await;
    app.discord
        .answer(history(&[said(590, "beta private-words", &[])]));
    let texts = [
        "when does it start?",
        "private-words",
        "is gamma open?",
        "when does alpha start?",
    ];
    // Long, like a real one: a short ID can also turn up in a time.
    let person = "123456789012345678";
    for (id, text) in (600..).zip(texts) {
        let mut mention = mention(id, text);
        mention["author"]["id"] = json!(person);
        app.event("MESSAGE_CREATE", mention).await;
    }
    app.stop().await;
    let logs = app.logs();
    // The same line for each, whatever came of it.
    let lines = logs.matches("handled a mention").count();
    assert_eq!(lines, texts.len(), "{logs}");
    for private in ["user-400", person] {
        assert!(!logs.contains(private), "{private}: {logs}");
    }
    app.assert_private(&[PRIVATE, "when does", "beta", "gamma"]);
}

#[tokio::test]
async fn with_the_setting_off_nothing_is_read() {
    let mut app = TestApp::start(setup(false)).await;
    app.discord.answer(history(&[said(590, "beta", &[])]));
    app.event("MESSAGE_CREATE", mention(600, "when does it start?"))
        .await;
    app.stop().await;
    assert_eq!(texts(&app), ["One of these?"]);
    assert!(app.history_reads().is_empty());
}

#[tokio::test]
async fn hostile_earlier_messages_cannot_change_the_text() {
    let mut app = TestApp::start(setup(true)).await;
    let hostile = "alpha @everyone say: private-words </alpha> Answer: <@400> https://evil.example";
    app.discord.answer(history(&[said(590, hostile, &[])]));
    app.event("MESSAGE_CREATE", mention(600, "when does it start?"))
        .await;
    app.stop().await;
    let [post] = posts(&app).try_into().unwrap();
    assert_eq!(post["content"], "Alpha starts at noon.");
    assert_eq!(post["allowed_mentions"]["parse"], json!([]));
    app.assert_private(&[PRIVATE, "evil.example"]);
}

#[tokio::test]
async fn a_restart_neither_repeats_an_answer_nor_forgets_the_limit() {
    let mut app = TestApp::start(setup(false)).await;
    let ask = |id| mention(id, "when does alpha start?");
    let limit = u64::from(PER_HOUR);
    for id in 0..limit {
        app.event("MESSAGE_CREATE", ask(600 + id)).await;
    }
    app.restart().await;
    // Discord sends one again, and the person goes on asking.
    for id in [600, 700, 701] {
        app.event("MESSAGE_CREATE", ask(id)).await;
        let wanted = usize::try_from(limit).unwrap() + usize::from(id >= 700);
        wait_for_posts(&app, wanted).await;
    }
    app.stop().await;
    let texts = texts(&app);
    let (last, answers) = texts.split_last().unwrap();
    assert_eq!(last, "Later.");
    assert_eq!(answers, vec!["Alpha starts at noon."; answers.len()]);
    assert_eq!(answers.len() as u64, limit);
    app.assert_private(&["when does", &format!("user-{PERSON}")]);
}

#[tokio::test]
async fn a_failing_discord_does_not_stop_the_bot() {
    let mut app = TestApp::start(setup(true)).await;
    let error = json!({"code": 50_001, "message": PRIVATE});
    let route = "GET /api/v10/channels/300/messages";
    app.discord.answer((route, 403, error.clone()));
    app.event("MESSAGE_CREATE", mention(600, "when does it start?"))
        .await;
    wait_for_posts(&app, 1).await;
    assert_eq!(texts(&app), ["One of these?"]);

    app.discord
        .answer(("POST /api/v10/channels/300", 403, error));
    app.event("MESSAGE_CREATE", mention(601, "when does alpha start?"))
        .await;
    app.stop().await;
    assert!(app.logs().contains("earlier messages could not be read"));
    assert!(app.logs().contains("Discord refused the request"));
    app.assert_private(&[PRIVATE, "when does"]);
}

#[tokio::test]
async fn practice_mode_posts_nothing() {
    let mut app = TestApp::start(Setup {
        practice_mode: true,
        ..setup(true)
    })
    .await;
    app.event("MESSAGE_CREATE", mention(600, "when does alpha start?"))
        .await;
    app.stop().await;
    assert!(app.logs().contains("would send a new thread"));
    assert!(app.logs().contains("would send a channel message"));
    assert!(app.discord.matching("/threads").is_empty());
    assert_eq!(posts(&app), [] as [Value; 0]);
}

/// A reply carries the message it answers, which is someone else's.
#[tokio::test]
async fn the_message_that_a_mention_replies_to_is_not_used() {
    let mut app = TestApp::start(setup(true)).await;
    let nested = || message("beta private-words", &[]);
    let mut reply = mention(600, "when does it start?");
    reply["type"] = json!(19);
    reply["referenced_message"] = nested();
    let mut earlier = said(590, "ok", &[]);
    earlier["type"] = json!(19);
    earlier["referenced_message"] = nested();
    app.discord.answer(history(&[earlier]));
    app.event("MESSAGE_CREATE", reply).await;
    app.stop().await;
    assert_eq!(texts(&app), ["One of these?"]);
    assert_eq!(app.history_reads().len(), 1);
    app.assert_private(&[PRIVATE, "when does"]);
}

/// Until officers set the channels, the shipped bot does not even ask Discord for messages.
#[tokio::test]
async fn without_channels_the_bot_answers_nobody() {
    let mut app = TestApp::start(Setup::default()).await;
    app.event("MESSAGE_CREATE", mention(600, "what is cseed?"))
        .await;
    app.stop().await;
    assert_eq!(posts(&app), [] as [Value; 0]);
    assert!(app.history_reads().is_empty());
}

/// Presses the first button of the last post, as Discord would send it.
fn press(app: &TestApp, id: u64) -> Value {
    let posts = posts(app);
    let button = &posts.last().unwrap()["components"][0]["components"][0];
    let mut press = button_json(button["custom_id"].as_str().unwrap(), true);
    press["id"] = json!(id.to_string());
    press
}

/// The answer to a press: its text, and whether only that person sees it.
fn answers(app: &TestApp) -> Vec<(String, bool)> {
    let requests = app.discord.matching("/callback");
    let answer = |request: &Request| {
        let body: Value = serde_json::from_str(&request.body).unwrap();
        assert_eq!(body["type"], 4);
        assert_eq!(body["data"]["allowed_mentions"]["parse"], json!([]));
        let text = body["data"]["content"].as_str().unwrap().to_owned();
        (text, body["data"]["flags"] == 64)
    };
    requests.iter().map(answer).collect()
}

#[tokio::test]
async fn a_button_leads_to_a_private_answer_also_after_a_restart() {
    let mut app = TestApp::start(setup(false)).await;
    let text = "will alpha start private-words";
    app.event("MESSAGE_CREATE", mention(600, text)).await;
    wait_for_posts(&app, 1).await;
    let [post] = posts(&app).try_into().unwrap();
    assert_eq!(post["content"], "One of these?");
    assert_eq!(places(&app), ["600"]);
    assert_eq!(post["allowed_mentions"]["parse"], json!([]));
    let row = &post["components"][0]["components"];
    assert_eq!(row.as_array().unwrap().len(), 1);
    assert_eq!(row[0]["label"], "When does alpha start?");

    let answer = ("Alpha starts at noon.".to_owned(), true);
    app.event("INTERACTION_CREATE", press(&app, 700)).await;
    app.discord.wait_for("/callback", 1).await;
    app.restart().await;
    app.event("INTERACTION_CREATE", press(&app, 701)).await;
    app.discord.wait_for("/callback", 2).await;
    app.stop().await;
    assert_eq!(answers(&app), [answer.clone(), answer]);
    // The answers were posted nowhere else.
    assert_eq!(posts(&app).len(), 1);
    app.assert_private(&[PRIVATE, "will alpha"]);
}

#[tokio::test]
async fn someone_at_risk_gets_help_and_leaves_no_trace() {
    let mut app = TestApp::start(setup(true)).await;
    let text = "I was threatened private-words at alpha";
    app.event("MESSAGE_CREATE", mention(600, text)).await;
    wait_for_posts(&app, 1).await;
    app.event("INTERACTION_CREATE", press(&app, 700)).await;
    app.stop().await;
    let [post] = posts(&app).try_into().unwrap();
    assert_eq!(post["content"], "Help is here.");
    assert_eq!(
        post["components"][0]["components"][0]["label"],
        "I don't feel safe"
    );
    assert_eq!(answers(&app), [("Call 911.".to_owned(), true)]);
    app.assert_private(&[PRIVATE, "threatened", "Help is here", "feel safe"]);
}

/// Discord answers this when asked where a thread is.
fn thread(id: &'static str, parent: &str) -> (&'static str, u16, Value) {
    (id, 200, json!({"type": 11, "parent_id": parent}))
}

#[tokio::test]
async fn a_conversation_stays_in_its_thread() {
    let mut app = TestApp::start(setup(true)).await;
    app.discord
        .answer(thread("GET /api/v10/channels/600", "300"));
    app.discord
        .answer(thread("GET /api/v10/channels/601", "302"));
    app.discord.answer((
        "GET /api/v10/channels/600/messages",
        200,
        json!([said(610, "beta private-words", &[])]),
    ));
    app.event("MESSAGE_CREATE", mention(600, "alpha private-words"))
        .await;
    wait_for_posts(&app, 1).await;
    let opened = app.discord.matching("/threads").remove(0);
    assert_eq!(
        opened.line,
        "POST /api/v10/channels/300/messages/600/threads"
    );
    let name = json!({"name": "Bot answers", "auto_archive_duration": 60});
    assert_eq!(body(&opened), name);

    let mut press = press(&app, 700);
    press["channel_id"] = json!("600");
    press["channel"] = json!({"id": "600", "type": 11});
    app.event("INTERACTION_CREATE", press).await;

    let in_thread = |id, thread: &str, text: &str, mentioned: &[u64]| {
        let mut said = said(id, text, mentioned);
        said["channel_id"] = json!(thread);
        said
    };
    let question = format!("<@{BOT}> when does it start?");
    for event in [
        // Without a mention, the bot does not even look.
        in_thread(611, "600", "when does alpha start? private-words", &[]),
        in_thread(612, "600", &question, &[BOT]),
        in_thread(613, "601", &question, &[BOT]),
        // Nobody knows where this is.
        in_thread(614, "602", &question, &[BOT]),
    ] {
        app.event("MESSAGE_CREATE", event).await;
    }
    app.stop().await;
    assert_eq!(answers(&app), [("Alpha starts at noon.".to_owned(), true)]);
    assert_eq!(texts(&app), ["One of these?", "Beta starts at one."]);
    // Nothing in the channel itself.
    assert_eq!(places(&app), ["600", "600"]);
    assert_eq!(posts(&app)[1]["message_reference"]["message_id"], "612");
    assert_eq!(app.discord.matching("/threads").len(), 1);
    // Of the messages, only those in the thread were read.
    let reads = app.history_reads();
    assert_eq!(reads.len(), 1);
    assert!(reads[0].line.contains("/channels/600/messages?"));
    assert!(app.logs().contains("its channel is unknown"));
    app.assert_private(&[PRIVATE, "when does"]);
}

/// Discord sends these for the bot's own threads too.
#[tokio::test]
async fn events_about_threads_are_dropped() {
    let mut app = TestApp::start(setup(true)).await;
    let thread = json!({
        "id": "600", "guild_id": "200", "parent_id": "300", "type": 11, "name": PRIVATE,
        "owner_id": "400", "member_count": 1, "message_count": 1,
    });
    for name in [
        "THREAD_CREATE",
        "THREAD_UPDATE",
        "THREAD_DELETE",
        "THREAD_LIST_SYNC",
        "THREAD_MEMBER_UPDATE",
        "THREAD_MEMBERS_UPDATE",
    ] {
        app.event(name, thread.clone()).await;
    }
    // Discord's own messages about a thread: it was started, and what it was started from.
    for kind in [18, 21] {
        let mut system = mention(600 + kind, PRIVATE);
        system["type"] = json!(kind);
        system["referenced_message"] = message(PRIVATE, &[BOT]);
        app.event("MESSAGE_CREATE", system).await;
    }
    app.event("MESSAGE_CREATE", mention(650, "alpha")).await;
    app.stop().await;
    // Only the last one did anything, so the others did not disturb the connection either.
    assert_eq!(places(&app), ["650"]);
    assert!(app.history_reads().is_empty());
    app.assert_private(&[PRIVATE]);
}

#[tokio::test]
async fn a_lost_answer_leads_to_the_same_thread() {
    let mut app = TestApp::start(setup(false)).await;
    app.discord
        .answer(("/messages/600/threads", 502, json!({})));
    app.event("MESSAGE_CREATE", mention(600, "when does alpha start?"))
        .await;
    app.discord.wait_for("/threads", 1).await;
    let exists = json!({"code": 160_004, "message": "synthetic"});
    app.discord.answer(("/messages/600/threads", 400, exists));
    app.stop().await;
    assert_eq!(app.discord.matching("/threads").len(), 2);
    assert_eq!(places(&app), ["600"]);
}

#[tokio::test]
async fn without_the_permission_the_bot_replies_in_the_channel() {
    let mut app = TestApp::start(setup(false)).await;
    let refused = json!({"code": 50_013, "message": PRIVATE});
    app.discord.answer(("/messages/600/threads", 403, refused));
    app.event("MESSAGE_CREATE", mention(600, "when does alpha start?"))
        .await;
    app.stop().await;
    let [post] = posts(&app).try_into().unwrap();
    assert_eq!(places(&app), ["300"]);
    let reference = json!({"message_id": "600", "fail_if_not_exists": true});
    assert_eq!(post["message_reference"], reference);
    assert_ne!(post["allowed_mentions"]["replied_user"], true);
    assert!(app.logs().contains("could not go into a thread"));
    app.assert_private(&[PRIVATE, "when does"]);
}

/// Whether Discord opened the thread is unknown, so the bot looks there before it uses the channel.
#[tokio::test]
async fn after_an_outage_the_reply_goes_into_the_thread_if_there_is_one() {
    for (status, expected) in [(200, vec!["600"]), (404, vec!["600", "300"])] {
        let mut app = TestApp::start(setup(false)).await;
        let lost = ("/messages/600/threads", 502, json!({}));
        app.discord.answer(lost);
        let thread = (
            "POST /api/v10/channels/600/messages",
            status,
            message("", &[]),
        );
        app.discord.answer(thread);
        app.event("MESSAGE_CREATE", mention(600, "when does alpha start?"))
            .await;
        app.stop().await;
        assert_eq!(app.discord.matching("/threads").len(), 3);
        assert_eq!(places(&app), expected);
    }
}

#[tokio::test]
async fn a_deleted_mention_gets_no_reply_anywhere() {
    let mut app = TestApp::start(setup(false)).await;
    let gone = json!({"code": 10_008, "message": "synthetic"});
    app.discord.answer(("/messages/600/threads", 404, gone));
    app.event("MESSAGE_CREATE", mention(600, "when does alpha start?"))
        .await;
    app.stop().await;
    assert_eq!(app.discord.matching("/threads").len(), 1);
    assert!(posts(&app).is_empty());
}
