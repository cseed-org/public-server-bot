//! An end-to-end example to copy: the real bot, with a small feature that greets by DM.

use public_server_bot::{
    Boxed,
    error::Failure,
    features::{Context, Feature, Incoming, custom_id, officer_command},
    outbound::Outgoing,
    testing::{
        BOT, Fakes, PERSON,
        app::{Setup, TestApp, dm_line},
        http::FakeHttp,
        payloads::{button_json, message},
        privacy,
    },
};
use serde_json::{Value, json};
use std::sync::Arc;
use twilight_model::{
    application::command::Command,
    gateway::Intents,
    http::interaction::{InteractionResponse, InteractionResponseType},
    id::Id,
};

const PRIVATE: &str = "private-words";

/// Its button sends a DM to the person who pressed it.
struct Greeter;

impl Feature for Greeter {
    fn name(&self) -> &'static str {
        "greeter"
    }

    fn intents(&self) -> Intents {
        Intents::GUILD_MESSAGES
    }

    fn commands(&self) -> Vec<Command> {
        vec![officer_command("greeter-status", "Synthetic", vec![])]
    }

    fn handle<'a>(
        &'a self,
        incoming: Incoming,
        context: &'a Context,
    ) -> Boxed<'a, Result<(), Failure>> {
        Box::pin(async move {
            let Incoming::Interaction(press) = incoming else {
                return Ok(());
            };
            let response = InteractionResponse {
                kind: InteractionResponseType::DeferredUpdateMessage,
                data: None,
            };
            context.interactions.respond(&press, &response).await?;
            let person = press.author_id().ok_or(Failure("nobody pressed it"))?;
            let greeting = Outgoing {
                text: "Welcome!".into(),
                components: vec![],
            };
            let _ = context.outbound.direct_message(person, &greeting).await?;
            Ok(())
        })
    }
}

fn setup() -> Setup {
    Setup {
        features: vec![Arc::new(Greeter)],
        ..Setup::default()
    }
}

fn press() -> Value {
    button_json(&custom_id("greeter", "hello"), true)
}

#[tokio::test]
async fn a_person_is_greeted_before_and_after_a_restart() {
    let mut app = TestApp::start(setup()).await;
    let commands = app.discord.wait_for("/guilds/200/commands", 1).await;
    assert!(
        commands.body.contains("greeter-status"),
        "{}",
        commands.body
    );

    app.event("INTERACTION_CREATE", press()).await;
    let greeting = app.discord.wait_for(&dm_line(), 1).await;
    let greeting: Value = serde_json::from_str(&greeting.body).unwrap();
    assert_eq!(greeting["content"], "Welcome!");
    let opened = app.discord.wait_for("/users/@me/channels", 1).await;
    let opened: Value = serde_json::from_str(&opened.body).unwrap();
    assert_eq!(opened, json!({"recipient_id": PERSON.to_string()}));

    app.restart().await;
    app.event("INTERACTION_CREATE", press()).await;
    app.discord.wait_for(&dm_line(), 2).await;

    // Other people's messages leave no trace.
    app.event("MESSAGE_CREATE", message(PRIVATE, &[])).await;
    let mention = format!("<@{BOT}> {PRIVATE}");
    app.event("MESSAGE_CREATE", message(&mention, &[BOT])).await;
    app.stop().await;
    app.assert_private(&[PRIVATE]);
    assert!(app.history_reads().is_empty());
}

#[tokio::test]
async fn practice_mode_sends_no_dm() {
    let mut app = TestApp::start(Setup {
        practice_mode: true,
        ..setup()
    })
    .await;
    app.event("INTERACTION_CREATE", press()).await;
    // Stopping lets the handler finish.
    app.stop().await;
    assert_eq!(app.discord.matching("/callback").len(), 1);
    assert!(app.logs().contains("would send a direct message"));
    assert!(app.discord.matching("channels").is_empty());
}

#[tokio::test]
async fn a_failing_service_does_not_stop_the_bot() {
    let mut app = TestApp::start(setup()).await;
    let closed = json!({"code": 50_007, "message": PRIVATE});
    app.discord.answer(("/channels/301/messages", 403, closed));
    app.event("INTERACTION_CREATE", press()).await;
    app.discord.wait_for(&dm_line(), 1).await;
    app.stop().await;
    assert!(app.logs().contains("does not accept messages"));
    app.assert_private(&[PRIVATE]);
}

/// A feature gets the fake's address and a client that can reach it, without knowing it is a test.
#[tokio::test]
async fn services_can_be_replaced() {
    use public_server_bot::services::Services;
    let real = Services::default();
    assert_eq!(
        real.url("https://api.example.com"),
        "https://api.example.com"
    );
    let service = FakeHttp::start(vec![("GET /ping", 200, json!("pong"))]).await;
    let refused = real.client().unwrap().get(format!("{}/ping", service.url));
    assert!(refused.send().await.unwrap_err().is_builder());
}

#[tokio::test]
async fn the_privacy_check_finds_leaks() {
    let fakes = Fakes::new();
    let leaks = |logs: &str| privacy::leaks(logs, fakes.dir.path(), &[PRIVATE, "other"]);
    assert_eq!(leaks("nothing here"), [""; 0]);
    assert_eq!(leaks("PRIVATE-words"), ["\"private-words\" is in the logs"]);

    let row = "INSERT INTO members VALUES (?1, ?2, 0)";
    let person = Id::<twilight_model::id::marker::UserMarker>::new(PERSON)
        .get()
        .cast_signed();
    let save = fakes
        .context
        .store
        .call(move |db| db.execute(row, (person, PRIVATE)));
    save.await.unwrap();
    // The database is still open, so the text is only in the write-ahead log.
    let found = leaks("");
    let place = |name: &str| found.contains(&format!("\"private-words\" is in {name}"));
    assert!(place("bot.sqlite3-wal"), "{found:?}");
    assert!(!place("bot.sqlite3"), "{found:?}");
}

/// Docker would restart a bot that ends, again and again, and each time uses up a sign-in.
#[tokio::test]
async fn a_refused_bot_stays_up_until_it_is_stopped() {
    // A wrong token, and intents that the portal does not allow.
    for code in [4004, 4014] {
        let app = TestApp::start(setup()).await;
        app.assert_stays_up_when_refused(code).await;
    }
}
