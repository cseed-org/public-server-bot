//! Fakes for tests, shared by every feature. Every value here is synthetic.
//!
//! For one feature, start with [`Fakes::new`]: its `context` is a complete [`Context`] whose senders only record.
//! For the whole bot, start with [`app::TestApp`].
#![allow(clippy::missing_panics_doc, clippy::unwrap_used)] // A failed test should panic.

pub mod app;
pub mod gateway;
pub mod http;
pub mod local;
pub mod payloads;
pub mod privacy;

use crate::{
    Boxed,
    app::logging,
    clock::Clock,
    error::SendError,
    features::Context,
    outbound::{
        AccountList, ChannelHistory, ChannelMessages, DirectMessages, Earlier, Existing,
        HISTORY_LIMIT, InteractionReplies, Linked, Mail, MailSender, MemberAccount, MemberLookup,
        Nicknames, OfficerNotices, Outbound, Outgoing, RoleChange, RoleChanges, Senders,
        ServerMembers, check_private,
    },
    store::Store,
};
use secrecy::{ExposeSecret as _, SecretString};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::{Arc, LazyLock, Mutex, atomic::AtomicBool},
    time::Duration,
};
use tempfile::TempDir;
use tracing::{Dispatch, Level, subscriber::DefaultGuard};
use tracing_subscriber::fmt::MakeWriter;
use twilight_model::{
    application::interaction::Interaction,
    guild::Member,
    http::interaction::InteractionResponse,
    id::{
        Id,
        marker::{ChannelMarker, MessageMarker, RoleMarker, UserMarker},
    },
};

pub const BOT: u64 = 100;
pub const GUILD: u64 = 200;
pub const CHANNEL: u64 = 300;
pub const PERSON: u64 = 400;
pub const TOKEN: &str = "not-a-real-token";

/// Waits for a future that must finish soon.
pub async fn within<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(20), future)
        .await
        .unwrap()
}

/// Waits for a condition that must become true soon.
pub async fn until(condition: impl Fn() -> bool) {
    within(async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
}

/// Waits while paused time stands still. It jumps ahead as soon as the runtime has nothing to do,
/// and so past every time limit while the database, which has its own thread, still works.
pub async fn standing_still<T>(future: impl Future<Output = T>) -> T {
    let keep_busy = async {
        loop {
            tokio::task::yield_now().await;
        }
    };
    tokio::select! {
        biased;
        result = future => result,
        () = keep_busy => unreachable!(),
    }
}

/// A clock that moves only when told to.
#[derive(Debug)]
pub struct FakeClock(Mutex<i64>);

impl Default for FakeClock {
    fn default() -> Self {
        Self(Mutex::new(1_800_000_000))
    }
}

impl FakeClock {
    pub fn advance(&self, seconds: i64) {
        *self.0.lock().unwrap() += seconds;
    }
}

impl Clock for FakeClock {
    fn now(&self) -> i64 {
        *self.0.lock().unwrap()
    }
}

/// Something that reached a sender. In practice mode, nothing but interaction replies may.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    DirectMessage(Id<UserMarker>, Outgoing),
    ChannelMessage {
        channel: Id<ChannelMarker>,
        reply_to: Option<Id<MessageMarker>>,
        message: Outgoing,
    },
    Thread {
        channel: Id<ChannelMarker>,
        message: Id<MessageMarker>,
        name: String,
    },
    Mail {
        to: String,
        subject: String,
        text: String,
        idempotency_key: String,
    },
    /// Membership, account and username.
    Accounts(Vec<(String, u64, String)>),
    Role(RoleChange),
    Nickname(Id<UserMarker>, String),
    OfficerNotice(Outgoing),
    OfficerEdit(Id<MessageMarker>, Outgoing),
    Response(Box<InteractionResponse>),
    Edit(Outgoing),
}

/// Stands in for Discord, the mail service and the membership service. It records effects, and
/// fails when told to.
#[derive(Default)]
pub struct FakeWorld {
    effects: Mutex<Vec<Effect>>,
    failure: Mutex<Option<SendError>>,
    /// Email to membership ID.
    pub memberships: Mutex<BTreeMap<String, String>>,
    /// The accounts that the website has stored, with their membership IDs.
    pub links: Mutex<BTreeMap<Id<UserMarker>, String>>,
    /// The accounts in each question about memberships.
    pub questions: Mutex<Vec<Vec<Id<UserMarker>>>>,
    /// The people in the server.
    pub members: Mutex<BTreeMap<Id<UserMarker>, Member>>,
    /// What people wrote before any message, newest first.
    pub earlier: Mutex<Vec<(i64, String)>>,
    /// Every request for earlier messages: the channel, and the message they come before.
    pub history_requests: Mutex<Vec<(Id<ChannelMarker>, Id<MessageMarker>)>>,
    /// The channel of each thread. Every other channel is not a thread.
    pub threads: Mutex<BTreeMap<Id<ChannelMarker>, Id<ChannelMarker>>>,
    /// How often a channel was looked up.
    pub lookups: Mutex<u32>,
    /// Why no thread can be opened.
    pub no_threads: Mutex<Option<SendError>>,
    /// Channels and threads that refuse messages.
    pub closed: Mutex<BTreeMap<Id<ChannelMarker>, SendError>>,
    /// What the check of a channel finds.
    pub channel_problem: Mutex<Option<SendError>>,
    /// How many of the next threads, and channel messages, arrive although the bot hears nothing.
    pub lost_threads: Mutex<u32>,
    pub lost_messages: Mutex<u32>,
    /// Officer notices get no answer, as while Discord makes the bot wait.
    pub officers_wait: Mutex<bool>,
    markers: Mutex<BTreeSet<u64>>,
}

impl FakeWorld {
    /// Everything sent so far, in order.
    pub fn effects(&self) -> Vec<Effect> {
        self.effects.lock().unwrap().clone()
    }

    /// Makes every sending and lookup fail from now on, or work again.
    pub fn fail_with(&self, failure: Option<SendError>) {
        *self.failure.lock().unwrap() = failure;
    }

    pub fn join(&self, member: Member) {
        self.members.lock().unwrap().insert(member.user.id, member);
    }

    fn answer<T: Send + 'static>(&self, value: T) -> Boxed<'static, Result<T, SendError>> {
        let failure = *self.failure.lock().unwrap();
        Box::pin(async move { failure.map_or(Ok(value), Err) })
    }

    fn answer_unless_lost(&self, lost: &Mutex<u32>) -> Boxed<'static, Result<(), SendError>> {
        let mut lost = lost.lock().unwrap();
        if *lost == 0 {
            return self.answer(());
        }
        *lost -= 1;
        Box::pin(async { Err(SendError::Temporary("the answer was lost")) })
    }

    fn record(&self, effect: Effect) -> Boxed<'static, Result<(), SendError>> {
        if self.failure.lock().unwrap().is_none() {
            self.effects.lock().unwrap().push(effect);
        }
        self.answer(())
    }
}

impl DirectMessages for FakeWorld {
    fn send<'a>(
        &'a self,
        to: Id<UserMarker>,
        message: &'a Outgoing,
    ) -> Boxed<'a, Result<(), SendError>> {
        self.record(Effect::DirectMessage(to, message.clone()))
    }
}

impl ChannelMessages for FakeWorld {
    fn post<'a>(
        &'a self,
        channel: Id<ChannelMarker>,
        reply_to: Option<Id<MessageMarker>>,
        message: &'a Outgoing,
        marker: Option<u64>,
    ) -> Boxed<'a, Result<(), SendError>> {
        if let Some(refused) = self.closed.lock().unwrap().get(&channel).copied() {
            return Box::pin(async move { Err(refused) });
        }
        // Like Discord, posts nothing for a marker that it has seen.
        let works = self.failure.lock().unwrap().is_none();
        if works && marker.is_none_or(|marker| self.markers.lock().unwrap().insert(marker)) {
            drop(self.record(Effect::ChannelMessage {
                channel,
                reply_to,
                message: message.clone(),
            }));
        }
        self.answer_unless_lost(&self.lost_messages)
    }

    fn open_thread<'a>(
        &'a self,
        channel: Id<ChannelMarker>,
        message: Id<MessageMarker>,
        name: &'a str,
    ) -> Boxed<'a, Result<Id<ChannelMarker>, SendError>> {
        if let Some(refused) = *self.no_threads.lock().unwrap() {
            return Box::pin(async move { Err(refused) });
        }
        let thread = message.cast();
        let works = self.failure.lock().unwrap().is_none();
        if works
            && self
                .threads
                .lock()
                .unwrap()
                .insert(thread, channel)
                .is_none()
        {
            drop(self.record(Effect::Thread {
                channel,
                message,
                name: name.to_owned(),
            }));
        }
        let answer = self.answer_unless_lost(&self.lost_threads);
        Box::pin(async move { answer.await.map(|()| thread) })
    }

    fn check_access(&self, _: Id<ChannelMarker>) -> Boxed<'_, Result<(), SendError>> {
        let problem = *self.channel_problem.lock().unwrap();
        Box::pin(async move { problem.map_or(Ok(()), Err) })
    }
}

impl ChannelHistory for FakeWorld {
    fn thread_parent(
        &self,
        channel: Id<ChannelMarker>,
    ) -> Boxed<'_, Result<Option<Id<ChannelMarker>>, SendError>> {
        *self.lookups.lock().unwrap() += 1;
        self.answer(self.threads.lock().unwrap().get(&channel).copied())
    }

    fn before(
        &self,
        channel: Id<ChannelMarker>,
        message: Id<MessageMarker>,
    ) -> Boxed<'_, Result<Vec<Earlier>, SendError>> {
        self.history_requests
            .lock()
            .unwrap()
            .push((channel, message));
        let earlier = self.earlier.lock().unwrap();
        let earlier = earlier.iter().take(HISTORY_LIMIT.into());
        let earlier = earlier.map(|(at, text)| Earlier {
            at: *at,
            text: text.as_str().into(),
        });
        self.answer(earlier.collect())
    }
}

impl MailSender for FakeWorld {
    fn send<'a>(&'a self, mail: &'a Mail) -> Boxed<'a, Result<(), SendError>> {
        self.record(Effect::Mail {
            to: mail.to.expose_secret().to_owned(),
            subject: mail.subject.clone(),
            text: mail.text.expose_secret().to_owned(),
            idempotency_key: mail.idempotency_key.clone(),
        })
    }
}

impl AccountList for FakeWorld {
    fn save<'a>(&'a self, accounts: &'a [MemberAccount]) -> Boxed<'a, Result<(), SendError>> {
        let accounts = accounts.iter().map(|one| {
            let (membership, username) = (one.membership.clone(), one.username.clone());
            (membership, one.account.get(), username)
        });
        self.record(Effect::Accounts(accounts.collect()))
    }
}

impl RoleChanges for FakeWorld {
    fn change<'a>(
        &'a self,
        change: RoleChange,
        _: &'a AtomicBool,
    ) -> Boxed<'a, Result<(), SendError>> {
        self.record(Effect::Role(change))
    }

    fn check(&self, _: Id<RoleMarker>) -> Boxed<'_, Result<(), SendError>> {
        self.answer(())
    }
}

impl Nicknames for FakeWorld {
    fn set<'a>(
        &'a self,
        member: Id<UserMarker>,
        name: &'a str,
    ) -> Boxed<'a, Result<(), SendError>> {
        self.record(Effect::Nickname(member, name.to_owned()))
    }
}

impl OfficerNotices for FakeWorld {
    fn notify<'a>(
        &'a self,
        message: &'a Outgoing,
        _: Option<u64>,
    ) -> Boxed<'a, Result<Id<MessageMarker>, SendError>> {
        if *self.officers_wait.lock().unwrap() {
            return Box::pin(std::future::pending());
        }
        let sent = self.record(Effect::OfficerNotice(message.clone()));
        // Its place among all effects, so that every message has its own ID.
        let id = Id::new(self.effects.lock().unwrap().len().max(1) as u64);
        Box::pin(async move { sent.await.map(|()| id) })
    }

    fn edit<'a>(
        &'a self,
        notice: Id<MessageMarker>,
        message: &'a Outgoing,
    ) -> Boxed<'a, Result<(), SendError>> {
        self.record(Effect::OfficerEdit(notice, message.clone()))
    }
}

impl InteractionReplies for FakeWorld {
    fn respond<'a>(
        &'a self,
        to: &'a Interaction,
        response: &'a InteractionResponse,
    ) -> Boxed<'a, Result<(), SendError>> {
        if let Err(refused) = check_private(to, response) {
            return Box::pin(async move { Err(refused) });
        }
        self.record(Effect::Response(Box::new(response.clone())))
    }

    fn edit<'a>(
        &'a self,
        _: &'a Interaction,
        message: &'a Outgoing,
    ) -> Boxed<'a, Result<(), SendError>> {
        self.record(Effect::Edit(message.clone()))
    }
}

impl MemberLookup for FakeWorld {
    fn find<'a>(&'a self, email: &'a SecretString) -> Boxed<'a, Result<Option<String>, SendError>> {
        let memberships = self.memberships.lock().unwrap();
        self.answer(memberships.get(email.expose_secret()).cloned())
    }

    fn existing<'a>(&'a self, ids: &'a [String]) -> Boxed<'a, Result<Existing, SendError>> {
        let memberships = self.memberships.lock().unwrap();
        let exists = |id: &&String| memberships.values().any(|known| known == *id);
        self.answer(Existing {
            ids: ids.iter().filter(exists).cloned().collect(),
            total: memberships.len() as u64,
        })
    }

    fn display_name<'a>(&'a self, id: &'a str) -> Boxed<'a, Result<Option<String>, SendError>> {
        let memberships = self.memberships.lock().unwrap();
        let known = memberships.values().any(|known| known == id);
        self.answer(known.then(|| format!("Name of {id}")))
    }

    fn linked<'a>(
        &'a self,
        accounts: &'a [Id<UserMarker>],
    ) -> Boxed<'a, Result<Vec<Linked>, SendError>> {
        self.questions.lock().unwrap().push(accounts.to_vec());
        let links = self.links.lock().unwrap();
        let known = accounts.iter().filter_map(|account| {
            let membership = links.get(account)?.clone();
            Some(Linked {
                account: *account,
                membership,
            })
        });
        self.answer(known.collect())
    }
}

impl ServerMembers for FakeWorld {
    fn fetch(&self, member: Id<UserMarker>) -> Boxed<'_, Result<Option<Member>, SendError>> {
        self.answer(self.members.lock().unwrap().get(&member).cloned())
    }

    fn page(&self, after: Option<Id<UserMarker>>) -> Boxed<'_, Result<Vec<Member>, SendError>> {
        let members = self.members.lock().unwrap();
        let later = members.iter().filter(|(id, _)| Some(**id) > after);
        self.answer(later.map(|(_, member)| member.clone()).take(1000).collect())
    }
}

/// A complete [`Context`] made of fakes, with its own database.
pub struct Fakes {
    pub context: Context,
    pub world: Arc<FakeWorld>,
    pub clock: Arc<FakeClock>,
    /// Removed with the database when dropped.
    pub dir: TempDir,
}

impl Fakes {
    #[must_use]
    pub fn new() -> Self {
        Self::with_practice_mode(false)
    }

    #[must_use]
    pub fn with_practice_mode(practice_mode: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("bot.sqlite3")).unwrap();
        let clock = Arc::new(FakeClock::default());
        let world = Arc::new(FakeWorld::default());
        let senders = Senders {
            direct_messages: world.clone(),
            channels: world.clone(),
            mail: world.clone(),
            accounts: world.clone(),
            roles: world.clone(),
            nicknames: world.clone(),
            officers: world.clone(),
        };
        let context = Context {
            guild: Id::new(GUILD),
            outbound: Outbound::new(senders, practice_mode, store.clone(), clock.clone()),
            store,
            clock: clock.clone(),
            interactions: world.clone(),
            members: world.clone(),
            history: world.clone(),
            member_lookup: world.clone(),
            vitals: Arc::default(),
        };
        Self {
            context,
            world,
            clock,
            dir,
        }
    }
}

impl Default for Fakes {
    fn default() -> Self {
        Self::new()
    }
}

/// Collects log output, to check what it does not hold.
#[derive(Clone, Default)]
pub struct Logs(Arc<Mutex<Vec<u8>>>);

impl Logs {
    /// Collects this thread's logs until the guard is dropped. Always collect with this: with
    /// `tracing::subscriber::set_default` alone, a check of the logs can miss lines.
    #[must_use]
    pub fn collect(level: Level) -> (Self, DefaultGuard) {
        // While only one collector exists, `tracing` turns a log line off for good if a thread
        // that collects nothing reaches it first, such as another test's. So one more always exists.
        static SECOND: LazyLock<Dispatch> =
            LazyLock::new(|| Dispatch::new(logging(Level::DEBUG, io::sink)));
        LazyLock::force(&SECOND);
        let logs = Self::default();
        let guard = tracing::subscriber::set_default(logging(level, logs.clone()));
        (logs, guard)
    }

    #[must_use]
    pub fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl io::Write for Logs {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Logs {
    type Writer = Self;

    fn make_writer(&'a self) -> Self {
        self.clone()
    }
}
