//! Signing in, reconnecting, and what ends the run.

use super::*;

#[tokio::test]
async fn silence_and_ended_jobs_stop_the_bot() {
    struct ShortJob;
    impl Feature for ShortJob {
        fn name(&self) -> &'static str {
            "short"
        }
        fn handle<'a>(&'a self, _: Incoming, _: &'a Context) -> Boxed<'a, Result<(), Failure>> {
            Box::pin(async { Ok(()) })
        }
        fn tasks(&self, _: &Context) -> Vec<Boxed<'static, ()>> {
            vec![Box::pin(async {})]
        }
    }
    let server = FakeGateway::start().await;
    // The server never says hello.
    let bot = Bot::with_times(&server.url, vec![], SOON, SOON);
    assert_eq!(bot.finished().await, Err(GatewayError::Silent));

    let server = FakeGateway::start().await;
    let bot = Bot::start(&server.url, vec![Arc::new(ShortJob)]);
    assert_eq!(bot.finished().await, Err(GatewayError::TaskEnded));
}

#[test]
fn features_cannot_ask_for_forbidden_intents() {
    let one = || -> Arc<dyn Feature> { Arc::new(Mentions::default()) };
    // Two that ask for the same get it too.
    assert_eq!(
        discord::intents(&[one(), one()]),
        discord::intents(&[one()])
    );
    let all = discord::intents(&[one()]);
    assert_eq!(all, Intents::GUILDS | Intents::GUILD_MESSAGES);
}

#[tokio::test]
async fn sign_ins_are_counted() {
    let server = FakeGateway::start().await;
    let bot = Bot::start(&server.url, vec![]);
    let _connection = within(server.accept()).await;
    let count: i64 = bot
        .fakes
        .context
        .store
        .call(|db| db.query_row("SELECT count(*) FROM identifies", [], |row| row.get(0)))
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn connects_with_the_smallest_intents_and_stops_cleanly() {
    let server = FakeGateway::start().await;
    let mut bot = Bot::start(&server.url, vec![]);
    let (mut connection, identify) = within(server.accept_ready()).await;
    assert_eq!(identify["d"]["token"], format!("Bot {TOKEN}"));
    // GUILDS only: no members, messages, direct messages or message content.
    assert_eq!(intents(&identify), 1);

    let health = bot.health_file();
    assert!(!health::is_healthy(&health));
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    until_healthy(&health, true).await;

    bot.stop();
    assert_eq!(within(connection.closed()).await, Some(1000));
    assert_eq!(bot.finished().await, Ok(()));
    assert!(!health.exists());
}

#[tokio::test]
async fn resumes_after_a_dropped_connection() {
    let (logs, _guard) = Logs::collect(Level::INFO);
    let server = FakeGateway::start().await;
    let bot = Bot::start(&server.url, vec![]);
    let (mut connection, _) = within(server.accept_ready()).await;
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    let health = bot.health_file();
    until_healthy(&health, true).await;

    connection.close(4000).await;
    until_healthy(&health, false).await;
    let (mut connection, resume) = within(server.accept()).await;
    assert_eq!(resume["op"], 6);
    assert_eq!(resume["d"]["session_id"], "synthetic-session");
    assert_eq!(resume["d"]["seq"], 2);
    connection.dispatch(3, "RESUMED", json!({})).await;
    until_healthy(&health, true).await;
    until(|| logs.text().contains("connection to Discord resumed")).await;
}

#[tokio::test]
async fn a_refused_token_ends_the_run() {
    let server = FakeGateway::start().await;
    let bot = Bot::start(&server.url, vec![]);
    let (mut connection, _) = within(server.accept()).await;
    connection.close(4004).await;
    assert_eq!(bot.finished().await, Err(GatewayError::Refused));
}

#[tokio::test]
async fn stops_while_disconnected() {
    let (logs, _guard) = Logs::collect(Level::INFO);
    // Nothing listens on this address once the listener is dropped.
    let url = FakeGateway::start().await.url;
    let mut bot = Bot::start(&url, vec![]);
    until(|| logs.text().contains("reconnecting failed")).await;
    bot.stop();
    assert_eq!(bot.finished().await, Ok(()));
}

#[tokio::test]
async fn a_wrong_server_is_reported() {
    let (logs, _guard) = Logs::collect(Level::INFO);
    let server = FakeGateway::start().await;
    let bot = Bot::start(&server.url, vec![]);
    let (mut connection, _) = within(server.accept()).await;
    connection.dispatch(1, "READY", server.ready(201)).await;
    until(|| logs.text().contains("DISCORD_GUILD_ID")).await;
    assert!(!health::is_healthy(&bot.health_file()));
}

#[tokio::test]
async fn events_keep_the_bot_running_past_the_silence_limit() {
    const LIMIT: Duration = Duration::from_secs(1);
    let server = FakeGateway::start().await;
    let (features, seen, _) = recorders();
    let bot = Bot::with_times(&server.url, features, LIMIT, SOON);
    let (mut connection, _) = within(server.accept_ready()).await;
    let start = Instant::now();
    let mut sequence = 1;
    while start.elapsed() < 2 * LIMIT {
        let handled = seen.lock().unwrap().len();
        sequence += 1;
        let join = member_json(PERSON, &[]);
        connection
            .dispatch(sequence, "GUILD_MEMBER_ADD", join)
            .await;
        until(|| seen.lock().unwrap().len() > handled).await;
    }
    assert!(!bot.task.is_finished());
}

#[tokio::test]
async fn the_time_without_a_connection_is_noted() {
    let server = FakeGateway::start().await;
    let bot = Bot::start(&server.url, vec![]);
    let vitals = bot.fakes.context.vitals.clone();
    assert!(vitals.disconnected_for().is_some());
    let (mut connection, _) = within(server.accept_ready()).await;
    until(|| vitals.disconnected_for().is_none()).await;
    connection.close(4000).await;
    until(|| vitals.disconnected_for().is_some()).await;
}
