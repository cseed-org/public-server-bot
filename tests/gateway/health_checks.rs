//! When the bot is healthy, above all with a slow or broken database.

use super::*;

#[tokio::test]
async fn health_follows_the_server() {
    let server = FakeGateway::start().await;
    let bot = Bot::start(&server.url, vec![]);
    let (mut connection, _) = within(server.accept_ready()).await;
    let health = bot.health_file();
    let unavailable = json!({"id": GUILD.to_string(), "unavailable": true});
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    until_healthy(&health, true).await;
    connection.dispatch(3, "GUILD_DELETE", unavailable).await;
    until_healthy(&health, false).await;
}

#[tokio::test]
async fn a_dead_database_ends_the_bot() {
    let server = FakeGateway::start().await;
    let bot = Bot::start(&server.url, vec![]);
    let (mut connection, _) = within(server.accept_ready()).await;
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    let health = bot.health_file();
    until_healthy(&health, true).await;
    let store = bot.fakes.context.store.clone();
    let died = store.call(|_| -> rusqlite::Result<()> { panic!("synthetic") });
    assert!(died.await.is_err());
    // Docker restarts a bot that ends.
    assert_eq!(bot.finished().await, Err(GatewayError::DatabaseEnded));
    assert!(!health::is_healthy(&health));
}

#[tokio::test]
async fn a_database_that_fails_makes_the_bot_unhealthy() {
    let (logs, _guard) = Logs::collect(Level::INFO);
    let server = FakeGateway::start().await;
    let bot = Bot::with_times(&server.url, vec![], Duration::from_secs(300), SOON);
    let (mut connection, _) = within(server.accept_ready()).await;
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    until_healthy(&bot.health_file(), true).await;
    let store = bot.fakes.context.store.clone();
    let broken = store.call(|db| db.execute("DROP TABLE identifies", []));
    broken.await.unwrap();
    until(|| {
        logs.text()
            .contains("the database does not work: it could not be read")
    })
    .await;
    until_healthy(&bot.health_file(), false).await;
    assert!(!bot.task.is_finished());
    // The dashboard hears of it.
    assert!(!bot.fakes.context.vitals.database_works());
}

#[tokio::test]
async fn another_server_does_not_change_the_health() {
    let server = FakeGateway::start().await;
    let (features, seen, _) = recorders();
    let bot = Bot::start(&server.url, features);
    let (mut connection, _) = within(server.accept_ready()).await;
    let mut other = guild();
    other["id"] = json!("201");
    // Joins show when the event before them has been read.
    let join = member_json(PERSON, &[]);
    connection.dispatch(2, "GUILD_CREATE", other).await;
    connection
        .dispatch(3, "GUILD_MEMBER_ADD", join.clone())
        .await;
    until(|| seen.lock().unwrap().len() == 2).await;
    assert!(!health::is_healthy(&bot.health_file()));

    connection.dispatch(4, "GUILD_CREATE", guild()).await;
    until_healthy(&bot.health_file(), true).await;
    let removed = json!({"id": "201", "unavailable": true});
    connection.dispatch(5, "GUILD_DELETE", removed).await;
    connection.dispatch(6, "GUILD_MEMBER_ADD", join).await;
    until(|| seen.lock().unwrap().len() == 4).await;
    assert!(health::is_healthy(&bot.health_file()));
}

/// A backup can keep the database busy for long. Discord waits 3 seconds for an answer to a press.
#[tokio::test]
async fn a_busy_database_does_not_hold_up_events() {
    let (logs, _guard) = Logs::collect(Level::INFO);
    let server = FakeGateway::start().await;
    let (features, seen, _) = recorders();
    let bot = Bot::with_times(&server.url, features, Duration::from_secs(300), SOON);
    let (mut connection, _) = within(server.accept_ready()).await;
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    until_healthy(&bot.health_file(), true).await;

    let store = bot.fakes.context.store.clone();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let job = tokio::spawn(async move {
        let wait = move |_: &mut rusqlite::Connection| {
            let _ = released.recv();
            Ok(())
        };
        store.call(wait).await
    });
    // Without a recent answer, the bot does not claim to be healthy.
    until_healthy(&bot.health_file(), false).await;
    for sequence in 3..6 {
        let press = button_json("one:press", true);
        connection
            .dispatch(sequence, "INTERACTION_CREATE", press)
            .await;
        let handled = until(|| seen.lock().unwrap().len() == sequence as usize - 2);
        let handled = tokio::time::timeout(Duration::from_secs(3), handled).await;
        assert!(handled.is_ok(), "the press was handled too late");
    }
    // However long it lasts, it stays a problem.
    tokio::time::sleep(SOON * 10).await;
    let text = logs.text();
    let last = text.lines().rfind(|line| line.contains("the database "));
    let last = last.unwrap_or_default();
    assert!(
        last.ends_with("does not work: it does not answer"),
        "{text}"
    );
    assert!(!health::is_healthy(&bot.health_file()));

    release.send(()).unwrap();
    job.await.unwrap().unwrap();
    until_healthy(&bot.health_file(), true).await;
}

/// A busy computer can stop the whole bot for a moment. That says nothing about the database.
#[tokio::test]
async fn a_moment_without_the_processor_is_not_the_databases_fault() {
    const INTERVAL: Duration = Duration::from_millis(500);
    let (logs, _guard) = Logs::collect(Level::INFO);
    let server = FakeGateway::start().await;
    let (features, seen, _) = recorders();
    let bot = Bot::with_times(&server.url, features, Duration::from_secs(300), INTERVAL);
    let (mut connection, _) = within(server.accept_ready()).await;
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    until_healthy(&bot.health_file(), true).await;
    // The bot shares this test's only thread, and the database has its own.
    std::thread::sleep(INTERVAL * 5);
    let join = member_json(PERSON, &[]);
    connection.dispatch(3, "GUILD_MEMBER_ADD", join).await;
    until(|| seen.lock().unwrap().len() == 2).await;
    let text = logs.text();
    assert!(!text.contains("the database does not work"), "{text}");
}

#[tokio::test]
async fn a_bot_that_cannot_save_is_unhealthy_until_it_can() {
    let (logs, _guard) = Logs::collect(Level::INFO);
    let server = FakeGateway::start().await;
    let bot = Bot::with_times(&server.url, vec![], Duration::from_secs(300), SOON);
    let (mut connection, _) = within(server.accept_ready()).await;
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    until_healthy(&bot.health_file(), true).await;

    let store = bot.fakes.context.store.clone();
    let read_only = async |on: bool| {
        let set = store.call(move |db| db.pragma_update(None, "query_only", on));
        set.await.unwrap();
    };
    read_only(true).await;
    let row = "INSERT INTO members VALUES (400, 'private-words', 0)";
    let failed = store.call(move |db| db.execute(row, [])).await;
    failed.unwrap_err();
    // On a very busy computer the database can also be too slow to answer. Wait for the reason.
    until(|| logs.text().contains("does not work: it is read-only")).await;
    until_healthy(&bot.health_file(), false).await;
    assert!(!bot.task.is_finished());

    // It recovers although nothing else is saved.
    read_only(false).await;
    until_healthy(&bot.health_file(), true).await;
    let text = logs.text();
    let said = text
        .lines()
        .filter_map(|line| line.split_once("the database "));
    let said: Vec<&str> = said.map(|(_, what)| what).collect();
    // Each change is logged once.
    assert_eq!(said.last(), Some(&"works again"), "{text}");
    let mut changes = said.clone();
    changes.dedup();
    assert_eq!(said, changes, "{text}");
    assert!(!text.contains(PRIVATE), "{text}");
}
