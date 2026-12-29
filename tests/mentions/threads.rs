//! Replies go into threads, and officers hear when that fails.

use super::*;

/// For tests with paused time. It stands still until the claim is saved, and then jumps past the
/// pauses between tries.
async fn handle_paused(feature: &Mentions, fakes: &Fakes, event: Incoming) -> Result<(), Failure> {
    let mut handled = feature.handle(event, &fakes.context);
    let saved = standing_still(async {
        tokio::select! {
            biased;
            result = &mut handled => Some(result),
            _ = fakes.context.store.call(|_| Ok(())) => None,
        }
    });
    match saved.await {
        Some(result) => result,
        None => handled.await,
    }
}

#[tokio::test]
async fn every_reply_goes_into_a_thread_and_none_into_the_channel() {
    let (fakes, feature) = (Fakes::new(), feature(false));
    for (id, text) in (500..).zip([
        "when does alpha start?",
        "alpha tomorrow",
        "hi everyone!",
        AT_RISK,
        "alpha",
        // Over the limit: told once, and still pointed to help.
        "alpha",
        AT_RISK,
    ]) {
        let mention = mention(id, PERSON, text);
        feature.handle(mention, &fakes.context).await.unwrap();
    }
    assert_eq!(threads(&fakes), [500, 501, 502, 503, 504, 505, 506]);
    let texts = [
        "Alpha starts at noon.",
        "One of these?",
        "Ask an officer.",
        "Help is here.",
        "One of these?",
        "Later.",
        "Help is here.",
    ];
    let expected = (500..).zip(texts.map(str::to_owned));
    assert_eq!(sent(&fakes), expected.collect::<Vec<_>>());
}

#[tokio::test]
async fn a_mention_in_a_thread_is_answered_in_that_thread() {
    let (fakes, feature) = (Fakes::new(), feature(true));
    add_thread(&fakes);
    earlier(&fakes, &["beta sounds fun"]);
    for id in [910, 911] {
        let mention = mention_in(THREAD, id, PERSON, "when does it start?");
        feature.handle(mention, &fakes.context).await.unwrap();
    }
    let answer = (THREAD, "Beta starts at one.".to_owned());
    assert_eq!(sent(&fakes), [answer.clone(), answer]);
    assert_eq!(threads(&fakes), [0; 0]);
    // Only that thread was read, and its channel was looked up once.
    let read = [910, 911].map(|id| (Id::new(THREAD), Id::new(id)));
    assert_eq!(*fakes.world.history_requests.lock().unwrap(), read);
    assert_eq!(*fakes.world.lookups.lock().unwrap(), 1);
}

#[tokio::test]
async fn a_follow_up_in_the_bots_own_thread_stays_there() {
    let (fakes, feature) = (Fakes::new(), feature(false));
    say(&feature, &fakes, 500, "when does alpha start?").await;
    let again = mention_in(500, 501, PERSON, "when does beta start?");
    feature.handle(again, &fakes.context).await.unwrap();
    assert_eq!(threads(&fakes), [500]);
    let places: Vec<_> = sent(&fakes).into_iter().map(|(place, _)| place).collect();
    assert_eq!(places, [500, 500]);
}

#[tokio::test(start_paused = true)]
async fn a_thread_counts_only_if_its_channel_is_allowed() {
    let (fakes, feature) = (Fakes::new(), feature(false));
    add_thread_in(&fakes, 901, 301);
    let ask = |channel, id| mention_in(channel, id, PERSON, "when does alpha start?");
    // In another channel's thread, and in another channel.
    for channel in [901, 301] {
        let ask = ask(channel, channel + 50);
        feature.handle(ask, &fakes.context).await.unwrap();
    }
    // Where it is cannot be found out, so the bot is silent. It asks again the next time.
    add_thread(&fakes);
    for failure in [
        SendError::Temporary("synthetic"),
        SendError::Refused("synthetic"),
    ] {
        fakes.world.fail_with(Some(failure));
        feature
            .handle(ask(THREAD, 910), &fakes.context)
            .await
            .unwrap();
        fakes.world.fail_with(None);
        assert_eq!(fakes.world.effects(), []);
    }
    assert_eq!(rows(&fakes.context.store).await, 0);
    handle_paused(&feature, &fakes, ask(THREAD, 910))
        .await
        .unwrap();
    assert_eq!(sent(&fakes).len(), 1);
}

type Alerts = Arc<Mutex<Vec<Result<(), SendError>>>>;

/// Also returns what officers would be told.
fn feature_with_alerts() -> (Mentions, Alerts) {
    let alerts = Alerts::default();
    let seen = alerts.clone();
    let alert: ThreadAlert = Arc::new(move |result| seen.lock().unwrap().push(*result));
    (feature(false).with_alert(alert), alerts)
}

const NO_PERMISSION: SendError = SendError::Refused("the bot lacks Create Public Threads");

#[tokio::test]
async fn without_a_thread_the_reply_goes_into_the_channel() {
    let refused = SendError::Refused("synthetic");
    for (error, problem, told) in [
        // The check names the permission.
        (refused, Some(NO_PERMISSION), Some(NO_PERMISSION)),
        // Something else, such as too many threads.
        (refused, None, Some(refused)),
        (refused, Some(SendError::Temporary("x")), Some(refused)),
    ] {
        let fakes = Fakes::new();
        let (feature, alerts) = feature_with_alerts();
        *fakes.world.no_threads.lock().unwrap() = Some(error);
        *fakes.world.channel_problem.lock().unwrap() = problem;
        say(&feature, &fakes, 500, "when does alpha start?").await;
        let expected = Effect::ChannelMessage {
            channel: Id::new(CHANNEL),
            reply_to: Some(Id::new(500)),
            message: Outgoing {
                text: "Alpha starts at noon.".into(),
                components: vec![],
            },
        };
        assert_eq!(fakes.world.effects(), [expected]);
        let told: Vec<_> = told.into_iter().map(Err).collect();
        assert_eq!(*alerts.lock().unwrap(), told);
    }
}

/// The person took it back, so the reply must not show up in the channel.
#[tokio::test]
async fn a_deleted_mention_gets_no_reply() {
    let fakes = Fakes::new();
    let (feature, alerts) = feature_with_alerts();
    *fakes.world.no_threads.lock().unwrap() = Some(MESSAGE_GONE);
    say_nothing(&feature, &fakes, "I don't feel safe").await;
    say_nothing(&feature, &fakes, "when does alpha start?").await;
    assert_eq!(*alerts.lock().unwrap(), []);
}

async fn say_nothing(feature: &Mentions, fakes: &Fakes, text: &str) {
    let mention = mention(500 + text.len() as u64, PERSON, text);
    feature.handle(mention, &fakes.context).await.unwrap();
    assert_eq!(fakes.world.effects(), []);
}

#[tokio::test]
async fn a_thread_that_takes_no_messages_is_reported() {
    let fakes = Fakes::new();
    let (feature, alerts) = feature_with_alerts();
    add_thread(&fakes);
    for thread in [500, THREAD] {
        let closed = SendError::Refused("synthetic");
        fakes
            .world
            .closed
            .lock()
            .unwrap()
            .insert(Id::new(thread), closed);
    }
    *fakes.world.channel_problem.lock().unwrap() = Some(NO_PERMISSION);
    // The bot's new thread: it answers in the channel instead.
    say(&feature, &fakes, 500, "alpha").await;
    assert_eq!(sent(&fakes), [(CHANNEL, "One of these?".to_owned())]);
    // Someone else's thread: there is no other place.
    let ask = |id| mention_in(THREAD, id, PERSON, "alpha");
    let error = feature.handle(ask(910), &fakes.context).await.unwrap_err();
    assert_eq!(error.0, "synthetic");
    assert_eq!(*alerts.lock().unwrap(), [Err(NO_PERMISSION); 2]);
    // A locked thread is not a fault of the bot's settings.
    *fakes.world.channel_problem.lock().unwrap() = None;
    feature.handle(ask(911), &fakes.context).await.unwrap_err();
    assert_eq!(alerts.lock().unwrap().len(), 2);
    assert_eq!(sent(&fakes).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn lost_answers_never_give_two_threads_or_two_replies() {
    for (lost_threads, lost_messages, place, works) in [
        (1, 0, 500, true),
        (2, 2, 500, true),
        // Whether the thread exists is unknown, so the bot tries to write there.
        (3, 0, 500, true),
        (3, 2, 500, true),
        (3, 3, 500, false),
        // The reply may be there, so the bot does not add another one anywhere.
        (0, 3, 500, false),
    ] {
        let fakes = Fakes::new();
        *fakes.world.lost_threads.lock().unwrap() = lost_threads;
        *fakes.world.lost_messages.lock().unwrap() = lost_messages;
        let mention = mention(500, PERSON, "when does alpha start?");
        let (feature, alerts) = feature_with_alerts();
        let result = handle_paused(&feature, &fakes, mention).await;
        let case = format!("{lost_threads} {lost_messages}");
        assert_eq!(*alerts.lock().unwrap(), [], "{case}");
        assert_eq!(result.is_ok(), works, "{case}");
        assert_eq!(threads(&fakes), [500], "{case}");
        let reply = (place, "Alpha starts at noon.".to_owned());
        assert_eq!(sent(&fakes), [reply], "{case}");
    }
}

/// Officers can do nothing about an outage.
#[tokio::test(start_paused = true)]
async fn an_outage_without_a_thread_gives_a_reply_in_the_channel_and_no_alert() {
    let fakes = Fakes::new();
    let (feature, alerts) = feature_with_alerts();
    *fakes.world.lost_threads.lock().unwrap() = 3;
    let unknown = SendError::Refused("synthetic");
    fakes
        .world
        .closed
        .lock()
        .unwrap()
        .insert(Id::new(500), unknown);
    let ask = mention(500, PERSON, "when does alpha start?");
    handle_paused(&feature, &fakes, ask).await.unwrap();
    assert_eq!(
        sent(&fakes),
        [(CHANNEL, "Alpha starts at noon.".to_owned())]
    );
    assert_eq!(*alerts.lock().unwrap(), []);
}

/// Lets the check of the channels run a few times. Paused time jumps ahead.
async fn check_channels(feature: &Mentions, fakes: &Fakes) {
    let mut tasks = feature.tasks(&fakes.context);
    let hours = std::time::Duration::from_secs(2 * 60 * 60);
    let _ = tokio::time::timeout(hours, tasks.remove(1)).await;
}

#[tokio::test(start_paused = true)]
async fn the_channels_are_checked_at_the_start_and_every_hour() {
    let fakes = Fakes::with_practice_mode(true);
    let (feature, alerts) = feature_with_alerts();
    let take = || std::mem::take(&mut *alerts.lock().unwrap());
    *fakes.world.channel_problem.lock().unwrap() = Some(NO_PERMISSION);
    check_channels(&feature, &fakes).await;
    let seen = take();
    assert!(seen.len() >= 2 && seen.iter().all(|one| *one == Err(NO_PERMISSION)));
    // Discord does not answer, which says nothing.
    *fakes.world.channel_problem.lock().unwrap() = Some(SendError::Temporary("x"));
    check_channels(&feature, &fakes).await;
    assert_eq!(take(), []);
    *fakes.world.channel_problem.lock().unwrap() = None;
    check_channels(&feature, &fakes).await;
    assert_eq!(take().first(), Some(&Ok(())));
}

/// The check of a channel does not see that there are too many threads, so it must not tell
/// officers that all is well.
#[tokio::test(start_paused = true)]
async fn a_problem_that_the_check_cannot_see_lasts_until_a_thread_opens() {
    let fakes = Fakes::new();
    let (feature, alerts) = feature_with_alerts();
    let full = SendError::Refused("too many threads");
    *fakes.world.no_threads.lock().unwrap() = Some(full);
    let ask = mention(500, PERSON, "alpha");
    handle_paused(&feature, &fakes, ask).await.unwrap();
    check_channels(&feature, &fakes).await;
    assert_eq!(*alerts.lock().unwrap(), [Err(full)]);
    *fakes.world.no_threads.lock().unwrap() = None;
    let ask = mention(501, PERSON, "alpha");
    handle_paused(&feature, &fakes, ask).await.unwrap();
    check_channels(&feature, &fakes).await;
    assert_eq!(alerts.lock().unwrap().get(1), Some(&Ok(())));
}
