//! Answers direct @mentions with text that officers wrote, from `knowledge/cseed.md`.
//!
//! There is no AI and no outside service. Nothing that members write is stored, logged or
//! repeated: it only decides which of the officers' answers is sent. `docs/mentions.md` explains
//! the settings and how officers approve an answer.

pub mod knowledge;
mod limits;
mod words;

pub use limits::{ALL_PER_DAY, PER_DAY, PER_HOUR};

use super::{Context, Feature, Incoming, Mention, Registry};
use crate::{Boxed, config::Reader, error::Failure, outbound::Outgoing};
use knowledge::{Entry, Knowledge, Lookup};
use limits::Claim;
use std::{collections::BTreeSet, sync::Arc, time::Duration};
use twilight_model::{
    gateway::Intents,
    id::{Id, marker::ChannelMarker},
};

pub const NAME: &str = "mentions";

pub const MIGRATIONS: &[&str] = &[include_str!("0001_questions.sql")];

/// The officers' answers, built into the program so that every change to them is reviewed.
pub const ANSWERS: &str = include_str!("../../../knowledge/cseed.md");

const CHANNELS: &str = "MENTIONS_CHANNEL_IDS";
const READ_EARLIER: &str = "MENTIONS_READ_EARLIER";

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
    registry.features.push(Arc::new(Mentions {
        channels,
        read_earlier,
        knowledge,
    }));
}

#[derive(Debug)]
pub struct Mentions {
    /// The only channels where the bot answers.
    pub channels: BTreeSet<Id<ChannelMarker>>,
    /// Off until the privacy check on a test server has passed.
    pub read_earlier: bool,
    pub knowledge: Knowledge,
}

impl Mentions {
    async fn answer(&self, mention: &Mention, context: &Context) -> Result<(), Failure> {
        if !self.channels.contains(&mention.channel) {
            return Ok(());
        }
        let reply = match limits::claim(&context.store, mention, context.clock.now()).await? {
            Claim::Ignore => return Ok(()),
            Claim::Refuse => &self.knowledge.too_many,
            Claim::Answer => self.choose(mention, context).await,
        };
        let reply = Outgoing {
            text: reply.answer.clone(),
            components: Vec::new(),
        };
        let (channel, reply_to) = (mention.channel, Some(mention.message));
        let sent = context.outbound.post(channel, reply_to, &reply).await?;
        tracing::info!(?sent, "answered a mention");
        Ok(())
    }

    /// Picks one of the officers' texts. The logs give its line in the file, and nothing about
    /// who asked or what they wrote.
    async fn choose(&self, mention: &Mention, context: &Context) -> &Entry {
        let mut found = self.knowledge.look_up(&mention.text);
        if matches!(found, Lookup::NeedsTopic) && self.read_earlier {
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
            return &self.knowledge.no_answer;
        };
        let line = entry.line;
        if !entry.approved {
            tracing::info!(line, "the answer is still a draft");
            return &self.knowledge.no_answer;
        }
        tracing::info!(line, "found an answer");
        entry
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
