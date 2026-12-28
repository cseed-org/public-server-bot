//! What the dashboard hears about how the bot is doing.

use super::*;
use crate::{
    dashboard::NoAnswer,
    features::roles::status::{EVERY, REFUSED},
    health::PATIENCE,
};
use std::time::Duration;

const LINE: &str = "POST /api/bot/status";
const TEMPORARY: Result<(), SendError> = Err(SendError::Temporary("synthetic"));
const LASTING: Result<(), SendError> = Err(SendError::Refused("synthetic"));

impl Rig {
    fn status(&self) -> Value {
        self.roles.status(&self.fakes.context, 1_800_000_000)
    }

    /// `None` if the status leaves this check out.
    fn check(&self, name: &str) -> Option<bool> {
        let status = self.status();
        let checks = status["checks"].as_array().unwrap();
        let check = checks.iter().find(|check| check["name"] == name)?;
        check["ok"].as_bool()
    }

    /// Gives the bot an officer channel, which is private for now.
    async fn with_private_channel(&mut self) -> (Arc<OfficerChannel>, Arc<Privacy>) {
        let privacy = Arc::new(Privacy(Mutex::new(Ok(()))));
        let channel = OfficerChannel::new(Id::new(CHANNEL), Audience::default(), privacy.clone());
        channel.note_connection(true);
        channel.check_when_due().await;
        let channel = Arc::new(channel);
        let outbound = self.fakes.context.outbound.clone();
        self.fakes.context.outbound = outbound.with_officer_channel(channel.clone());
        (channel, privacy)
    }
}

#[tokio::test]
async fn it_holds_only_what_the_bot_knows() {
    let rig = Rig::new(builders([1])).await;
    rig.join(1, &[]);
    let first = rig.status();
    let started = first["startedAt"].as_str().unwrap();
    assert!(started.starts_with("2027-01-15T08:00:00"), "{started}");
    assert_eq!(first["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(first["practiceMode"], false);
    let known = json!([{"name": "discord", "ok": true}, {"name": "database", "ok": true}]);
    assert_eq!(first["checks"], known);
    assert_eq!(first.as_object().unwrap().len(), 4);

    rig.tick().await;
    assert_eq!(rig.check("feed"), Some(true));
    assert_eq!(rig.check("roles"), Some(true));
    assert_eq!(rig.check("website"), None, "nobody has used it yet");
    assert_eq!(rig.check("email"), None);
    rig.fakes.context.outbound.practice_from_now_on();
    assert_eq!(rig.status()["practiceMode"], true);
}

#[tokio::test(start_paused = true)]
async fn a_failure_counts_at_once_if_it_lasts_and_otherwise_if_a_later_use_fails_too() {
    let signals = Signals::default();
    let email = [Service::Email];
    assert_eq!(signals.last_worked(&email), None);
    // One person's setting.
    signals.note(Service::Email, &Err::<(), _>(SendError::Closed));
    assert_eq!(signals.last_worked(&email), None);
    signals.note(Service::Email, &TEMPORARY);
    tokio::time::advance(PATIENCE - Duration::from_secs(1)).await;
    signals.note(Service::Email, &TEMPORARY);
    assert_eq!(signals.last_worked(&email), Some(true));
    // Nobody used it since, so nobody knows.
    tokio::time::advance(100 * PATIENCE).await;
    assert_eq!(signals.last_worked(&email), Some(true));
    signals.note(Service::Email, &TEMPORARY);
    assert_eq!(signals.last_worked(&email), Some(false));
    signals.works(Service::Email);
    assert_eq!(signals.last_worked(&email), Some(true));
    signals.note(Service::Email, &LASTING);
    assert_eq!(signals.last_worked(&email), Some(false));
    // Only a success ends it.
    signals.note(Service::Email, &TEMPORARY);
    assert_eq!(signals.last_worked(&email), Some(false));
}

#[tokio::test(start_paused = true)]
async fn the_last_use_of_the_website_counts_but_each_role_has_to_work() {
    let signals = Signals::default();
    let both = [Service::Membership, Service::MemberName];
    signals.note(Service::Membership, &LASTING);
    assert_eq!(signals.last_worked(&both), Some(false));
    tokio::time::advance(Duration::from_secs(1)).await;
    signals.works(Service::MemberName);
    assert_eq!(signals.last_worked(&both), Some(true));

    let roles = [Service::MemberRole, Service::BuilderRole];
    assert_eq!(signals.all_work(&roles), None);
    signals.note(Service::MemberRole, &LASTING);
    signals.works(Service::BuilderRole);
    assert_eq!(signals.all_work(&roles), Some(false));
    signals.works(Service::MemberRole);
    assert_eq!(signals.all_work(&roles), Some(true));
}

#[tokio::test]
async fn the_officer_channel_has_to_be_private_and_usable() {
    let mut rig = Rig::new(builders([])).await;
    assert_eq!(rig.check("officer-channel"), None, "there is none");
    let (channel, privacy) = rig.with_private_channel().await;
    let check = async |answer: Result<(), NotPrivate>| {
        *privacy.0.lock().unwrap() = answer;
        channel.note_change();
        channel.check_when_due().await;
        rig.check("officer-channel")
    };
    assert_eq!(check(Ok(())).await, Some(true));
    let seen = NotPrivate::Seen(vec![Viewer::Everyone]);
    assert_eq!(check(Err(seen)).await, Some(false));
    assert_eq!(check(Ok(())).await, Some(true));
    // Discord may answer again soon.
    let unknown = SendError::Temporary("synthetic").into();
    assert_eq!(check(Err(unknown)).await, Some(true));
    assert_eq!(check(Ok(())).await, Some(true));
}

#[tokio::test]
async fn posting_an_alert_counts_for_the_officer_channel_but_raises_no_alert() {
    let mut rig = Rig::new(builders([])).await;
    rig.with_private_channel().await;
    let (world, context) = (&rig.fakes.world, &rig.fakes.context);
    for (failure, works) in [(LASTING, false), (Ok(()), true), (LASTING, false)] {
        world.fail_with(failure.err());
        rig.roles.signals.note(Service::Email, &LASTING);
        let mut alerts = rig.roles.alerts.lock().await;
        // Due every time.
        let store = &context.store;
        alerts.answered(Service::Email, store).await.unwrap();
        alerts.report(&rig.roles.signals, context).await;
        assert_eq!(alerts.failing(), [Service::Email]);
        drop(alerts);
        assert_eq!(rig.check("officer-channel"), Some(works));
    }
    assert_eq!(rig.notices().len(), 1);
    // In practice mode nothing is posted, so it says nothing.
    world.fail_with(None);
    context.outbound.practice_from_now_on();
    let sent = context.outbound.officer_notice(&Outgoing::default()).await;
    assert_eq!(sent, Ok(Sent::Practice));
    assert_eq!(rig.check("officer-channel"), Some(false));
}

/// Email fails again while officers are being told that it works, which fails too.
struct FailsMeanwhile(Arc<Signals>);

impl OfficerNotices for FailsMeanwhile {
    fn notify<'a>(
        &'a self,
        _: &'a Outgoing,
        _: Option<u64>,
    ) -> Boxed<'a, Result<Id<MessageMarker>, SendError>> {
        self.0.note(Service::Email, &LASTING);
        Box::pin(async { Err(SendError::Temporary("synthetic")) })
    }

    fn edit<'a>(
        &'a self,
        _: Id<MessageMarker>,
        _: &'a Outgoing,
    ) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async { TEMPORARY })
    }
}

#[tokio::test]
async fn news_of_a_recovery_that_fails_does_not_hide_a_new_failure() {
    let mut fakes = Fakes::new();
    let (signals, mut alerts) = (Arc::new(Signals::default()), Alerts::default());
    signals.note(Service::Email, &LASTING);
    alerts.report(&signals, &fakes.context).await;
    assert_eq!(fakes.world.effects().len(), 1);

    let world = &fakes.world;
    let senders = Senders {
        direct_messages: world.clone(),
        channels: world.clone(),
        mail: world.clone(),
        accounts: world.clone(),
        roles: world.clone(),
        nicknames: world.clone(),
        officers: Arc::new(FailsMeanwhile(signals.clone())),
    };
    let (store, clock) = (fakes.context.store.clone(), fakes.context.clock.clone());
    let usual = fakes.context.outbound.clone();
    fakes.context.outbound = Outbound::new(senders, false, store, clock);
    signals.works(Service::Email);
    alerts.report(&signals, &fakes.context).await;

    fakes.context.outbound = usual;
    alerts.report(&signals, &fakes.context).await;
    assert_eq!(alerts.failing(), [Service::Email]);
    assert_eq!(signals.last_worked(&[Service::Email]), Some(false));
    assert_eq!(fakes.world.effects().len(), 1, "it is not solved");
}

/// Any answer leaves the rest of the bot alone.
#[tokio::test]
async fn it_comes_every_minute_and_less_often_while_the_keys_are_refused() {
    let (logs, _guard) = Logs::collect(Level::INFO);
    let rig = Rig::new(builders([])).await;
    let mut known = None;
    for (status, answer, wait) in [
        (404, json!({}), EVERY),
        (500, json!({}), EVERY),
        (400, json!({}), EVERY),
        (413, json!({}), EVERY),
        (200, json!({"apiVersion": 1}), EVERY),
        (403, refusal(), REFUSED),
        (403, json!({}), REFUSED),
        (302, json!({}), REFUSED),
        (200, json!("x".repeat(5000)), EVERY),
    ] {
        rig.server.answer((LINE, status, answer));
        let sent = rig.roles.send_status(&rig.fakes.context, 0, &mut known);
        assert_eq!(sent.await, wait, "{status}");
        assert_eq!(rig.check("feed"), None, "{status}");
    }
    assert_eq!(known, None);
    assert_eq!(rig.server.matching(LINE).len(), 9);
    let text = logs.text();
    let said = text.matches("did not take how the bot is doing").count();
    assert_eq!(said, 5, "each problem once: {text}");
    let mistakes = text.matches("which is a mistake in the bot").count();
    assert_eq!(mistakes, 1, "{text}");
}

#[tokio::test]
async fn a_refused_token_is_told_to_officers_and_takes_no_role_away() {
    let rig = Rig::new(builders([1])).await;
    rig.join(1, &[]);
    rig.tick().await;
    rig.join(1, &[BUILDER]);
    assert_eq!(rig.changes().len(), 1);
    rig.server.answer((LINE, 401, refusal()));
    let mut known = None;
    let sent = rig.roles.send_status(&rig.fakes.context, 0, &mut known);
    assert_eq!(sent.await, REFUSED);
    assert_eq!(known, Some(NoAnswer::BadToken));
    assert_eq!(rig.check("feed"), Some(false));
    rig.fakes.clock.advance(60);
    rig.tick().await;
    assert_eq!(rig.notices_with("expired or was revoked"), 1);
    assert_eq!(rig.changes().len(), 1);
    assert_eq!(rig.requests().await, [""; 0]);
}
