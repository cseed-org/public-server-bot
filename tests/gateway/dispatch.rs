//! Which feature gets which event, and what waits for what.

use super::*;

#[tokio::test]
async fn events_reach_the_right_features() {
    let (logs, _guard) = Logs::collect(Level::INFO);
    let server = FakeGateway::start().await;
    let (features, seen, release) = recorders();
    let mut bot = Bot::start(&server.url, features);
    let (mut connection, _) = within(server.accept_ready()).await;

    let mut elsewhere = button_json("one:elsewhere", true);
    elsewhere["guild_id"] = json!("201");
    let mut other_member = member_json(PERSON, &[]);
    other_member["guild_id"] = json!("201");
    let left = json!({"guild_id": GUILD.to_string(), "user": user(PERSON, false)});
    let mut other_left = left.clone();
    other_left["guild_id"] = json!("201");
    let events = [
        ("INTERACTION_CREATE", button_json("one:slow", true)),
        ("INTERACTION_CREATE", button_json("two:in-dm", false)),
        (
            "INTERACTION_CREATE",
            form_json("two:form", &[("email", PRIVATE)]),
        ),
        ("INTERACTION_CREATE", button_json("one:crash", true)),
        ("INTERACTION_CREATE", button_json("one:fail", true)),
        ("INTERACTION_CREATE", command_json("two-list-all")),
        ("INTERACTION_CREATE", command_json("nobody-x")),
        ("INTERACTION_CREATE", button_json("nobody:x", true)),
        ("INTERACTION_CREATE", button_json("no-separator", true)),
        ("INTERACTION_CREATE", elsewhere),
        ("GUILD_MEMBER_ADD", member_json(PERSON, &[])),
        ("GUILD_MEMBER_ADD", other_member.clone()),
        // Twice, so that mixing up the servers changes the numbers below.
        ("GUILD_MEMBER_UPDATE", other_member.clone()),
        ("GUILD_MEMBER_UPDATE", other_member),
        ("GUILD_MEMBER_REMOVE", other_left.clone()),
        ("GUILD_MEMBER_REMOVE", other_left),
        ("GUILD_MEMBER_UPDATE", member_json(PERSON, &[])),
        ("GUILD_MEMBER_REMOVE", left),
    ];
    for (sequence, (name, event)) in (2..).zip(events) {
        connection.dispatch(sequence, name, event).await;
    }
    // The last event sent has arrived, and the slow handler is still running.
    until(|| {
        seen.lock()
            .unwrap()
            .iter()
            .filter(|what| what.ends_with("left"))
            .count()
            == 2
    })
    .await;
    assert!(!seen.lock().unwrap().contains(&"one slow".to_owned()));

    // Stopping lets it finish.
    bot.stop();
    within(connection.closed()).await;
    release.notify_one();
    bot.finished().await.unwrap();
    let mut seen = seen.lock().unwrap().clone();
    seen.sort();
    assert_eq!(
        seen,
        [
            "one joined",
            "one left",
            "one slow",
            "one updated",
            "two command",
            "two form",
            "two in-dm",
            "two joined",
            "two left",
            "two updated",
        ]
    );
    let text = logs.text();
    assert_eq!(text.matches("a handler crashed").count(), 1, "{text}");
    assert_eq!(text.matches("synthetic failure").count(), 1, "{text}");
    assert_eq!(text.matches("belongs to no feature").count(), 3, "{text}");
    assert!(!text.contains(PRIVATE), "{text}");
}

/// Holds every join until released, and notes the buttons.
#[derive(Default)]
struct Busy {
    release: Notify,
    joins: Mutex<usize>,
    presses: Mutex<usize>,
}

impl Feature for Busy {
    fn name(&self) -> &'static str {
        "busy"
    }

    fn handle<'a>(&'a self, incoming: Incoming, _: &'a Context) -> Boxed<'a, Result<(), Failure>> {
        Box::pin(async move {
            if matches!(incoming, Incoming::Interaction(_)) {
                *self.presses.lock().unwrap() += 1;
            } else {
                *self.joins.lock().unwrap() += 1;
                self.release.notified().await;
            }
            Ok(())
        })
    }
}

#[tokio::test]
async fn a_button_does_not_wait_behind_other_events() {
    let (logs, _guard) = Logs::collect(Level::INFO);
    let server = FakeGateway::start().await;
    let feature = Arc::new(Busy::default());
    let _bot = Bot::start(&server.url, vec![feature.clone()]);
    let (mut connection, _) = within(server.accept_ready()).await;

    // Every place is taken.
    let mut sequence = 1;
    for _ in 0..16 {
        sequence += 1;
        let join = member_json(PERSON, &[]);
        connection
            .dispatch(sequence, "GUILD_MEMBER_ADD", join)
            .await;
    }
    until(|| *feature.joins.lock().unwrap() == 16).await;
    let press = button_json("busy:press", true);
    connection
        .dispatch(100, "INTERACTION_CREATE", press.clone())
        .await;
    until(|| *feature.presses.lock().unwrap() == 1).await;

    // The queue is full too, so events are dropped, but not the button.
    for sequence in 101..400 {
        let join = member_json(PERSON, &[]);
        connection
            .dispatch(sequence, "GUILD_MEMBER_ADD", join)
            .await;
    }
    until(|| logs.text().contains("too many events are waiting")).await;
    connection.dispatch(400, "INTERACTION_CREATE", press).await;
    until(|| *feature.presses.lock().unwrap() == 2).await;
    assert_eq!(*feature.joins.lock().unwrap(), 16);
}

/// Holds every press of `held:slow` until released, and counts the presses of each kind.
#[derive(Default)]
struct Held {
    release: Notify,
    slow: Mutex<usize>,
    ended: Mutex<usize>,
    quick: Mutex<usize>,
}

impl Feature for Held {
    fn name(&self) -> &'static str {
        "held"
    }

    fn handle<'a>(&'a self, incoming: Incoming, _: &'a Context) -> Boxed<'a, Result<(), Failure>> {
        Box::pin(async move {
            let Incoming::Interaction(press) = incoming else {
                return Ok(());
            };
            if parse_custom_id(&press) == Some(("held", "slow")) {
                *self.slow.lock().unwrap() += 1;
                self.release.notified().await;
                *self.ended.lock().unwrap() += 1;
            } else {
                *self.quick.lock().unwrap() += 1;
            }
            Ok(())
        })
    }
}

fn press_by(who: u64, custom_id: &str) -> Value {
    let mut press = button_json(custom_id, true);
    press["member"]["user"] = user(who, false);
    press
}

/// How many presses were refused. Nothing else may have been sent.
fn refusals(bot: &Bot) -> usize {
    let effects = bot.fakes.world.effects();
    for effect in &effects {
        let Effect::Response(response) = effect else {
            panic!("only an answer may go out");
        };
        let data = response.data.as_ref().unwrap();
        assert_eq!(data.flags, Some(MessageFlags::EPHEMERAL));
        let text = "Something went wrong. Please try again in a few minutes.";
        assert_eq!(data.content.as_deref(), Some(text));
    }
    effects.len()
}

#[tokio::test]
async fn one_persons_slow_presses_leave_places_for_others() {
    let server = FakeGateway::start().await;
    let feature = Arc::new(Held::default());
    let bot = Bot::start(&server.url, vec![feature.clone()]);
    let (mut connection, _) = within(server.accept_ready()).await;
    for sequence in 2..22 {
        let slow = press_by(PERSON, "held:slow");
        connection
            .dispatch(sequence, "INTERACTION_CREATE", slow)
            .await;
    }
    until(|| *feature.slow.lock().unwrap() == 16).await;
    let other = press_by(5000, "held:quick");
    connection.dispatch(22, "INTERACTION_CREATE", other).await;
    until(|| *feature.quick.lock().unwrap() == 1).await;
    until(|| refusals(&bot) == 4).await;

    // Once those have ended, the same person has places again.
    feature.release.notify_waiters();
    until(|| *feature.ended.lock().unwrap() == 16).await;
    let again = press_by(PERSON, "held:quick");
    connection.dispatch(23, "INTERACTION_CREATE", again).await;
    until(|| *feature.quick.lock().unwrap() == 2).await;
}

#[tokio::test]
async fn a_press_that_finds_every_place_taken_is_answered() {
    let server = FakeGateway::start().await;
    let feature = Arc::new(Held::default());
    let bot = Bot::start(&server.url, vec![feature.clone()]);
    let (mut connection, _) = within(server.accept_ready()).await;
    let mut sequence = 1;
    for person in 0..16 {
        for _ in 0..16 {
            sequence += 1;
            let slow = press_by(5000 + person, "held:slow");
            connection
                .dispatch(sequence, "INTERACTION_CREATE", slow)
                .await;
        }
        // Not all at once, because the queue holds only 256.
        let sent = 16 * (usize::try_from(person).unwrap() + 1);
        until(|| *feature.slow.lock().unwrap() == sent).await;
    }
    assert_eq!(refusals(&bot), 0);
    let other = press_by(PERSON, "held:quick");
    connection.dispatch(300, "INTERACTION_CREATE", other).await;
    until(|| refusals(&bot) == 1).await;
    assert_eq!(*feature.quick.lock().unwrap(), 0);
}
