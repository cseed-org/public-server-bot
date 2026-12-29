//! Someone at risk is pointed to help, also when the database does not work.

use super::*;

async fn read_only(fakes: &Fakes) {
    fakes
        .context
        .store
        .call(|db| db.execute_batch("PRAGMA query_only = 1"))
        .await
        .unwrap();
}

const WRITE_FAILED: Failure = Failure("the database could not be used");

#[tokio::test]
async fn read_only_mentions_offer_help_once_and_leave_ordinary_questions_unanswered() {
    let (fakes, feature) = (Fakes::new(), feature(true));
    read_only(&fakes).await;
    let (logs, _guard) = Logs::collect(Level::TRACE);
    for (id, text) in [
        (500, "when does alpha start?"),
        (501, AT_RISK),
        (501, AT_RISK),
    ] {
        let result = feature
            .handle(mention(id, PERSON, text), &fakes.context)
            .await;
        // Dispatch logs the returned error. It must look the same for every question.
        assert_eq!(result, Err(WRITE_FAILED));
    }
    assert_eq!(threads(&fakes), [501]);
    assert_eq!(sent(&fakes), [(501, "Help is here.".into())]);
    assert_eq!(labels(&fakes), ["I don't feel safe"]);
    assert_eq!(history_requests(&fakes), 0);
    assert_eq!(rows(&fakes.context.store).await, 0);
    assert_eq!(logs.text(), "");
}

#[tokio::test]
async fn read_only_presses_still_give_the_private_safety_answer_once() {
    let (fakes, feature) = (Fakes::new(), feature(false));
    say(&feature, &fakes, 500, "alpha").await;
    let (_, ordinary) = buttons(&fakes).remove(0);
    say(&feature, &fakes, 501, AT_RISK).await;
    let (_, safety) = buttons(&fakes).remove(0);
    read_only(&fakes).await;
    let (logs, _guard) = Logs::collect(Level::TRACE);
    let before = fakes.world.effects().len();
    for (id, button) in [(700, &ordinary), (701, &safety), (701, &safety)] {
        let mut press = payloads::button(button, true);
        press.id = Id::new(id);
        let event = Incoming::Interaction(Arc::new(press));
        assert_eq!(
            feature.handle(event, &fakes.context).await,
            Err(WRITE_FAILED)
        );
    }
    let effects = fakes.world.effects();
    let [Effect::Response(response)] = &effects[before..] else {
        panic!("expected one response");
    };
    let data = response.data.as_ref().unwrap();
    assert_eq!(data.flags, Some(MessageFlags::EPHEMERAL));
    assert_eq!(data.content.as_deref(), Some("Call 911."));
    assert_eq!(logs.text(), "");
}

#[tokio::test]
async fn read_only_practice_mode_only_sends_the_private_answer() {
    let (fakes, feature) = (Fakes::with_practice_mode(true), feature(false));
    read_only(&fakes).await;
    let event = mention(500, PERSON, AT_RISK);
    assert_eq!(
        feature.handle(event, &fakes.context).await,
        Err(WRITE_FAILED)
    );
    assert!(fakes.world.effects().is_empty());
    let id = feature.knowledge.safety().unwrap().id();
    let press = payloads::button(&format!("mentions:show-{id}"), true);
    let event = Incoming::Interaction(Arc::new(press));
    assert_eq!(
        feature.handle(event, &fakes.context).await,
        Err(WRITE_FAILED)
    );
    assert!(matches!(
        fakes.world.effects().as_slice(),
        [Effect::Response(_)]
    ));
}

#[tokio::test]
async fn read_only_help_is_limited_in_memory_for_an_hour() {
    let (fakes, feature) = (Fakes::new(), feature(false));
    read_only(&fakes).await;
    for id in 500..=500 + HELP_PER_HOUR as u64 {
        let event = mention(id, PERSON, AT_RISK);
        assert_eq!(
            feature.handle(event, &fakes.context).await,
            Err(WRITE_FAILED)
        );
    }
    assert_eq!(replies(&fakes).len(), HELP_PER_HOUR);
    fakes.clock.advance(HOUR);
    let event = mention(600, PERSON, AT_RISK);
    assert_eq!(
        feature.handle(event, &fakes.context).await,
        Err(WRITE_FAILED)
    );
    assert_eq!(replies(&fakes).len(), HELP_PER_HOUR + 1);
}

/// If sending fails too, the log must not tell help from any other mention or press.
#[tokio::test]
async fn read_only_and_failed_replies_report_only_the_database() {
    let (fakes, feature) = (Fakes::new(), feature(false));
    read_only(&fakes).await;
    add_thread(&fakes);
    let safety = feature.knowledge.safety().unwrap().id();
    let press = payloads::button(&format!("mentions:show-{safety}"), true);
    // The thread's channel is known from now on.
    let known = mention_in(THREAD, 910, PERSON, "alpha");
    assert_eq!(
        feature.handle(known, &fakes.context).await,
        Err(WRITE_FAILED)
    );
    fakes.world.fail_with(Some(SendError::Refused("synthetic")));
    for event in [
        mention(500, PERSON, "alpha"),
        mention(501, PERSON, AT_RISK),
        mention_in(THREAD, 911, PERSON, AT_RISK),
        Incoming::Interaction(Arc::new(press)),
    ] {
        assert_eq!(
            feature.handle(event, &fakes.context).await,
            Err(WRITE_FAILED)
        );
    }
    assert_eq!(fakes.world.effects(), []);
}

#[tokio::test]
async fn read_only_mentions_do_not_use_up_the_presses() {
    let (fakes, feature) = (Fakes::new(), feature(false));
    read_only(&fakes).await;
    for id in (500..).take(HELP_PER_HOUR) {
        let event = mention(id, PERSON, AT_RISK);
        assert_eq!(
            feature.handle(event, &fakes.context).await,
            Err(WRITE_FAILED)
        );
    }
    let (_, safety) = buttons(&fakes).remove(0);
    let before = fakes.world.effects().len();
    for id in (700..).take(HELP_PER_HOUR + 1) {
        let mut press = payloads::button(&safety, true);
        press.id = Id::new(id);
        let event = Incoming::Interaction(Arc::new(press));
        assert_eq!(
            feature.handle(event, &fakes.context).await,
            Err(WRITE_FAILED)
        );
    }
    assert_eq!(fakes.world.effects().len(), before + HELP_PER_HOUR);
}

/// Discord takes the answer to a press only within 3 seconds.
#[tokio::test(start_paused = true)]
async fn a_database_that_hangs_does_not_hold_back_help() {
    let (fakes, feature) = (Fakes::new(), feature(false));
    let safety = feature.knowledge.safety().unwrap().id();
    let press = payloads::button(&format!("mentions:show-{safety}"), true);
    let press = Incoming::Interaction(Arc::new(press));
    let (release, hang) = std::sync::mpsc::channel::<()>();
    let busy = fakes.context.store.call(move |_| {
        let _ = hang.recv();
        Ok(())
    });
    // The job runs on once it is sent.
    tokio::select! {
        biased;
        _ = busy => panic!("the database did not hang"),
        () = std::future::ready(()) => {}
    }
    let help = mention(501, PERSON, AT_RISK);
    for (event, seconds, answers) in [
        (mention(500, PERSON, "alpha"), 30, 0),
        // A new thread, and the reply in it.
        (help.clone(), 30, 2),
        (press.clone(), 3, 1),
    ] {
        let before = fakes.world.effects().len();
        let limit = std::time::Duration::from_secs(seconds);
        let handled = tokio::time::timeout(limit, feature.handle(event, &fakes.context));
        assert_eq!(handled.await.expect("too late"), Err(WRITE_FAILED));
        assert_eq!(fakes.world.effects().len(), before + answers);
    }
    // What the database still saves later keeps a repeated event from being answered again.
    drop(release);
    assert_eq!(rows(&fakes.context.store).await, 2);
    let before = fakes.world.effects().len();
    for event in [help, press] {
        let handled = feature.handle(event, &fakes.context);
        standing_still(handled).await.unwrap();
    }
    assert_eq!(fakes.world.effects().len(), before);
}

#[tokio::test]
async fn someone_at_risk_is_only_pointed_to_help() {
    let fakes = Fakes::new();
    let reply = say(&feature(true), &fakes, 500, AT_RISK).await;
    assert_eq!(reply, "Help is here.");
    assert_eq!(labels(&fakes), ["I don't feel safe"]);
    // Earlier messages could say what "it" is, but they are not read for this.
    let entry = "
## Is alpha safe?
Status: approved
Topic: alpha
Answer:
Yes.
";
    let answers = approve(&format!("{ANSWERS}{entry}"));
    let knowledge = Knowledge::parse(&answers).unwrap();
    let reads = Mentions::new([Id::new(CHANNEL)].into(), true, knowledge);
    assert_eq!(
        ask(&reads, "is it safe?", &["alpha"]).await,
        ("Help is here.".into(), 0)
    );
}

#[tokio::test]
async fn the_limits_do_not_keep_anyone_from_help() {
    let fakes = Fakes::new();
    let feature = feature(false);
    let mut ids = 500..;
    let mut say = async |text: &str| {
        let before = replies(&fakes).len();
        let mention = mention(ids.next().unwrap(), PERSON, text);
        feature.handle(mention, &fakes.context).await.unwrap();
        replies(&fakes).get(before).cloned()
    };
    for _ in 0..PER_HOUR {
        say("alpha").await;
    }
    assert_eq!(say("alpha tomorrow").await, Some("Later.".into()));
    assert_eq!(say("alpha tomorrow").await, None);
    let rows_before = rows(&fakes.context.store).await;
    for _ in 0..HELP_PER_HOUR {
        assert_eq!(say(AT_RISK).await, Some("Help is here.".into()));
        assert_eq!(labels(&fakes), ["I don't feel safe"]);
    }
    // The words must not be a way around the limit either.
    assert_eq!(say(AT_RISK).await, None);
    // Nothing on disk says that this person was at risk.
    assert_eq!(rows(&fakes.context.store).await, rows_before);

    // The same for the button. An hour later, all counts start again.
    let (_, id) = buttons(&fakes).remove(0);
    fakes.clock.advance(HOUR);
    let mut presses = 700..;
    for _ in 0..PRESSES_PER_HOUR as usize + HELP_PER_HOUR {
        let answer = press(&feature, &fakes, presses.next().unwrap(), &id).await;
        assert_eq!(answer, ["Call 911."]);
    }
    let answer = press(&feature, &fakes, presses.next().unwrap(), &id).await;
    assert_eq!(answer, [""; 0]);
}

/// Over the limit, a repeated event is not a second call for help.
#[tokio::test]
async fn help_is_sent_once_for_one_message() {
    let (fakes, feature) = (Fakes::new(), feature(false));
    // The last one is told about the limit, so nothing more is stored after it.
    for id in 500..=500 + u64::from(PER_HOUR) {
        say(&feature, &fakes, id, "alpha").await;
    }
    assert_eq!(replies(&fakes).last().unwrap(), "Later.");
    let before = replies(&fakes).len();
    for _ in 0..2 {
        let mention = mention(600, PERSON, AT_RISK);
        feature.handle(mention, &fakes.context).await.unwrap();
    }
    assert_eq!(replies(&fakes).len(), before + 1);
}
