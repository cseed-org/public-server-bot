//! Tells the officer dashboard every minute how the bot is doing: only what the bot knows already,
//! and no text, names or IDs.

use super::{Roles, alerts::Service, dashboard::explain};
use crate::{
    dashboard::NoAnswer, features::Context, health::PATIENCE, officer_channel::NotPrivate,
};
use serde_json::{Value, json};
use std::time::Duration;
use twilight_model::util::Timestamp;

const PATH: &str = "/api/bot/status";
pub const EVERY: Duration = Duration::from_secs(60);
/// While the bot's keys are refused, which only a person can change.
pub const REFUSED: Duration = Duration::from_secs(10 * 60);
/// Discord ends connections now and then, and the bot is back within seconds.
const RECONNECTING: Duration = Duration::from_secs(60);

impl Roles {
    /// Runs apart from everything else, so that a slow dashboard holds up nothing.
    pub(super) async fn report_status(&self, context: &Context) {
        let started = context.clock.now();
        let mut problem = None;
        loop {
            let wait = self.send_status(context, started, &mut problem).await;
            tokio::time::sleep(wait).await;
        }
    }

    /// Returns how long to wait before the next one. `known` is the problem of the last one, so
    /// that each is logged once.
    pub(super) async fn send_status(
        &self,
        context: &Context,
        started: i64,
        known: &mut Option<NoAnswer>,
    ) -> Duration {
        let status = self.status(context, started);
        let answer = self.dashboard.post(PATH, &status).await;
        // What a newer dashboard answers does not matter.
        let problem = answer.err().filter(|why| *why != NoAnswer::Unreadable);
        let before = std::mem::replace(known, problem);
        let Some(problem) = *known else { return EVERY };
        if problem == NoAnswer::BadToken {
            // The list of Launchpad roles needs the same token.
            let error = Err::<(), _>(explain(problem));
            self.signals.note(Service::Dashboard, &error);
        }
        let (wait, why) = match problem {
            NoAnswer::BadToken | NoAnswer::Refused | NoAnswer::MissingScope | NoAnswer::SignIn => {
                (REFUSED, "it or Cloudflare Access refused the bot's keys")
            }
            NoAnswer::Invalid => (
                EVERY,
                "it does not accept what the bot sends, which is a mistake in the bot",
            ),
            NoAnswer::Unreachable | NoAnswer::Failed | NoAnswer::Unreadable => (
                EVERY,
                "it could not be reached, had a problem, or is older than this",
            ),
        };
        if before != Some(problem) {
            tracing::warn!("the dashboard did not take how the bot is doing: {why}");
        }
        wait
    }

    pub(super) fn status(&self, context: &Context, started: i64) -> Value {
        let vitals = &context.vitals;
        let offline = vitals.disconnected_for();
        let connected = offline.is_none_or(|time| time < RECONNECTING);
        let signals = &self.signals;
        let roles = [
            Service::MemberRole,
            Service::BuilderRole,
            Service::MentorRole,
            Service::People,
        ];
        // Without the list of accounts, everything works for the members themselves. If it fails,
        // officers get an alert.
        let website = [
            Service::Membership,
            Service::MembershipCheck,
            Service::MemberName,
        ];
        let checks = [
            ("discord", Some(connected)),
            ("database", Some(vitals.database_works())),
            ("feed", signals.last_worked(&[Service::Dashboard])),
            ("officer-channel", self.officer_channel_works(context)),
            ("roles", signals.all_work(&roles)),
            ("website", signals.last_worked(&website)),
            ("email", signals.last_worked(&[Service::Email])),
        ];
        // What the bot has not used yet is left out.
        let checks = checks.into_iter();
        let checks = checks.filter_map(|(name, ok)| Some(json!({"name": name, "ok": ok?})));
        let started = Timestamp::from_secs(started).ok();
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "startedAt": started.map(|at| at.iso_8601().to_string()),
            "practiceMode": context.outbound.is_practicing(),
            "checks": checks.collect::<Vec<_>>(),
        })
    }

    /// Whether the officer channel is private, and the bot can post there.
    fn officer_channel_works(&self, context: &Context) -> Option<bool> {
        let channel = context.outbound.officer_channel()?;
        let private = channel.held_back().is_none_or(|(time, reason)| {
            let may_pass = matches!(reason, NotPrivate::Unknown(error) if !error.is_lasting());
            may_pass && time < PATIENCE
        });
        Some(private && channel.posting_works() != Some(false))
    }
}
