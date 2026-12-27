//! What people press and type: asking for help, and everything officers decide.

use super::{
    Roles, messages,
    review::{self, Outcome, change_role},
    state::{self, Decision, Filed, Kind, Request},
};
use crate::{
    error::Failure,
    features::{Context, parse_custom_id},
    outbound::{Outgoing, RoleAction, RoleChange},
};
use twilight_model::{
    application::interaction::{
        Interaction, InteractionData, application_command::CommandOptionValue,
    },
    http::interaction::InteractionResponse,
    id::{Id, marker::UserMarker},
};

pub const SUMMARY: &str = "roles-summary";
pub const FORGET: &str = "roles-forget";

const DAY: i64 = 24 * 60 * 60;

/// A button's action, read from its `custom_id`. Treat it as something a stranger wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Help(&'static str),
    Decide(i64, Decision),
    /// The setting that a shorter list belongs to, and its length.
    Accept(&'static str, i64),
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
                let (list, size) = value.split_once(':')?;
                let list = [
                    review::MEMBERS_TOTAL,
                    review::MEMBERS_LINKED,
                    review::LAUNCHPAD_TOTAL,
                ]
                .into_iter()
                .find(|known| *known == list)?;
                Self::Accept(list, size.parse().ok().filter(|size| *size > 0)?)
            }
            "forget" => Self::Forget(value.parse().ok()?),
            _ => return None,
        })
    }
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
            Some(Action::Accept(list, size)) => {
                let checked = if list == review::LAUNCHPAD_TOTAL {
                    review::LAUNCHPAD_CHECKED
                } else {
                    review::MEMBERS_CHECKED
                };
                // A check that never ran is due at once.
                state::set_numbers(&context.store, vec![(list, size), (checked, 0)]).await?;
                let text = format!("<@{who}> confirmed the shorter list. The bot checks it again.");
                reply(messages::replace(&text)).await?;
            }
            Some(Action::Forget(person)) => {
                let forgotten = state::forget(&context.store, person).await?;
                let text = messages::forgotten(person, forgotten);
                reply(messages::replace(&text)).await?;
                self.take_out_of_messages(press, text, context).await?;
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
            text.push_str(&messages::delete_by_hand(
                context.guild,
                self.settings.channel,
                &by_hand,
            ));
        }
        if left > by_hand.len() {
            text.push_str("\n\nSome messages here still name them. The bot keeps trying.");
        }
        context
            .interactions
            .edit(press, &messages::text(text))
            .await?;
        for message in by_hand {
            state::redacted(store, message).await?;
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
            return Err(Failure("a button of the roles feature is not known"));
        };
        let message = match command.name.as_str() {
            SUMMARY => {
                let since = context.clock.now() - DAY;
                let counts = state::counts(&context.store, since).await?;
                messages::summary(&counts, &self.alerts.lock().await.failing())
            }
            FORGET => {
                let person = command
                    .options
                    .iter()
                    .find_map(|option| match option.value {
                        CommandOptionValue::User(person) => Some(person),
                        _ => None,
                    });
                messages::confirm_forget(person.ok_or(Failure("a command came without a person"))?)
            }
            _ => return Err(Failure("a command of the roles feature is not known")),
        };
        let response = messages::private(message);
        context.interactions.respond(press, &response).await?;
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
        let Some(request) = state::claim(store, id, officer, now).await? else {
            let answer =
                messages::private_text("Another officer already handled this, or it was closed.");
            context.interactions.respond(press, &answer).await?;
            return Ok(());
        };
        let later = messages::replace_later();
        if let Err(error) = context.interactions.respond(press, &later).await {
            // Discord told the officer that the press failed, so nothing may happen.
            state::release(store, id).await?;
            return Err(error.into());
        }
        let result = match decision {
            Decision::Yes => self.carry_out(&request, context).await,
            _ => Ok((
                Decision::No,
                match request.kind {
                    Kind::Help => "Denied",
                    Kind::Review => "Kept",
                },
            )),
        };
        let message = match result {
            Ok((decision, outcome)) => {
                let text = format!("**{outcome}** by <@{officer}>.");
                let finished = state::finish(store, id, decision, now).await?;
                finished.then(|| messages::settled(&request, &text))
            }
            Err(problem) => {
                let released = state::release(store, id).await?;
                released.then(|| messages::try_again(&request, &format!("Not done: {problem}.")))
            }
        };
        // The person's data was deleted meanwhile, so the message must not name them again.
        let message = message.unwrap_or_else(|| messages::redacted(id));
        context.interactions.edit(press, &message).await?;
        Ok(())
    }

    /// Gives or takes the role. On an error, the request stays open.
    async fn carry_out(
        &self,
        request: &Request,
        context: &Context,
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
        match change_role(context, change).await? {
            Outcome::Changed => Ok((Decision::Yes, done)),
            Outcome::Already => Ok((Decision::Yes, "Nothing left to change. Closed")),
            Outcome::Left => Ok((Decision::Closed, "They left the server. Closed")),
            Outcome::Practice => Err(Failure("practice mode is on")),
            Outcome::Screening => Err(Failure("they have not finished join screening")),
        }
    }
}
