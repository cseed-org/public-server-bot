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

use super::{
    Context, Feature, Incoming, Mention, Registry, ThreadAlert, custom_id, parse_custom_id,
};
use crate::{
    Boxed,
    config::Reader,
    error::{Failure, SendError},
    outbound::{MESSAGE_GONE, Outgoing},
    store::StoreError,
};
use knowledge::{Entry, Knowledge, Lookup};
use limits::{Claim, Help};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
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

/// The only log line about a mention or a press, whatever came of it. Any difference would say
/// something about a person.
const HANDLED: &str = "handled a mention";
const HANDLED_PRESS: &str = "handled a button press";

/// Earlier messages count only if they are this new, in seconds.
const RECENT: i64 = 10 * 60;
/// How often to delete old rows and check the channels.
const HOURLY: Duration = Duration::from_secs(60 * 60);
/// How long to wait before each new try, when Discord's answer was lost.
const PAUSES: [Duration; 2] = [Duration::from_millis(500), Duration::from_secs(1)];
/// More threads than are used in months. It only keeps the memory small.
const MOST_KNOWN: usize = 10_000;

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
    let needed = [
        &knowledge.no_answer,
        &knowledge.too_many,
        &knowledge.closest_reply,
        &knowledge.help_reply,
        &knowledge.thread_name,
    ];
    // Without the texts about help, the bot would have nothing for someone who may be at risk.
    if !needed.iter().all(|entry| entry.approved) || knowledge.safety().is_none() {
        reader.problem(
            CHANNELS,
            "can be set only after officers approve \"No clear answer\", \"Too many questions\", \
             \"Closest questions\", \"Thread name\", \"Someone may need help\" and \"I don't feel \
             safe\", as they are now, in knowledge/cseed.md",
        );
        return;
    }
    let mut mentions = Mentions::new(channels, read_earlier, knowledge);
    if let Some(alert) = &registry.thread_alert {
        mentions = mentions.with_alert(alert.clone());
    }
    registry.features.push(Arc::new(mentions));
}

type Parents = BTreeMap<Id<ChannelMarker>, Option<Id<ChannelMarker>>>;

/// What the bot knows about answering in threads.
#[derive(Clone, Default)]
struct Threads {
    alert: Option<ThreadAlert>,
    /// The last thread could not be opened, for a reason that the check of a channel does not see.
    blocked: Arc<AtomicBool>,
    /// The parent of each thread where someone mentioned the bot, and `None` for each other
    /// channel. Neither ever changes.
    parents: Arc<Mutex<Parents>>,
}

impl Threads {
    /// Tells officers. An answer that was only lost is not worth it.
    fn report(&self, result: &Result<(), SendError>) {
        if let Some(alert) = &self.alert
            && !matches!(result, Err(SendError::Temporary(_)))
        {
            alert(result);
        }
    }

    /// Checks what the bot may do in each channel, at the start and every hour.
    async fn check(&self, channels: &BTreeSet<Id<ChannelMarker>>, context: &Context) {
        let mut all = Ok(());
        for channel in channels {
            if let Err(error) = context.outbound.check_channel(*channel).await {
                tracing::warn!(%channel, "answers in threads: {error}");
                if all.is_ok() {
                    all = Err(error);
                }
            }
        }
        if all.is_err() || !self.blocked.load(Ordering::Relaxed) {
            self.report(&all);
        }
    }

    /// The channel that decides whether the bot answers here: this one, or a thread's parent.
    /// `None` if that is not known.
    async fn parent(
        &self,
        channel: Id<ChannelMarker>,
        context: &Context,
    ) -> Option<Id<ChannelMarker>> {
        let known = || self.parents.lock().unwrap_or_else(PoisonError::into_inner);
        let found = known().get(&channel).copied();
        if let Some(parent) = found {
            return parent;
        }
        match insist(|| context.history.thread_parent(channel)).await {
            Ok(parent) => {
                let mut known = known();
                if known.len() >= MOST_KNOWN {
                    known.clear();
                }
                known.insert(channel, parent);
                parent
            }
            Err(error) => {
                tracing::warn!("a mention got no answer: its channel is unknown: {error}");
                None
            }
        }
    }
}

/// Tries again when Discord's answer was lost. Use it only for what cannot happen twice.
async fn insist<T, Attempt>(attempt: impl Fn() -> Attempt) -> Result<T, SendError>
where
    Attempt: Future<Output = Result<T, SendError>>,
{
    for pause in PAUSES {
        match attempt().await {
            Err(SendError::Temporary(_)) => tokio::time::sleep(pause).await,
            result => return result,
        }
    }
    attempt().await
}

pub struct Mentions {
    /// The only channels where the bot answers.
    pub channels: BTreeSet<Id<ChannelMarker>>,
    /// Off until the privacy check on a test server has passed.
    pub read_earlier: bool,
    pub knowledge: Knowledge,
    help: Arc<Help>,
    /// Apart, so that mentions do not use up the button that they lead to.
    help_presses: Arc<Help>,
    threads: Threads,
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

/// Dispatch logs the error. A failed claim comes first: only help is sent after one, so a failed
/// reply would say that someone may be at risk.
fn handled(
    claim: Result<Claim, StoreError>,
    sent: Result<(), SendError>,
    event: &'static str,
) -> Result<(), Failure> {
    claim?;
    sent?;
    tracing::info!("{event}");
    Ok(())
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
            help: Arc::default(),
            help_presses: Arc::default(),
            threads: Threads::default(),
        }
    }

    /// Tells officers when the bot cannot answer in threads.
    #[must_use]
    pub fn with_alert(mut self, alert: ThreadAlert) -> Self {
        self.threads.alert = Some(alert);
        self
    }

    async fn answer(&self, mention: &Mention, context: &Context) -> Result<(), Failure> {
        let parent = if self.channels.contains(&mention.channel) {
            mention.channel
        } else {
            match self.threads.parent(mention.channel, context).await {
                Some(parent) if self.channels.contains(&parent) => parent,
                _ => return Ok(()),
            }
        };
        let now = context.clock.now();
        let saved = limits::claim(&context.store, mention, now).await;
        // If counting failed, only the in-memory help limit can allow an answer.
        let claim = saved.as_ref().copied().unwrap_or(Claim::Ignore);
        // Only here, because a long text takes a while.
        let at_risk = claim != Claim::Repeated && may_need_help(&mention.text);
        // The limits never keep someone from being pointed to help.
        let help = || at_risk && self.help.claim(mention.author, mention.message.cast(), now);
        let reply = match claim {
            Claim::Answer => self.choose(mention, at_risk, context).await,
            Claim::Refuse | Claim::Ignore if help() => self.choose(mention, at_risk, context).await,
            Claim::Refuse => message(&self.knowledge.too_many, &[]),
            Claim::Ignore | Claim::Repeated => return handled(saved, Ok(()), HANDLED),
        };
        let sent = if mention.channel == parent {
            self.reply_in_new_thread(mention, &reply, context).await
        } else {
            self.reply_in_same_thread(mention, parent, &reply, context)
                .await
        };
        handled(saved, sent, HANDLED)
    }

    /// Starts a thread from the mention and answers there. If that is refused, answers in the
    /// channel. If the person deleted the mention, says nothing.
    async fn reply_in_new_thread(
        &self,
        mention: &Mention,
        reply: &Outgoing,
        context: &Context,
    ) -> Result<(), SendError> {
        let outbound = &context.outbound;
        let (channel, message) = (mention.channel, mention.message);
        let name = &self.knowledge.thread_name.answer;
        // The same for every try, so that no try can add a second reply.
        let marker = message.get();
        let opened = insist(|| outbound.open_thread(channel, message, name)).await;
        let thread = match opened {
            Ok(thread) => thread,
            Err(MESSAGE_GONE) => {
                tracing::info!("a mention was deleted before the reply");
                return Ok(());
            }
            // Discord may have opened it, with the same ID as the message.
            Err(SendError::Temporary(_)) => Some(message.cast()),
            Err(error) => {
                match outbound.check_channel(channel).await {
                    // This names the missing permission.
                    Err(problem @ SendError::Refused(_)) => self.no_thread(channel, problem),
                    _ => {
                        self.threads.blocked.store(true, Ordering::Relaxed);
                        self.no_thread(channel, error);
                    }
                }
                None
            }
        };
        // In practice mode there is no thread. The last line logs the reply too.
        if let Some(thread) = thread {
            match insist(|| outbound.post_once(thread, None, reply, marker)).await {
                Ok(_) => {
                    self.threads.blocked.store(false, Ordering::Relaxed);
                    return Ok(());
                }
                // It may be there after all, and a second reply is worse than none.
                Err(error @ SendError::Temporary(_)) => return Err(error),
                Err(_) if opened.is_err() => {
                    tracing::warn!(%channel, "a thread was not opened: Discord did not answer");
                }
                Err(error) => match outbound.check_channel(channel).await {
                    Err(problem @ SendError::Refused(_)) => self.no_thread(channel, problem),
                    _ => self.no_thread(channel, error),
                },
            }
        }
        insist(|| outbound.post_once(channel, Some(message), reply, marker))
            .await
            .map(|_| ())
    }

    fn no_thread(&self, channel: Id<ChannelMarker>, error: SendError) {
        tracing::warn!(%channel, "a reply could not go into a thread: {error}");
        self.threads.report(&Err(error));
    }

    /// Discord has no threads inside threads.
    async fn reply_in_same_thread(
        &self,
        mention: &Mention,
        parent: Id<ChannelMarker>,
        reply: &Outgoing,
        context: &Context,
    ) -> Result<(), SendError> {
        let outbound = &context.outbound;
        let (thread, message) = (mention.channel, mention.message);
        let sent = insist(|| outbound.post_once(thread, Some(message), reply, message.get())).await;
        // A locked thread is no fault, but a missing permission is.
        if matches!(sent, Err(SendError::Refused(_)))
            && let Err(problem) = outbound.check_channel(parent).await
        {
            self.no_thread(parent, problem);
        }
        sent.map(|_| ())
    }

    /// Picks one of the officers' texts. Never log which: with the time and the stored rows, that
    /// would say something about a person.
    async fn choose(&self, mention: &Mention, at_risk: bool, context: &Context) -> Outgoing {
        let mut found = self.knowledge.look_up(&mention.text);
        if matches!(found, Lookup::NeedsTopic) && self.read_earlier && !at_risk {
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
            return self.offer(&mention.text, at_risk);
        };
        if entry.approved {
            message(entry, &[])
        } else {
            message(&self.knowledge.no_answer, &[])
        }
    }

    /// The closest questions as buttons, or only the way to help for someone who may need it.
    fn offer(&self, question: &str, at_risk: bool) -> Outgoing {
        let knowledge = &self.knowledge;
        let offers = knowledge.offers(question, at_risk);
        let text = if at_risk {
            &knowledge.help_reply
        } else {
            &knowledge.closest_reply
        };
        if offers.is_empty() || !text.approved {
            return message(&knowledge.no_answer, &[]);
        }
        message(text, &offers)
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
        let saved = limits::claim_press(&context.store, press.id, person, now).await;
        let claim = saved.as_ref().copied().unwrap_or(Claim::Ignore);
        let help = || {
            entry.is_some_and(Entry::is_safety)
                && self.help_presses.claim(person, press.id.cast(), now)
        };
        let text = match claim {
            Claim::Answer => entry.unwrap_or(&self.knowledge.no_answer),
            Claim::Refuse | Claim::Ignore if help() => entry.unwrap_or(&self.knowledge.no_answer),
            Claim::Refuse => &self.knowledge.too_many,
            Claim::Ignore | Claim::Repeated => return handled(saved, Ok(()), HANDLED_PRESS),
        };
        let response = InteractionResponse {
            kind: InteractionResponseType::ChannelMessageWithSource,
            data: Some(InteractionResponseData {
                content: Some(text.answer.clone()),
                flags: Some(MessageFlags::EPHEMERAL),
                ..InteractionResponseData::default()
            }),
        };
        let sent = context.interactions.respond(press, &response).await;
        handled(saved, sent, HANDLED_PRESS)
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
        let forget = async move {
            loop {
                if let Err(error) = limits::forget(&store, clock.now()).await {
                    tracing::error!("old questions could not be deleted: {error}");
                }
                tokio::time::sleep(HOURLY).await;
            }
        };
        // Apart, because the database can hang.
        let (help, help_presses) = (self.help.clone(), self.help_presses.clone());
        let clock = context.clock.clone();
        let forget_help = async move {
            loop {
                help.forget(clock.now());
                help_presses.forget(clock.now());
                tokio::time::sleep(HOURLY).await;
            }
        };
        let (threads, channels) = (self.threads.clone(), self.channels.clone());
        let context = context.clone();
        let check = async move {
            loop {
                threads.check(&channels, &context).await;
                tokio::time::sleep(HOURLY).await;
            }
        };
        vec![Box::pin(forget), Box::pin(check), Box::pin(forget_help)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Fakes;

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
Status: approved
Answer:
One of these?

## Someone may need help
Status: approved
Answer:
Help is here.

## Thread name
Status: approved
Answer:
Bot answers

## I don't feel safe
Status: approved
Answer:
Call.

## What is alpha?
Status: approved
Answer:
Alpha.
";

    fn approved() -> String {
        knowledge::approve(ANSWERS_HERE)
    }

    /// PRIVACY.md promises members at most two hours, whatever the database does.
    #[tokio::test(start_paused = true)]
    async fn whom_the_bot_pointed_to_help_is_forgotten_even_if_the_database_hangs() {
        let fakes = Fakes::new();
        let knowledge = Knowledge::parse(&approved()).unwrap();
        let mentions = Mentions::new(BTreeSet::new(), false, knowledge);
        let now = fakes.context.clock.now();
        let counts = || [mentions.help.count(), mentions.help_presses.count()];
        assert!(mentions.help.claim(Id::new(1), Id::new(2), now));
        assert!(mentions.help_presses.claim(Id::new(1), Id::new(2), now));
        // Until the end of the test, when `_release` is dropped.
        let (_release, hang) = std::sync::mpsc::channel::<()>();
        let store = fakes.context.store.clone();
        tokio::spawn(async move {
            let hung = store.call(move |_| {
                let _ = hang.recv();
                Ok(())
            });
            hung.await
        });
        let mut jobs = tokio::task::JoinSet::new();
        for job in mentions.tasks(&fakes.context) {
            jobs.spawn(job);
        }
        let minutes = |minutes: u64| tokio::time::sleep(Duration::from_secs(minutes * 60));
        minutes(1).await;
        fakes.clock.advance(60 * 60);
        // Not every minute.
        minutes(58).await;
        assert_eq!(counts(), [1, 1]);
        minutes(2).await;
        assert_eq!(counts(), [0, 0]);
        assert!(jobs.try_join_next().is_none());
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

    /// Nothing looks at the status of these when they are sent, so this is what keeps an
    /// unapproved one from being sent.
    #[test]
    fn the_texts_that_are_always_needed_must_be_approved() {
        let approved = approved();
        for heading in [
            "No clear answer",
            "Too many questions",
            "Closest questions",
            "Someone may need help",
            "Thread name",
            "I don't feel safe",
        ] {
            let (before, after) = approved.split_once(&format!("## {heading}")).unwrap();
            let (_, rest) = after.split_once("Answer:").unwrap();
            let draft = format!("{before}## {heading}\nStatus: draft\nAnswer:{rest}");
            let changed = format!(
                "{before}## {heading}{}",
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
