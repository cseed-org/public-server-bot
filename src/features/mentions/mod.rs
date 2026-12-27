//! Answers direct @mentions with text that officers wrote, from `knowledge/cseed.md`.
//!
//! There is no AI and no outside service. Nothing that members write is stored, logged or
//! repeated: it only decides which of the officers' answers is sent. `docs/mentions.md` explains
//! the settings and how officers approve an answer.

mod closest;
pub mod knowledge;
mod limits;
mod safety;
mod words;

pub use limits::{ALL_PER_DAY, HELP_PER_HOUR, PER_DAY, PER_HOUR, PRESSES_PER_HOUR};
pub use safety::may_need_help;

use super::{Context, Feature, Incoming, Mention, Registry, custom_id, parse_custom_id};
use crate::{Boxed, config::Reader, error::Failure, outbound::Outgoing};
use knowledge::{Entry, Knowledge, Lookup};
use limits::{Claim, Help};
use std::{collections::BTreeSet, sync::Arc, time::Duration};
use twilight_model::{
    application::interaction::Interaction,
    channel::message::{
        Component, MessageFlags,
        component::{ActionRow, Button, ButtonStyle},
    },
    gateway::Intents,
    http::interaction::{InteractionResponse, InteractionResponseData, InteractionResponseType},
    id::{Id, marker::ChannelMarker},
};

pub const NAME: &str = "mentions";

pub const MIGRATIONS: &[&str] = &[
    include_str!("0001_questions.sql"),
    include_str!("0002_presses.sql"),
];

/// The officers' answers, built into the program so that every change to them is reviewed.
pub const ANSWERS: &str = include_str!("../../../knowledge/cseed.md");

const CHANNELS: &str = "MENTIONS_CHANNEL_IDS";
const READ_EARLIER: &str = "MENTIONS_READ_EARLIER";

/// Starts the action of a button. The entry's ID follows.
const SHOW: &str = "show-";

/// Earlier messages count only if they are this new, in seconds.
const RECENT: i64 = 10 * 60;
const CLEANUP: Duration = Duration::from_secs(60 * 60);

/// Without `MENTIONS_CHANNEL_IDS`, the bot answers nowhere and does not ask for messages.
pub fn register(reader: &mut Reader<'_>, registry: &mut Registry) {
    register_with(ANSWERS, reader, registry);
}

fn register_with(answers: &str, reader: &mut Reader<'_>, registry: &mut Registry) {
    let read_earlier = match reader.text(READ_EARLIER).as_deref() {
        None | Some("false") => false,
        Some("true") => true,
        Some(_) => {
            reader.problem(READ_EARLIER, "must be true or false");
            false
        }
    };
    let knowledge = Knowledge::parse(answers)
        .map_err(|mistake| {
            // The file is public, and the bot stops after showing this.
            reader.problem("knowledge/cseed.md", mistake.to_string().leak());
        })
        .ok();
    let Some(channels) = reader.text(CHANNELS) else {
        return;
    };
    let ids = channels.split(',').map(|id| id.trim().parse().ok());
    let Some(channels) = ids.map(|id| id.and_then(Id::new_checked)).collect() else {
        reader.problem(CHANNELS, "must be Discord IDs, with commas between them");
        return;
    };
    let Some(knowledge) = knowledge else { return };
    if !(knowledge.no_answer.approved && knowledge.too_many.approved) {
        reader.problem(
            CHANNELS,
            "can be set only after officers approve \"No clear answer\" and \
             \"Too many questions\", as they are now, in knowledge/cseed.md",
        );
        return;
    }
    let mentions = Mentions::new(channels, read_earlier, knowledge);
    registry.features.push(Arc::new(mentions));
}

#[derive(Debug)]
pub struct Mentions {
    /// The only channels where the bot answers.
    pub channels: BTreeSet<Id<ChannelMarker>>,
    /// Off until the privacy check on a test server has passed.
    pub read_earlier: bool,
    pub knowledge: Knowledge,
    help: Help,
}

/// A button that shows this entry's answer to whoever presses it.
fn button(entry: &Entry) -> Component {
    Component::Button(Button {
        id: None,
        custom_id: Some(custom_id(NAME, &format!("{SHOW}{}", entry.id()))),
        disabled: false,
        emoji: None,
        label: Some(entry.question.clone()),
        style: ButtonStyle::Secondary,
        url: None,
        sku_id: None,
    })
}

fn message(text: &Entry, offers: &[&Entry]) -> Outgoing {
    let row = ActionRow {
        id: None,
        components: offers.iter().map(|entry| button(entry)).collect(),
    };
    let rows = (!offers.is_empty()).then_some(Component::ActionRow(row));
    Outgoing {
        text: text.answer.clone(),
        components: rows.into_iter().collect(),
    }
}

impl Mentions {
    #[must_use]
    pub fn new(
        channels: BTreeSet<Id<ChannelMarker>>,
        read_earlier: bool,
        knowledge: Knowledge,
    ) -> Self {
        Self {
            channels,
            read_earlier,
            knowledge,
            help: Help::default(),
        }
    }

    async fn answer(&self, mention: &Mention, context: &Context) -> Result<(), Failure> {
        if !self.channels.contains(&mention.channel) {
            return Ok(());
        }
        let now = context.clock.now();
        let claim = limits::claim(&context.store, mention, now).await?;
        // The limits never keep someone from being pointed to help.
        let help = || {
            may_need_help(&mention.text)
                && self.help.claim(mention.author, mention.message.cast(), now)
        };
        let reply = match claim {
            Claim::Answer => self.choose(mention, context).await,
            Claim::Refuse | Claim::Ignore if help() => self.choose(mention, context).await,
            Claim::Refuse => message(&self.knowledge.too_many, &[]),
            Claim::Ignore | Claim::Repeated => return Ok(()),
        };
        let (channel, reply_to) = (mention.channel, Some(mention.message));
        let sent = context.outbound.post(channel, reply_to, &reply).await?;
        tracing::info!(?sent, "answered a mention");
        Ok(())
    }

    /// Picks one of the officers' texts. The logs give its line in the file, and nothing about
    /// who asked or what they wrote.
    async fn choose(&self, mention: &Mention, context: &Context) -> Outgoing {
        let mut found = self.knowledge.look_up(&mention.text);
        if matches!(found, Lookup::NeedsTopic) && self.read_earlier && !may_need_help(&mention.text)
        {
            let history = context.history.before(mention.channel, mention.message);
            match history.await {
                Ok(earlier) => {
                    let since = context.clock.now() - RECENT;
                    let recent = earlier
                        .into_iter()
                        .take_while(|message| message.at >= since);
                    let recent: Vec<_> = recent.map(|message| message.text).collect();
                    found = self.knowledge.look_up_after(&mention.text, &recent);
                }
                Err(error) => tracing::warn!("earlier messages could not be read: {error}"),
            }
        }
        let Lookup::Clear(entry) = found else {
            tracing::info!("no answer is clear");
            return self.offer(&mention.text);
        };
        let line = entry.line;
        if !entry.approved {
            tracing::info!(line, "the answer is still a draft");
            return message(&self.knowledge.no_answer, &[]);
        }
        tracing::info!(line, "found an answer");
        message(entry, &[])
    }

    /// The closest questions as buttons, or only the way to help for someone who may need it.
    fn offer(&self, question: &str) -> Outgoing {
        let knowledge = &self.knowledge;
        let offers = knowledge.offers(question);
        let help = may_need_help(question);
        let text = if help {
            &knowledge.help_reply
        } else {
            &knowledge.closest_reply
        };
        match (offers.is_empty(), text.approved) {
            (false, true) => message(text, &offers),
            // Help must not wait for the approval of the nicer text.
            (false, false) if help => message(&knowledge.no_answer, &offers),
            _ => message(&knowledge.no_answer, &[]),
        }
    }

    /// Answers a button press, visibly only to the person who pressed.
    async fn show(&self, press: &Interaction, context: &Context) -> Result<(), Failure> {
        let action = parse_custom_id(press).map(|(_, action)| action);
        let Some(id) = action.and_then(|action| action.strip_prefix(SHOW)) else {
            return Ok(());
        };
        let person = press.author_id().ok_or(Failure("nobody pressed it"))?;
        // Gone, or no longer approved: ask an officer.
        let entry = self.knowledge.by_id(id);
        let now = context.clock.now();
        let claim = limits::claim_press(&context.store, press.id, person, now).await?;
        let help =
            || entry.is_some_and(Entry::is_safety) && self.help.claim(person, press.id.cast(), now);
        let text = match claim {
            Claim::Answer => entry.unwrap_or(&self.knowledge.no_answer),
            Claim::Refuse | Claim::Ignore if help() => entry.unwrap_or(&self.knowledge.no_answer),
            Claim::Refuse => &self.knowledge.too_many,
            Claim::Ignore | Claim::Repeated => return Ok(()),
        };
        let response = InteractionResponse {
            kind: InteractionResponseType::ChannelMessageWithSource,
            data: Some(InteractionResponseData {
                content: Some(text.answer.clone()),
                flags: Some(MessageFlags::EPHEMERAL),
                ..InteractionResponseData::default()
            }),
        };
        context.interactions.respond(press, &response).await?;
        tracing::info!("answered a button press");
        Ok(())
    }
}

impl Feature for Mentions {
    fn name(&self) -> &'static str {
        NAME
    }

    /// Discord includes the text of a message that mentions the bot, so this is enough.
    fn intents(&self) -> Intents {
        Intents::GUILD_MESSAGES
    }

    fn handle<'a>(
        &'a self,
        incoming: Incoming,
        context: &'a Context,
    ) -> Boxed<'a, Result<(), Failure>> {
        Box::pin(async move {
            match incoming {
                Incoming::Mention(mention) => self.answer(&mention, context).await,
                Incoming::Interaction(press) => self.show(&press, context).await,
                _ => Ok(()),
            }
        })
    }

    fn tasks(&self, context: &Context) -> Vec<Boxed<'static, ()>> {
        let entries = &self.knowledge.entries;
        let approved = entries.iter().filter(|entry| entry.approved).count();
        let drafts = entries.len() - approved;
        tracing::info!(approved, drafts, "answers for mentions are ready");
        for (line, _) in self.knowledge.stale() {
            tracing::warn!(
                line,
                "this approval is for another text; it counts as a draft"
            );
        }
        let (store, clock) = (context.store.clone(), context.clock.clone());
        vec![Box::pin(async move {
            loop {
                if let Err(error) = limits::forget(&store, clock.now()).await {
                    tracing::error!("old questions could not be deleted: {error}");
                }
                tokio::time::sleep(CLEANUP).await;
            }
        })]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWERS_HERE: &str = "\
## No clear answer
Status: approved
Answer:
Ask an officer.

## Too many questions
Status: approved
Answer:
Later.

## Closest questions
Status: draft
Answer:
One of these?

## Someone may need help
Status: draft
Answer:
Help is here.

## What is alpha?
Status: approved
Answer:
Alpha.
";

    fn approved() -> String {
        knowledge::approve(ANSWERS_HERE)
    }

    /// Returns the problems, and the intents of the registered feature.
    fn register(answers: &str, settings: &[(&str, &str)]) -> (String, Option<Intents>) {
        let get = |name: &str| {
            let setting = settings.iter().find(|(known, _)| *known == name);
            setting.map(|(_, value)| (*value).to_owned())
        };
        let mut reader = Reader::new(&get);
        let mut registry = Registry::default();
        register_with(answers, &mut reader, &mut registry);
        let intents = registry.features.first().map(|feature| feature.intents());
        (reader.finish().to_string(), intents)
    }

    #[test]
    fn it_is_off_until_channels_are_set() {
        let none = "invalid settings:";
        assert_eq!(register(&approved(), &[]), (none.into(), None));
        assert_eq!(
            register(
                &approved(),
                &[(CHANNELS, "300, 301"), (READ_EARLIER, "true")]
            ),
            (none.into(), Some(Intents::GUILD_MESSAGES))
        );
    }

    #[test]
    fn bad_settings_and_a_bad_file_are_reported() {
        let approved = approved();
        for (answers, settings, expected) in [
            (
                approved.as_str(),
                vec![(CHANNELS, "300,x")],
                "MENTIONS_CHANNEL_IDS must be",
            ),
            (
                approved.as_str(),
                vec![(CHANNELS, "0")],
                "MENTIONS_CHANNEL_IDS must be",
            ),
            (
                approved.as_str(),
                vec![(READ_EARLIER, "yes")],
                "MENTIONS_READ_EARLIER must",
            ),
            ("## A\nx", vec![], "knowledge/cseed.md line 2: "),
        ] {
            let (problems, intents) = register(answers, &settings);
            assert!(problems.contains(expected), "{problems}");
            assert_eq!(intents, None);
        }
    }

    /// Nothing looks at the status of these two when they are sent, so this is what keeps an
    /// unapproved one from being sent.
    #[test]
    fn both_fixed_replies_must_be_approved() {
        let approved = approved();
        for heading in ["No clear answer", "Too many questions"] {
            let (before, after) = approved.split_once(heading).unwrap();
            let (_, rest) = after.split_once("Answer:").unwrap();
            let draft = format!("{before}{heading}\nStatus: draft\nAnswer:{rest}");
            let changed = format!(
                "{before}{heading}{}",
                after.replacen("Answer:\n", "Answer:\nNo. ", 1)
            );
            for answers in [draft, changed] {
                let (problems, intents) = register(&answers, &[(CHANNELS, "300")]);
                assert!(
                    problems.contains("officers approve"),
                    "{heading}: {problems}"
                );
                assert_eq!(intents, None);
                assert_eq!(register(&answers, &[]).0, "invalid settings:");
            }
        }
    }

    /// If this fails after a change to the file, an officer must read the entry again.
    #[test]
    fn the_shipped_answers_are_valid_and_approvals_fit_their_text() {
        let knowledge = match Knowledge::parse(ANSWERS) {
            Ok(knowledge) => knowledge,
            Err(mistake) => panic!("knowledge/cseed.md {mistake}"),
        };
        let stale = knowledge.stale();
        let stale: String = stale
            .map(|(line, status)| format!("line {line}: {status}\n"))
            .collect();
        assert!(
            stale.is_empty(),
            "knowledge/cseed.md approves something other than these entries say now. Read each \
             one, then replace its status with this line:\n{stale}"
        );
    }
}
