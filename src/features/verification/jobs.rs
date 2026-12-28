//! The background job: finds new people, sends invitations and reminders, and gives roles that
//! are still owed. It also asks the website about accounts, and sends it members' accounts.

use super::{
    Verification, codes,
    people::{self, Due, Ended, Kind, Seen},
    questions::{self, Asking, LINKS_TO_READ},
    ui,
};
use crate::{
    error::{Failure, SendError},
    features::Context,
    outbound::Sent,
};
use std::time::Duration;

/// Each round sends at most one direct message, so a crowd is answered slowly.
const ROUND: Duration = Duration::from_secs(20);
const ROLES_PER_ROUND: usize = 5;
/// How often to look for people whose events the bot missed.
const CHECK_EVERY: i64 = 6 * 60 * 60;
const CHECK_RETRY: i64 = 5 * 60;
/// How long to stop all direct messages once Discord limits them.
const PAUSE: i64 = 24 * 60 * 60;
/// A page with fewer members than this is the last one.
const PAGE: usize = 1000;
const PAUSED: &str = "messages_limited";

#[derive(Debug, Default)]
pub(super) struct Rounds {
    started: bool,
    next_check: i64,
    pub asking: Asking,
}

fn report(what: &'static str, result: Result<(), Failure>) {
    if let Err(error) = result {
        tracing::error!("{what}: {error}");
    }
}

impl Verification {
    pub(super) async fn run_jobs(&self, context: &Context) {
        let mut rounds = Rounds::default();
        loop {
            self.round(&mut rounds, context).await;
            tokio::time::sleep(ROUND).await;
        }
    }

    pub(super) async fn round(&self, rounds: &mut Rounds, context: &Context) {
        let now = context.clock.now();
        if !rounds.started {
            // Nothing may be sent before it is known who was here first.
            let started = context
                .store
                .call(move |db| {
                    codes::forget_unfinished(db)?;
                    people::start(db, now)
                })
                .await;
            rounds.started = started.is_ok();
            if let Err(error) = started {
                tracing::error!("verification could not start: {}", Failure::from(error));
                return;
            }
        }
        if now >= rounds.next_check {
            let checked = self.check_members(context).await;
            rounds.next_check = now
                + if checked.is_ok() {
                    CHECK_EVERY
                } else {
                    CHECK_RETRY
                };
            report("the member list could not be checked", checked);
            let cleaned = context.store.call(move |db| codes::clean_up(db, now)).await;
            report(
                "old records could not be deleted",
                cleaned.map_err(Into::into),
            );
        }
        report(
            "the website will be asked later about accounts",
            self.ask_website(rounds, context).await,
        );
        report("a role could not be given", self.owed_roles(context).await);
        report(
            "officers will be told later about a second account",
            self.tell_officers(None, context).await,
        );
        report(
            "officers will get a notice later",
            self.tell_marked(context).await,
        );
        report(
            "a message could not be sent",
            self.next_message(&rounds.asking, context).await,
        );
        report(
            "Discord accounts will be sent to the website later",
            self.send_links(context).await,
        );
        tracing::debug!("a round of verification has ended");
    }

    /// Finds people who joined, or finished join screening, without the bot noticing.
    async fn check_members(&self, context: &Context) -> Result<(), Failure> {
        let mut after = None;
        loop {
            let page = context.members.page(after).await?;
            let Some(last) = page.last() else {
                break;
            };
            after = Some(last.user.id);
            let seen: Vec<_> = page
                .iter()
                .map(|member| Seen::new(member, self.0.member_role))
                .collect();
            let holders: Vec<_> = page
                .iter()
                .filter(|member| !member.user.bot && member.roles.contains(&self.0.member_role))
                .map(|member| member.user.id)
                .collect();
            let now = context.clock.now();
            context
                .store
                .call(move |db| {
                    people::note(db, &seen, false, now)?;
                    questions::have_role(db, &holders, now)
                })
                .await?;
            self.link_again(&page, context).await?;
            if page.len() < PAGE {
                break;
            }
        }
        // The bot itself is a member, so an empty list is a mistake.
        if after.is_some() {
            let all_noted = |db: &mut _| people::unmark(db, LINKS_TO_READ);
            context.store.call(all_noted).await?;
        }
        Ok(())
    }

    async fn owed_roles(&self, context: &Context) -> Result<(), Failure> {
        for _ in 0..ROLES_PER_ROUND {
            let now = context.clock.now();
            let claimed = context.store.call(move |db| people::claim_role(db, now));
            let Some(who) = claimed.await? else {
                break;
            };
            self.give_role(who, context).await?;
        }
        Ok(())
    }

    async fn next_message(&self, asking: &Asking, context: &Context) -> Result<(), Failure> {
        let now = context.clock.now();
        let held_since = asking.held_since(now);
        let claimed = context
            .store
            .call(move |db| {
                if people::marked_since(db, PAUSED, now - PAUSE)? {
                    return Ok(None);
                }
                people::claim_message(db, held_since, now)
            })
            .await?;
        let Some(due) = claimed else {
            return Ok(());
        };
        let sent = self.send_message(due, context).await;
        let limited = sent == Err(SendError::Limited);
        let ended = match sent {
            Ok(ended) => ended,
            Err(SendError::Limited) => Ended::Postponed,
            // With `Closed`, the person does not accept messages. With `Temporary`, Discord may
            // have posted the message although its answer was lost, and nobody may get two. The
            // channel button still works for them.
            Err(SendError::Closed | SendError::Refused(_) | SendError::Temporary(_)) => Ended::Done,
        };
        context
            .store
            .call(move |db| {
                if limited {
                    people::mark(db, PAUSED, 0, now)?;
                }
                people::end_message(db, due, ended, now)
            })
            .await?;
        if limited {
            let text = "Discord is limiting the bot's direct messages. Invitations are paused for \
                        24 hours; the channel button still works";
            self.alert("messages", text, None, context).await;
        }
        match sent {
            Ok(_) | Err(SendError::Closed) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    /// Looks at the person again just before sending.
    async fn send_message(&self, due: Due, context: &Context) -> Result<Ended, SendError> {
        let member = match context.members.fetch(due.person).await {
            Ok(Some(member)) => member,
            Ok(None) => return Ok(Ended::Left),
            Err(error) => {
                tracing::warn!("a message has to wait: {error}");
                return Ok(Ended::Postponed);
            }
        };
        if Seen::new(&member, self.0.member_role).skip {
            return Ok(Ended::Unneeded);
        }
        if member.pending {
            return Ok(Ended::Pending);
        }
        let texts = &self.0.texts;
        let message = match due.kind {
            Kind::Invite => ui::message(&texts.invite, &[ui::VERIFY, ui::REMIND, ui::DECLINE]),
            Kind::Reminder => ui::message(&texts.reminder, &[ui::VERIFY]),
        };
        context
            .outbound
            .direct_message(due.person, &message)
            .await
            .map(|sent| match sent {
                Sent::Yes => Ended::Done,
                Sent::Practice => Ended::Practiced,
            })
    }
}
