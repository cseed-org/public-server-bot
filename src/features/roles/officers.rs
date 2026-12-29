//! What people press and type: asking for help, and everything officers decide.

use super::{
    DAY, Roles,
    alerts::Service,
    left, messages,
    review::{Outcome, service, try_change},
    state::{self, Decision, Filed, Kind, List, Press, Request},
};
use crate::{
    error::Failure,
    features::{Context, parse_custom_id},
    outbound::{Outgoing, RoleAction, RoleChange},
    store::NEEDS_REPAIR,
};
use rusqlite::Connection;
use std::sync::PoisonError;
use twilight_model::{
    application::interaction::{
        Interaction, InteractionData, application_command::CommandOptionValue,
    },
    http::interaction::InteractionResponse,
    id::{Id, marker::UserMarker},
};

pub const SUMMARY: &str = "roles-summary";
pub const FORGET: &str = "roles-forget";

/// How a help request ends if the owner has chosen another Member role since.
const OTHER_ROLE: &str = "The Member role has changed since this request, so no role was given. Ask \
                          them to request help again. Closed";

/// A button's action, read from its `custom_id`. Treat it as something a stranger wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Help(&'static str),
    Decide(i64, Decision),
    /// The number of the question about this list.
    Accept(List, i64),
    Forget(Id<UserMarker>),
}

impl Action {
    pub fn parse(action: &str) -> Option<Self> {
        let (name, value) = action.split_once(':')?;
        Some(match name {
            "help" => Self::Help(messages::help_reason(value)),
            "yes" => Self::Decide(value.parse().ok()?, Decision::Yes),
            "no" => Self::Decide(value.parse().ok()?, Decision::No),
            "accept" => {
                let (list, question) = value.split_once(':')?;
                Self::Accept(List::parse(list)?, question.parse().ok()?)
            }
            "forget" => Self::Forget(value.parse().ok()?),
            _ => return None,
        })
    }
}

/// Tells the officer if what they pressed could not be saved. Nothing has happened by then.
async fn told<T>(
    press: &Interaction,
    saved: Result<T, Failure>,
    context: &Context,
) -> Result<T, Failure> {
    if saved.is_err() {
        let answer = messages::private_text(messages::FAILED);
        context.interactions.respond(press, &answer).await?;
    }
    saved
}

impl Roles {
    pub(super) async fn interaction(
        &self,
        press: &Interaction,
        context: &Context,
    ) -> Result<(), Failure> {
        let Some(who) = press.author_id() else {
            return Ok(());
        };
        let action = parse_custom_id(press).and_then(|(_, action)| Action::parse(action));
        if let Some(Action::Help(reason)) = action {
            return self.help(press, who, reason, context).await;
        }
        let reply = async |response: InteractionResponse| {
            context.interactions.respond(press, &response).await
        };
        // Discord sends the presser's current roles with every press.
        if !self.is_officer(press, context) {
            reply(messages::private_text(messages::OFFICERS_ONLY)).await?;
            return Ok(());
        }
        match action {
            Some(Action::Decide(id, decision)) => {
                self.decide(press, who, id, decision, context).await?;
            }
            Some(Action::Accept(list, question)) => {
                let confirmed =
                    state::confirm_list(&context.store, list, question, context.clock.now()).await;
                let confirmed = told(press, confirmed, context).await?;
                reply(if confirmed {
                    messages::replace(&format!(
                        "<@{who}> confirmed the shorter list. The bot checks it again."
                    ))
                } else {
                    messages::private_text(
                        "The list has changed since this message. The bot checks it again now, \
                         and asks again if it still looks wrong.",
                    )
                })
                .await?;
                let mut alerts = self.alerts.lock().await;
                alerts.answered(service(list), &context.store).await?;
            }
            Some(Action::Forget(person)) => {
                // Discord waits only 3 seconds for this, and the turn can take longer. If it fails,
                // the officer was told that the press failed, so nothing may be deleted.
                //
                // The first answer can name things to do by hand that nothing repeats. So another
                // press never replaces it, and gets a message of its own.
                let first = press.message.as_ref().is_none_or(|question| {
                    let pressed = self.pressed.lock();
                    let mut pressed = pressed.unwrap_or_else(PoisonError::into_inner);
                    pressed.insert(question.id)
                });
                reply(if first {
                    messages::replace_later()
                } else {
                    messages::private_later()
                })
                .await?;
                let _turn = self.deletions.lock().await;
                let forgotten = state::forget(&context.store, person).await;
                let forgotten = match forgotten {
                    Ok(forgotten) => forgotten,
                    Err(error) => {
                        let answer = messages::text(if error == NEEDS_REPAIR {
                            messages::NOT_DELETED
                        } else {
                            messages::FAILED
                        });
                        context.interactions.edit(press, &answer).await?;
                        return Err(error);
                    }
                };
                self.stop_waiting(person);
                let text = messages::forgotten(person, &forgotten, self.settings.channel);
                let answer = messages::text(text.as_str());
                context.interactions.edit(press, &answer).await?;
                // Any others come in a notice.
                let named = forgotten.unsure.iter().take(messages::LINKS);
                let noted = left::told(&context.store, named.copied().collect()).await;
                self.take_out_of_messages(press, text, context).await?;
                noted?;
            }
            Some(Action::Help(_)) => {}
            None => self.command(press, context).await?,
        }
        Ok(())
    }

    /// The last part of a deletion. The database is done, so a failure here only adds to `text`,
    /// the answer that the officer already has.
    pub(super) async fn take_out_of_messages(
        &self,
        press: &Interaction,
        mut text: String,
        context: &Context,
    ) -> Result<(), Failure> {
        let store = &context.store;
        let by_hand = self.redact(context).await?;
        let left = state::redactions(store).await?.len();
        if left == 0 {
            return Ok(());
        }
        if !by_hand.is_empty() {
            text.push_str("\n\n");
            text.push_str(&messages::delete_by_hand(context.guild, &by_hand));
        }
        if left > by_hand.len() {
            text.push_str(
                "\n\nSome messages about requests still name people. The bot keeps trying.",
            );
        }
        context
            .interactions
            .edit(press, &messages::text(text))
            .await?;
        for posted in by_hand {
            state::redacted(store, posted.message).await?;
        }
        Ok(())
    }

    fn is_officer(&self, press: &Interaction, context: &Context) -> bool {
        press.guild_id == Some(context.guild)
            && press
                .member
                .as_ref()
                .is_some_and(|member| member.roles.contains(&self.settings.officer))
    }

    async fn command(&self, press: &Interaction, context: &Context) -> Result<(), Failure> {
        let Some(InteractionData::ApplicationCommand(command)) = &press.data else {
            // From another version of the bot.
            let answer = messages::replace(messages::OLD_BUTTON);
            context.interactions.respond(press, &answer).await?;
            return Ok(());
        };
        match command.name.as_str() {
            SUMMARY => {
                let since = context.clock.now() - DAY;
                let counts = state::counts(&context.store, since).await?;
                let channel = context.outbound.officer_channel();
                let held_back = channel.and_then(|channel| channel.held_back());
                let held_back = held_back.as_ref().map(|(time, reason)| {
                    let seconds = i64::try_from(time.as_secs()).unwrap_or(0);
                    (context.clock.now() - seconds, reason)
                });
                let failing = self.alerts.lock().await.failing();
                let left = self.left_summary(context).await?;
                let summary = messages::summary(&counts, left, &failing, held_back);
                let response = messages::private(summary);
                context.interactions.respond(press, &response).await?;
            }
            FORGET => {
                let person = command
                    .options
                    .iter()
                    .find_map(|option| match option.value {
                        CommandOptionValue::User(person) => Some(person),
                        _ => None,
                    });
                let person = person.ok_or(Failure("a command came without a person"))?;
                // The dashboard can take longer than Discord waits for a first response.
                let later = messages::private_later();
                context.interactions.respond(press, &later).await?;
                let list = self.dashboard.launchpad().await;
                self.signals.note(Service::Dashboard, &list);
                let on_list = list
                    .ok()
                    .map(|list| list.iter().any(|(one, _)| *one == person));
                let question = messages::confirm_forget(person, on_list);
                context.interactions.edit(press, &question).await?;
            }
            _ => return Err(Failure("a command of the roles feature is not known")),
        }
        Ok(())
    }

    /// Anyone may ask, also from a DM. Officers then decide.
    async fn help(
        &self,
        press: &Interaction,
        who: Id<UserMarker>,
        reason: &'static str,
        context: &Context,
    ) -> Result<(), Failure> {
        let later = messages::private_later();
        context.interactions.respond(press, &later).await?;
        let result = self.file_help(who, reason, context).await;
        let answer = Outgoing {
            text: result.unwrap_or(messages::FAILED).to_owned(),
            components: vec![],
        };
        context.interactions.edit(press, &answer).await?;
        result?;
        self.post_requests(context).await
    }

    async fn file_help(
        &self,
        who: Id<UserMarker>,
        reason: &'static str,
        context: &Context,
    ) -> Result<&'static str, Failure> {
        let role = self.settings.member;
        let Some(member) = context.members.fetch(who).await? else {
            return Ok("Join the server first, then ask again.");
        };
        if member.roles.contains(&role) {
            return Ok("You already have the Member role.");
        }
        let now = context.clock.now();
        let filed = state::ask_for_help(&context.store, who, role, reason, now).await?;
        Ok(match filed {
            Filed::New => {
                "Officers have your request. If they approve it, you get the Member role."
            }
            Filed::AlreadyOpen => "Officers already have your request.",
            Filed::TooMany => {
                "You have asked several times this month. Please message an officer instead."
            }
        })
    }

    async fn decide(
        &self,
        press: &Interaction,
        officer: Id<UserMarker>,
        id: i64,
        decision: Decision,
        context: &Context,
    ) -> Result<(), Failure> {
        let store = &context.store;
        let now = context.clock.now();
        let shown = press.message.as_ref().map(|message| message.id);
        let claimed = state::claim(store, id, shown, officer, now).await;
        let answer = match told(press, claimed, context).await? {
            Press::Claimed(request) => Ok(request),
            Press::UnknownMessage => Err(messages::private(messages::unknown_message(id))),
            Press::Settled => Err(messages::private_text(
                "Another officer already handled this, or it was closed.",
            )),
        };
        let request = match answer {
            Ok(request) => request,
            Err(answer) => {
                context.interactions.respond(press, &answer).await?;
                return Ok(());
            }
        };
        let later = messages::replace_later();
        if let Err(error) = context.interactions.respond(press, &later).await {
            // Discord told the officer that the press failed, so nothing may happen.
            state::release(store, id).await?;
            return Err(error.into());
        }
        // Whether the role may have changed.
        let mut touched = false;
        let result = match decision {
            Decision::Yes => self.carry_out(&request, context, &mut touched).await,
            _ => Ok((
                Decision::No,
                match request.kind {
                    Kind::Help => "Denied",
                    Kind::Review => "Kept",
                },
            )),
        };
        let mut problem = None;
        let (saved, message) = match result {
            Ok((decision, outcome)) => {
                let text = format!("**{outcome}** by <@{officer}>.");
                let saved = state::finish(store, id, decision, now).await;
                (saved, messages::settled(&request, &text))
            }
            Err(error) => {
                let text = problem.insert(format!("Not done: {error}."));
                let message = messages::try_again(&request, text);
                (state::release(store, id).await, message)
            }
        };
        // A deletion takes the person out of this message, so no edit that names them may come after
        // it. If the bot cannot check that, the message stays as it is: it may still be needed.
        let _turn = self.edits.lock().await;
        let exists = state::exists(store, id).await?;
        let (message, result) = match saved {
            // The person's data was deleted meanwhile, so do not name them again.
            _ if !exists => {
                let message = messages::redacted(id, touched);
                context.interactions.edit(press, &message).await?;
                if let Some(shown) = &press.message {
                    state::redacted(store, shown.id).await?;
                }
                return Ok(());
            }
            Ok(true) => (message, Ok(())),
            // Another officer took it over and settled it.
            Ok(false) => return Ok(()),
            Err(error) => {
                let message = messages::not_saved(&request, officer, problem.as_deref(), touched);
                (message, Err(error))
            }
        };
        context.interactions.edit(press, &message).await?;
        result
    }

    /// Gives or takes the role, and sets `touched` if it may have changed. On an error, the request
    /// stays open.
    async fn carry_out(
        &self,
        request: &Request,
        context: &Context,
        touched: &mut bool,
    ) -> Result<(Decision, &'static str), Failure> {
        let (action, reason, done) = match request.kind {
            Kind::Help => (RoleAction::Add, "approved by an officer", "Approved"),
            Kind::Review => (RoleAction::Remove, "removed by an officer", "Removed"),
        };
        let change = RoleChange {
            member: request.person,
            role: request.role,
            action,
            reason,
        };
        if request.kind == Kind::Help && request.role != self.settings.member {
            return Ok((Decision::Closed, OTHER_ROLE));
        }
        // The list is read once a day, so they may have renewed since.
        if request.kind == Kind::Review && self.is_back(request, context).await? {
            return Ok((Decision::Closed, "They are on the list again. Closed"));
        }
        let id = request.id;
        let due = move |db: &Connection| state::is_claimed(db, id);
        match try_change(context, change, due, touched).await? {
            Outcome::Changed => Ok((Decision::Yes, done)),
            Outcome::Already => Ok((Decision::Yes, "Nothing left to change. Closed")),
            Outcome::NotDue => Ok((Decision::Closed, "Closed")),
            Outcome::Left => Ok((Decision::Closed, "They left the server. Closed")),
            Outcome::Practice => Err(Failure("practice mode is on")),
            Outcome::Screening => Err(Failure("they have not finished join screening")),
        }
    }
}
