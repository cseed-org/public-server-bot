//! What the dashboard hears about how the bot is doing.

use super::*;
use crate::{
    dashboard::NoAnswer,
    features::roles::{
        alerts::PATIENCE,
        status::{EVERY, REFUSED},
    },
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
async fn a_failure_counts_at_once_if_it_lasts_and_otherwise_after_five_minutes() {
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
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(signals.last_worked(&email), Some(false));
    signals.works(Service::Email);
    assert_eq!(signals.last_worked(&email), Some(true));
    signals.note(Service::Email, &LASTING);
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
    let privacy = Arc::new(Privacy(Mutex::new(Ok(()))));
    let channel = OfficerChannel::new(Id::new(CHANNEL), Audience::default(), privacy.clone());
    channel.note_connection(true);
    let channel = Arc::new(channel);
    let outbound = rig.fakes.context.outbound.clone();
    rig.fakes.context.outbound = outbound.with_officer_channel(channel.clone());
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
    rig.roles.signals.note(Service::Discord, &LASTING);
    assert_eq!(rig.check("officer-channel"), Some(false));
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
    assert_eq!(rig.server.matching(LINE).len(), 7);
    let text = logs.text();
    let said = text.matches("did not take how the bot is doing").count();
    assert_eq!(said, 4, "404 and 500 are one problem: {text}");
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
