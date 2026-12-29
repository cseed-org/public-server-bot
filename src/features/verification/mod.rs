//! Email verification: a direct message or a channel button, a code by email, the Member role.
//!
//! | Setting | What it is |
//! | --- | --- |
//! | `VERIFICATION_MEMBER_ROLE_ID` | The role that a verified person gets |
//! | `VERIFICATION_OFFICER_ROLE_ID` | Who may use `/verification-button` |
//! | `VERIFICATION_LOOKUP_URL` | The website's membership Worker, starting with `https://` |
//! | `VERIFICATION_LOOKUP_TOKEN_FILE` | The same value as its `DISCORD_BOT_LOOKUP_TOKEN` |
//! | `VERIFICATION_LINK_TOKEN_FILE` | Optional. The same value as its `DISCORD_BOT_LINK_TOKEN`. Without it, the website does not hear which accounts members have |
//! | `VERIFICATION_RESEND_KEY_FILE` | A Resend key that can only send |
//! | `VERIFICATION_EMAIL_FROM` | The sender, on a domain verified in Resend |
//! | `VERIFICATION_EMAIL_REPLY_TO` | Optional. Where answers to the email go |
//! | `VERIFICATION_CODE_KEY_FILE` | A random value for hashing codes |
//! | `VERIFICATION_ADDRESS_KEY_FILE` | Another random value, for hashing addresses |
//! | `VERIFICATION_MESSAGES_FILE` | Optional. Replaces `messages.txt` in this directory |
//! | `VERIFICATION_PRIVACY_URL` | Optional. The page that says what the bot stores |
//!
//! With none of them set, the feature is off. With only some set, the bot does not start.
//!
//! What a person sees must never depend on whether an address belongs to a member, until they
//! enter the code that was sent to it. So every answer is given before the lookup, and an unknown
//! address gets a code that nobody was sent. Failures of the lookup are shown, because it is asked
//! about every address. Failures of the email are not, because only members' addresses get that far.

mod address;
mod codes;
mod deliveries;
mod jobs;
mod journey;
mod keys;
mod links;
mod notices;
mod people;
mod questions;
mod resend;
#[cfg(test)]
mod tests;
mod texts;
mod ui;
mod website;

use super::{Context, Feature, Incoming, Registry, officer_command, parse_custom_id};
use crate::{
    Boxed,
    config::Reader,
    error::{Failure, SendError},
    outbound::{ANSWER_GONE, Outgoing},
};
use deliveries::Deliveries;
use keys::Keys;
use links::Links;
use people::Seen;
use resend::Resend;
use secrecy::{ExposeSecret as _, SecretString};
use std::sync::Arc;
use texts::Texts;
use twilight_model::{
    application::{
        command::Command,
        interaction::{Interaction, InteractionData},
    },
    gateway::Intents,
    http::interaction::InteractionResponse,
    id::{Id, marker::RoleMarker},
};
use ui::action;
use website::{Accounts, Website};

pub const NAME: &str = "verification";

const ANSWER_LIMIT: usize = 64 * 1024;

/// Discord counts time from its own start, in the top bits of an ID.
const DISCORD_START_MS: i64 = 1_420_070_400_000;

/// When Discord made this ID, in milliseconds since 1970.
const fn made_at_millis(id: u64) -> i64 {
    (id >> 22).cast_signed() + DISCORD_START_MS
}

pub const MIGRATIONS: &[&str] = &[
    include_str!("0001_verification.sql"),
    include_str!("0002_used_up.sql"),
    include_str!("0003_second_account_notices.sql"),
    include_str!("0004_questions.sql"),
];

/// The slash command that posts the channel message with the Verify button.
const BUTTON_COMMAND: &str = "verification-button";

const RESEND_URL: &str = "https://api.resend.com";

/// The least length of a key for hashing.
const KEY_LENGTH: usize = 32;

/// Where people can read what the bot stores.
const PRIVACY_URL: &str = "https://github.com/cseed-org/public-server-bot/blob/main/PRIVACY.md";

/// Its own secret, so that whoever has the one for lookups cannot change anything.
const LINK_TOKEN: &str = "VERIFICATION_LINK_TOKEN_FILE";

const SETTINGS: [&str; 12] = [
    "VERIFICATION_MEMBER_ROLE_ID",
    "VERIFICATION_OFFICER_ROLE_ID",
    "VERIFICATION_LOOKUP_URL",
    "VERIFICATION_LOOKUP_TOKEN_FILE",
    LINK_TOKEN,
    "VERIFICATION_RESEND_KEY_FILE",
    "VERIFICATION_EMAIL_FROM",
    "VERIFICATION_EMAIL_REPLY_TO",
    "VERIFICATION_CODE_KEY_FILE",
    "VERIFICATION_ADDRESS_KEY_FILE",
    "VERIFICATION_MESSAGES_FILE",
    "VERIFICATION_PRIVACY_URL",
];

type Role = Id<RoleMarker>;

/// Whether every message that needs the link can show it as one.
fn is_page(url: &str) -> bool {
    let host = url.strip_prefix("https://");
    host.is_some_and(|rest| rest.contains('.') && !rest.starts_with('.'))
        && !url.contains(|c: char| c.is_whitespace() || matches!(c, '<' | '>'))
}

struct Settings {
    member_role: Role,
    officer_role: Role,
    keys: Keys,
    texts: Texts,
    deliveries: Deliveries,
    /// `None` if the website is not told about members' accounts.
    links: Option<Links>,
}

#[derive(Clone)]
struct Verification(Arc<Settings>);

/// The first response. If it fails, the log shows whether the bot was slow: Discord waits 3
/// seconds from when it made the interaction.
async fn respond_first(
    from: &Interaction,
    response: &InteractionResponse,
    arrived: i64,
    context: &Context,
) -> Result<(), SendError> {
    let made = made_at_millis(from.id.get());
    let sent = context.clock.now_millis();
    let answered = context.interactions.respond(from, response).await;
    answered.inspect_err(|error| {
        tracing::warn!(
            age_at_handler_ms = arrived - made,
            age_at_send_ms = sent - made,
            age_at_failure_ms = context.clock.now_millis() - made,
            "the first response to a button or form failed: {error}"
        );
    })
}

pub fn register(reader: &mut Reader<'_>, registry: &mut Registry) {
    if SETTINGS.iter().all(|name| reader.text(name).is_none()) {
        return;
    }
    let member_role = reader.id("VERIFICATION_MEMBER_ROLE_ID");
    let officer_role = reader.id("VERIFICATION_OFFICER_ROLE_ID");
    let keys = keys(reader);
    let messages = reader.text("VERIFICATION_MESSAGES_FILE");
    let privacy_url = reader.text("VERIFICATION_PRIVACY_URL");
    let privacy_url = privacy_url.as_deref().unwrap_or(PRIVACY_URL);
    if !is_page(privacy_url) {
        reader.problem(
            "VERIFICATION_PRIVACY_URL",
            "must be the address of a page, with https://",
        );
    }
    let texts = Texts::load(messages.as_deref(), privacy_url)
        .map_err(|problem| reader.problem("VERIFICATION_MESSAGES_FILE", problem));
    services(reader, registry);
    let links = registry.account_list.as_ref().map(|_| Links::default());
    if let (Some(member_role), Some(officer_role), Some(keys), Ok(texts)) =
        (member_role, officer_role, keys, texts)
    {
        registry
            .features
            .push(Arc::new(Verification(Arc::new(Settings {
                member_role,
                officer_role,
                keys,
                texts,
                deliveries: Deliveries::default(),
                links,
            }))));
    }
}

fn keys(reader: &mut Reader<'_>) -> Option<Keys> {
    let mut key = |name| {
        let key: SecretString = reader.secret(name)?;
        if key.expose_secret().len() < KEY_LENGTH {
            reader.problem(
                name,
                "names a file whose value is shorter than 32 characters",
            );
        }
        Some(key)
    };
    let codes = key("VERIFICATION_CODE_KEY_FILE");
    let addresses = key("VERIFICATION_ADDRESS_KEY_FILE");
    let (codes, addresses) = (codes?, addresses?);
    if codes.expose_secret() == addresses.expose_secret() {
        reader.problem(
            "VERIFICATION_ADDRESS_KEY_FILE",
            "must not hold the same value as VERIFICATION_CODE_KEY_FILE",
        );
    }
    Some(Keys::new(&codes, &addresses))
}

/// Sets up the website and Resend.
fn services(reader: &mut Reader<'_>, registry: &mut Registry) {
    let url = reader.text("VERIFICATION_LOOKUP_URL");
    let from = reader.text("VERIFICATION_EMAIL_FROM");
    let reply_to = reader.text("VERIFICATION_EMAIL_REPLY_TO");
    let token = reader.secret("VERIFICATION_LOOKUP_TOKEN_FILE");
    let link_token = reader.text(LINK_TOKEN);
    let link_token = link_token.and_then(|_| reader.secret(LINK_TOKEN));
    let key = reader.secret("VERIFICATION_RESEND_KEY_FILE");
    if !url.as_ref().is_some_and(|url| url.starts_with("https://")) {
        reader.problem("VERIFICATION_LOOKUP_URL", "must start with https://");
    }
    if !from.as_ref().is_some_and(|from| from.contains('@')) {
        reader.problem("VERIFICATION_EMAIL_FROM", "must be an email address");
    }
    let client = match registry.services.client() {
        Ok(client) => client,
        Err(Failure(problem)) => {
            reader.problem("VERIFICATION_LOOKUP_URL", problem);
            return;
        }
    };
    if let Some(url) = url {
        let base = registry.services.url(url.trim_end_matches('/'));
        if let Some(token) = link_token {
            let accounts = Accounts::new(client.clone(), base.clone(), token);
            registry.account_list = Some(Arc::new(accounts));
        }
        if let Some(token) = token {
            registry.member_lookup = Some(Arc::new(Website::new(client.clone(), base, token)));
        }
    }
    if let (Some(from), Some(key)) = (from, key) {
        let resend = Resend::new(
            client,
            registry.services.url(RESEND_URL),
            key,
            from,
            reply_to,
        );
        registry.mail = Some(Arc::new(resend));
    }
}

impl Feature for Verification {
    fn name(&self) -> &'static str {
        NAME
    }

    /// Joins, and the end of join screening.
    fn intents(&self) -> Intents {
        Intents::GUILD_MEMBERS
    }

    fn commands(&self) -> Vec<Command> {
        let description = "Post the message with the Verify button in this channel";
        vec![officer_command(BUTTON_COMMAND, description, Vec::new())]
    }

    fn handle<'a>(
        &'a self,
        incoming: Incoming,
        context: &'a Context,
    ) -> Boxed<'a, Result<(), Failure>> {
        Box::pin(async move {
            match incoming {
                Incoming::Interaction(interaction) => self.interaction(&interaction, context).await,
                Incoming::MemberJoined(joined) => self.note(&joined.member, true, context).await,
                Incoming::MemberUpdated(updated) => {
                    let has_role = updated.roles.contains(&self.0.member_role);
                    if updated.pending && !has_role {
                        return Ok(());
                    }
                    self.updated(updated.user.id, has_role, context).await
                }
                Incoming::MemberLeft(member) => {
                    let id = member.user.id;
                    let left = context.store.call(move |db| codes::left(db, id));
                    Ok(left.await?)
                }
                Incoming::Mention(_) => Ok(()),
            }
        })
    }

    fn tasks(&self, context: &Context) -> Vec<Boxed<'static, ()>> {
        let (feature, context) = (self.clone(), context.clone());
        vec![
            Box::pin(self.clone().deliver_all(context.clone())),
            Box::pin(async move { feature.run_jobs(&context).await }),
        ]
    }

    fn finish(&self, context: &Context) -> Boxed<'static, ()> {
        Box::pin(self.clone().finish_deliveries(context.clone()))
    }
}

impl Verification {
    async fn note(
        &self,
        member: &twilight_model::guild::Member,
        joined: bool,
        context: &Context,
    ) -> Result<(), Failure> {
        let seen = Seen::new(member, self.0.member_role);
        let now = context.clock.now();
        let noted = context
            .store
            .call(move |db| people::note(db, &[seen], joined, now));
        Ok(noted.await?)
    }

    /// Someone finished join screening or has the Member role. Most updates are about people who
    /// were contacted long ago, so look that up before asking Discord for the whole member.
    async fn updated(
        &self,
        who: codes::Person,
        has_role: bool,
        context: &Context,
    ) -> Result<(), Failure> {
        let now = context.clock.now();
        let waiting = context.store.call(move |db| {
            if has_role {
                questions::has_role(db, who)?;
            }
            people::role_soon(db, who, now)?;
            people::is_waiting(db, who)
        });
        if !waiting.await? {
            return Ok(());
        }
        match context.members.fetch(who).await? {
            Some(member) => self.note(&member, false, context).await,
            None => Ok(()),
        }
    }

    async fn interaction(&self, from: &Interaction, context: &Context) -> Result<(), Failure> {
        let arrived = context.clock.now_millis();
        if let Some(InteractionData::ApplicationCommand(command)) = &from.data {
            return if command.name == BUTTON_COMMAND {
                let work = self.post_button(from, context);
                self.answer(from, arrived, context, work).await
            } else {
                Ok(())
            };
        }
        let Some(who) = from.author_id() else {
            return Err(Failure("an interaction does not say who it is from"));
        };
        // Reading `data` again keeps a form's answer from being taken for a button, or the other
        // way round.
        let is_form = matches!(from.data, Some(InteractionData::ModalSubmit(_)));
        let action = parse_custom_id(from).map(|(_, action)| action);
        match (is_form, action.unwrap_or_default()) {
            (false, action::START) => self.open(from, arrived, context, ui::email_form()).await,
            (false, action::ENTER) => self.open(from, arrived, context, ui::code_form()).await,
            (true, action::EMAIL_FORM) => self.email_sent(from, who, arrived, context).await,
            (true, action::CODE_FORM) => self.code_sent(from, who, arrived, context).await,
            (false, action::REMIND) => {
                let work = self.remind(who, context);
                self.answer(from, arrived, context, work).await
            }
            (false, action::DECLINE) => {
                let work = self.decline(who, context);
                self.answer(from, arrived, context, work).await
            }
            (false, action::NICKNAME) => {
                let work = self.nickname(who, context);
                self.answer(from, arrived, context, work).await
            }
            _ => Err(Failure("a button or form of verification is unknown")),
        }
    }

    /// A form has to be the first response, so nothing may come before it.
    async fn open(
        &self,
        from: &Interaction,
        arrived: i64,
        context: &Context,
        form: InteractionResponse,
    ) -> Result<(), Failure> {
        Ok(respond_first(from, &form, arrived, context).await?)
    }

    /// Tells Discord to wait, does the work, then shows its result. If the work fails, the person
    /// is told so instead of being left waiting.
    async fn answer(
        &self,
        from: &Interaction,
        arrived: i64,
        context: &Context,
        work: impl Future<Output = Result<Outgoing, Failure>>,
    ) -> Result<(), Failure> {
        respond_first(from, &ui::thinking(from), arrived, context).await?;
        let (message, result) = match work.await {
            Ok(message) => (message, Ok(())),
            Err(failure) => (self.trouble(), Err(failure)),
        };
        let shown = self.show(from, &message, context).await;
        // The work's failure says more than the one to show it.
        result.and(shown.map_err(Failure::from))
    }

    /// Changes the first response. It is no error if the person dismissed it meanwhile.
    async fn show(
        &self,
        from: &Interaction,
        message: &Outgoing,
        context: &Context,
    ) -> Result<(), SendError> {
        match context.interactions.edit(from, message).await {
            Err(ANSWER_GONE) => {
                tracing::info!("an answer was not shown: {ANSWER_GONE}");
                Ok(())
            }
            shown => shown.inspect_err(|error| {
                tracing::warn!("showing the result of a button or form failed: {error}");
            }),
        }
    }

    fn trouble(&self) -> Outgoing {
        ui::message(&self.0.texts.trouble, &[ui::TRY_AGAIN])
    }
}
