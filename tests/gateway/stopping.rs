//! Stopping waits for handlers and `finish`, but not forever.

use super::*;

#[tokio::test]
async fn stopping_waits_for_running_handlers() {
    let server = FakeGateway::start().await;
    let (features, seen, release) = recorders();
    let mut bot = Bot::start(&server.url, features);
    let (mut connection, _) = within(server.accept_ready()).await;
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    until_healthy(&bot.health_file(), true).await;
    let press = button_json("one:slow", true);
    connection.dispatch(3, "INTERACTION_CREATE", press).await;
    let join = member_json(PERSON, &[]);
    connection.dispatch(4, "GUILD_MEMBER_ADD", join).await;
    until(|| seen.lock().unwrap().len() == 2).await;

    bot.stop();
    within(connection.closed()).await;
    // The bot becomes unhealthy just before it waits.
    until_healthy(&bot.health_file(), false).await;
    assert!(!bot.task.is_finished());
    release.notify_one();
    bot.finished().await.unwrap();
    assert!(seen.lock().unwrap().contains(&"one slow".to_owned()));
}

/// A handler can leave work for `finish`, so `finish` must come after the last handler.
#[tokio::test]
async fn features_finish_after_the_handlers() {
    struct Finishes(Recorder);
    impl Feature for Finishes {
        fn name(&self) -> &'static str {
            self.0.name
        }
        fn handle<'a>(
            &'a self,
            incoming: Incoming,
            context: &'a Context,
        ) -> Boxed<'a, Result<(), Failure>> {
            self.0.handle(incoming, context)
        }
        fn finish(&self, _: &Context) -> Boxed<'static, ()> {
            let seen = self.0.seen.clone();
            Box::pin(async move { seen.lock().unwrap().push("finished".to_owned()) })
        }
    }
    let server = FakeGateway::start().await;
    let (seen, release) = (Seen::default(), Arc::new(Notify::new()));
    let recorder = Recorder {
        name: "one",
        seen: seen.clone(),
        release: release.clone(),
    };
    let mut bot = Bot::start(&server.url, vec![Arc::new(Finishes(recorder))]);
    let (mut connection, _) = within(server.accept_ready()).await;
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    let join = member_json(PERSON, &[]);
    let press = button_json("one:slow", true);
    connection.dispatch(3, "INTERACTION_CREATE", press).await;
    connection.dispatch(4, "GUILD_MEMBER_ADD", join).await;
    until(|| seen.lock().unwrap().len() == 1).await;
    bot.stop();
    within(connection.closed()).await;
    until_healthy(&bot.health_file(), false).await;
    release.notify_one();
    bot.finished().await.unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        ["one joined", "one slow", "finished"]
    );
}

/// Docker kills a bot that takes too long, so a feature that hangs is cut off.
#[tokio::test]
async fn a_feature_that_never_finishes_is_cut_off() {
    struct Hangs;
    impl Feature for Hangs {
        fn name(&self) -> &'static str {
            "hangs"
        }
        fn handle<'a>(&'a self, _: Incoming, _: &'a Context) -> Boxed<'a, Result<(), Failure>> {
            Box::pin(async { Ok(()) })
        }
        fn finish(&self, _: &Context) -> Boxed<'static, ()> {
            Box::pin(std::future::pending())
        }
    }
    let server = FakeGateway::start().await;
    let mut bot = Bot::start(&server.url, vec![Arc::new(Hangs)]);
    let (mut connection, _) = within(server.accept_ready()).await;
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    until_healthy(&bot.health_file(), true).await;
    let stopped = tokio::time::Instant::now();
    bot.stop();
    within(connection.closed()).await;
    until_healthy(&bot.health_file(), false).await;
    // From here on nothing but the clock is left to wait for, so it can run ahead.
    tokio::time::pause();
    let paused = tokio::time::Instant::now();
    bot.finished().await.unwrap();
    let limit = Duration::from_secs(8);
    // The limit began between the two, up to a millisecond.
    assert!(stopped.elapsed() >= limit, "{:?}", stopped.elapsed());
    assert!(paused.elapsed() <= limit + Duration::from_millis(2));
}
