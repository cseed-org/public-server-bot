//! The mentions feature against fakes.

mod answers;
mod buttons;
mod help;
mod limits;
mod privacy;
mod threads;

use public_server_bot::{
    error::{Failure, SendError},
    features::{
        Feature as _, Incoming, Mention, ThreadAlert,
        mentions::{
            ALL_PER_DAY, HELP_PER_HOUR, Mentions, PER_DAY, PER_HOUR, PRESSES_PER_HOUR,
            knowledge::{Knowledge, approve},
        },
    },
    outbound::{MESSAGE_GONE, Outgoing},
    store::Store,
    testing::{CHANNEL, Effect, Fakes, Logs, PERSON, payloads, standing_still},
};
use std::sync::{Arc, Mutex};
use tracing::Level;
use twilight_model::{
    channel::message::{Component, MessageFlags},
    http::interaction::InteractionResponseType,
    id::Id,
};

const ANSWERS: &str = "\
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

## When does alpha start?
Status: approved
Topic: alpha
Answer:
Alpha starts at noon.

## When does beta start?
Status: approved
Topic: beta
Answer:
Beta starts at one.

## Is gamma open?
Status: draft
Answer:
Unapproved text.

## I don't feel safe
Status: approved
Answer:
Call 911.
";

const HOUR: i64 = 60 * 60;

fn feature(read_earlier: bool) -> Mentions {
    Mentions::new(
        [Id::new(CHANNEL)].into(),
        read_earlier,
        Knowledge::parse(&approve(ANSWERS)).unwrap(),
    )
}

fn mention_in(channel: u64, id: u64, person: u64, text: &str) -> Incoming {
    Incoming::Mention(Arc::new(Mention {
        message: Id::new(id),
        channel: Id::new(channel),
        author: Id::new(person),
        text: text.to_owned(),
    }))
}

fn mention(id: u64, person: u64, text: &str) -> Incoming {
    mention_in(CHANNEL, id, person, text)
}

/// Where each message was sent so far, and its text.
fn sent(fakes: &Fakes) -> Vec<(u64, String)> {
    let sent = |effect| match effect {
        Effect::ChannelMessage {
            channel, message, ..
        } => Some((channel.get(), message.text)),
        Effect::Thread { .. } => None,
        other => panic!("{other:?}"),
    };
    let effects = fakes.world.effects().into_iter();
    effects.filter_map(sent).collect()
}

/// The texts sent so far.
fn replies(fakes: &Fakes) -> Vec<String> {
    sent(fakes).into_iter().map(|(_, text)| text).collect()
}

/// The messages that threads were started from. Checks each thread's channel and name.
fn threads(fakes: &Fakes) -> Vec<u64> {
    let effects = fakes.world.effects().into_iter();
    let started = effects.filter_map(|effect| match effect {
        Effect::Thread {
            channel,
            message,
            name,
        } => {
            assert_eq!((channel.get(), name.as_str()), (CHANNEL, "Bot answers"));
            Some(message.get())
        }
        _ => None,
    });
    started.collect()
}

fn history_requests(fakes: &Fakes) -> usize {
    fakes.world.history_requests.lock().unwrap().len()
}

/// Sets the earlier messages, newest first, one minute apart.
fn earlier(fakes: &Fakes, texts: &[&str]) {
    let times = (1..).map(|minutes| fakes.context.clock.now() - 60 * minutes);
    let texts = texts.iter().map(|text| (*text).to_owned());
    *fakes.world.earlier.lock().unwrap() = times.zip(texts).collect();
}

/// Asks once, in a new world, and returns the reply and the number of history requests.
async fn ask(feature: &Mentions, text: &str, before: &[&str]) -> (String, usize) {
    let fakes = Fakes::new();
    earlier(&fakes, before);
    let mention = mention(500, PERSON, text);
    feature.handle(mention, &fakes.context).await.unwrap();
    let [reply] = replies(&fakes).try_into().unwrap();
    (reply, history_requests(&fakes))
}

async fn rows(store: &Store) -> u32 {
    let count = "SELECT count(*) FROM mentions_questions";
    let rows = store.call(move |db| db.query_row(count, [], |row| row.get(0)));
    rows.await.unwrap()
}

/// The labels and IDs of the buttons under the last reply.
fn buttons(fakes: &Fakes) -> Vec<(String, String)> {
    let effects = fakes.world.effects();
    let Some(Effect::ChannelMessage { message, .. }) = effects.last() else {
        panic!("{effects:?}");
    };
    let rows = message.components.iter().flat_map(|row| match row {
        Component::ActionRow(row) => row.components.clone(),
        other => panic!("{other:?}"),
    });
    rows.map(|button| match button {
        Component::Button(button) => (button.label.unwrap(), button.custom_id.unwrap()),
        other => panic!("{other:?}"),
    })
    .collect()
}

fn labels(fakes: &Fakes) -> Vec<String> {
    buttons(fakes).into_iter().map(|(label, _)| label).collect()
}

/// A slow computer must not use up the short time for a press.
async fn handle_press(feature: &Mentions, fakes: &Fakes, press: Incoming) {
    tokio::time::pause();
    let handled = standing_still(feature.handle(press, &fakes.context)).await;
    tokio::time::resume();
    handled.unwrap();
}

/// Presses a button, and returns the new private answers.
async fn press(feature: &Mentions, fakes: &Fakes, id: u64, custom_id: &str) -> Vec<String> {
    let before = fakes.world.effects().len();
    let mut press = payloads::button(custom_id, true);
    press.id = Id::new(id);
    let press = Incoming::Interaction(Arc::new(press));
    handle_press(feature, fakes, press).await;
    let new = fakes.world.effects().split_off(before).into_iter();
    new.map(|effect| {
        let Effect::Response(response) = effect else {
            panic!("{effect:?}");
        };
        let kind = InteractionResponseType::ChannelMessageWithSource;
        assert_eq!(response.kind, kind);
        let data = response.data.unwrap();
        assert_eq!(data.flags, Some(MessageFlags::EPHEMERAL));
        assert_eq!(data.components, None);
        data.content.unwrap()
    })
    .collect()
}

async fn say(feature: &Mentions, fakes: &Fakes, id: u64, text: &str) -> String {
    let mention = mention(id, PERSON, text);
    feature.handle(mention, &fakes.context).await.unwrap();
    replies(fakes).pop().unwrap()
}

const AT_RISK: &str = "someone keeps threatening me, when does alpha start";

const THREAD: u64 = 900;

/// Someone else's thread in this channel.
fn add_thread_in(fakes: &Fakes, thread: u64, channel: u64) {
    let mut threads = fakes.world.threads.lock().unwrap();
    threads.insert(Id::new(thread), Id::new(channel));
}

/// Someone else's thread in the allowed channel.
fn add_thread(fakes: &Fakes) {
    add_thread_in(fakes, THREAD, CHANNEL);
}
