//! Everything the bot changes or asks outside itself: the traits, and the one `Outbound` that
//! features send through.

use crate::{
    Boxed,
    clock::Clock,
    error::{Failure, SendError},
    officer_channel::{HELD_BACK, OfficerChannel},
    store::Store,
};
use rusqlite::{Connection, params};
use secrecy::SecretString;
use std::{
    fmt,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use twilight_model::{
    application::interaction::Interaction,
    channel::message::{Component, MessageFlags},
    guild::Member,
    http::interaction::{InteractionResponse, InteractionResponseType},
    id::{
        Id,
        marker::{ChannelMarker, MessageMarker, RoleMarker, UserMarker},
    },
};

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// The most earlier messages the bot ever reads.
pub const HISTORY_LIMIT: u16 = 10;

/// Picks the TLS implementation. Call once before any connection; later calls do nothing.
pub fn install_tls() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

/// Settings for every HTTP client. It never follows a redirect, which could send a credential
/// to another place.
pub(crate) fn client_builder() -> reqwest::ClientBuilder {
    install_tls();
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .user_agent(concat!("public-server-bot/", env!("CARGO_PKG_VERSION")))
}

/// The client for outside services. It refuses plain HTTP.
pub fn client() -> Result<reqwest::Client, Failure> {
    client_builder()
        .https_only(true)
        .build()
        .map_err(|_| Failure("the HTTPS client could not be set up"))
}

/// Stops reading as soon as the answer exceeds the memory limit.
pub(crate) async fn read_answer(mut response: reqwest::Response, limit: usize) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(part) = response.chunk().await.ok()? {
        if part.len() > limit - body.len() {
            return None;
        }
        body.extend_from_slice(&part);
    }
    Some(body)
}

pub(crate) async fn read_json(
    response: reqwest::Response,
    limit: usize,
) -> Option<serde_json::Value> {
    serde_json::from_slice(&read_answer(response, limit).await?).ok()
}

/// A Discord message. It can never ping anyone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outgoing {
    pub text: String,
    pub components: Vec<Component>,
}

/// An email. No `Debug`, because it holds an address and a code.
#[derive(Clone)]
pub struct Mail {
    pub to: SecretString,
    pub subject: String,
    pub text: SecretString,
    /// The same for every try at sending this one email.
    pub idempotency_key: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoleAction {
    Add,
    Remove,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoleChange {
    pub member: Id<UserMarker>,
    pub role: Id<RoleMarker>,
    pub action: RoleAction,
    /// Shown in Discord's audit log. Fixed text, so it cannot hold an email.
    pub reason: &'static str,
}

pub trait DirectMessages: Send + Sync {
    fn send<'a>(
        &'a self,
        to: Id<UserMarker>,
        message: &'a Outgoing,
    ) -> Boxed<'a, Result<(), SendError>>;
}

pub trait ChannelMessages: Send + Sync {
    /// Posts in a server channel or thread, as a reply if `reply_to` is set. Must ping nobody, not
    /// even the person replied to. For a few minutes after a message with a `marker`, another try
    /// with the same one posts nothing.
    fn post<'a>(
        &'a self,
        channel: Id<ChannelMarker>,
        reply_to: Option<Id<MessageMarker>>,
        message: &'a Outgoing,
        marker: Option<u64>,
    ) -> Boxed<'a, Result<(), SendError>>;
    /// Starts a public thread from a message, and returns it. If the message already has one,
    /// returns that, so trying again never makes a second one.
    fn open_thread<'a>(
        &'a self,
        channel: Id<ChannelMarker>,
        message: Id<MessageMarker>,
        name: &'a str,
    ) -> Boxed<'a, Result<Id<ChannelMarker>, SendError>>;
    /// Why the bot cannot answer in threads of this channel, if so. It only reads, so practice
    /// mode uses it too.
    fn check_access(&self, channel: Id<ChannelMarker>) -> Boxed<'_, Result<(), SendError>>;
}

/// This try certainly sent nothing, and a later one may work. After any other `Temporary`, Discord
/// may have done what it was asked although its answer was lost.
pub const NOT_SENT: SendError =
    SendError::Temporary("Discord could not take it yet, so nothing was sent");

/// The message to start a thread from was deleted. Nobody has to fix that.
pub const MESSAGE_GONE: SendError = SendError::Refused("the message was deleted");

pub trait MailSender: Send + Sync {
    fn send<'a>(&'a self, mail: &'a Mail) -> Boxed<'a, Result<(), SendError>>;
}

/// Practice mode was turned on after the bot had started to send something, so nothing was sent.
pub const PRACTICE_MODE_ON: SendError = SendError::Refused("practice mode is on");

pub trait RoleChanges: Send + Sync {
    /// Why this role may not be given out, if so. It only reads, so practice mode uses it too.
    fn check(&self, role: Id<RoleMarker>) -> Boxed<'_, Result<(), SendError>>;
    /// Must refuse to add a role that `check` refuses. Checking can take a while, so it must read
    /// `practice_mode` just before the change, and return [`PRACTICE_MODE_ON`] if it is on by then.
    fn change<'a>(
        &'a self,
        change: RoleChange,
        practice_mode: &'a AtomicBool,
    ) -> Boxed<'a, Result<(), SendError>>;
}

pub trait Nicknames: Send + Sync {
    /// Sets someone's name in the server. Discord allows 32 characters.
    fn set<'a>(&'a self, member: Id<UserMarker>, name: &'a str)
    -> Boxed<'a, Result<(), SendError>>;
}

pub trait OfficerNotices: Send + Sync {
    /// Returns the new message's ID. For a few minutes after a message with a `marker`, another
    /// try with the same one posts nothing and returns the first message's ID.
    fn notify<'a>(
        &'a self,
        message: &'a Outgoing,
        marker: Option<u64>,
    ) -> Boxed<'a, Result<Id<MessageMarker>, SendError>>;
    /// Replaces an earlier notice.
    fn edit<'a>(
        &'a self,
        notice: Id<MessageMarker>,
        message: &'a Outgoing,
    ) -> Boxed<'a, Result<(), SendError>>;
}

/// Which memberships still exist.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Existing {
    /// Those of the requested ones that do.
    pub ids: Vec<String>,
    /// How many members there are in all. A sudden drop means that the list is broken.
    pub total: u64,
}

/// Something a person wrote in a channel. Never log, store or repeat the text.
#[derive(Clone, Debug)]
pub struct Earlier {
    /// When it was sent, in seconds since 1970.
    pub at: i64,
    pub text: SecretString,
}

/// Reads what people wrote in a channel. Call it only after a direct @mention, for the messages
/// before that mention.
pub trait ChannelHistory: Send + Sync {
    /// The last [`HISTORY_LIMIT`] messages before this one, newest first, without those from
    /// bots.
    fn before(
        &self,
        channel: Id<ChannelMarker>,
        message: Id<MessageMarker>,
    ) -> Boxed<'_, Result<Vec<Earlier>, SendError>>;
    /// The channel that a thread belongs to, or `None` if this is not a thread. It reads no
    /// messages.
    fn thread_parent(
        &self,
        channel: Id<ChannelMarker>,
    ) -> Boxed<'_, Result<Option<Id<ChannelMarker>>, SendError>>;
}

/// The website's membership service.
pub trait MemberLookup: Send + Sync {
    /// The membership that an email belongs to.
    fn find<'a>(&'a self, email: &'a SecretString) -> Boxed<'a, Result<Option<String>, SendError>>;
    /// Which of these memberships still exist. At most 100 at a time.
    fn existing<'a>(&'a self, ids: &'a [String]) -> Boxed<'a, Result<Existing, SendError>>;
    fn display_name<'a>(&'a self, id: &'a str) -> Boxed<'a, Result<Option<String>, SendError>>;
    /// The memberships that these accounts were stored for. At most 100 at a time. One that is
    /// missing from the answer may still have a membership.
    fn linked<'a>(
        &'a self,
        accounts: &'a [Id<UserMarker>],
    ) -> Boxed<'a, Result<Vec<Linked>, SendError>>;
}

/// An account and its membership. No `Debug`, because it says who a member is.
#[derive(Clone, PartialEq, Eq)]
pub struct Linked {
    pub account: Id<UserMarker>,
    pub membership: String,
}

/// The Discord account of someone who verified. No `Debug`, because it says who a member is.
#[derive(Clone)]
pub struct MemberAccount {
    pub membership: String,
    pub account: Id<UserMarker>,
    pub username: String,
}

/// The website's list of its members' Discord accounts.
pub trait AccountList: Send + Sync {
    /// Adds or updates these. At most 50 at a time. Memberships that do not exist are left out.
    fn save<'a>(&'a self, accounts: &'a [MemberAccount]) -> Boxed<'a, Result<(), SendError>>;
}

/// Reads the server's current members.
pub trait ServerMembers: Send + Sync {
    /// `None` when the person is not in the server.
    fn fetch(&self, member: Id<UserMarker>) -> Boxed<'_, Result<Option<Member>, SendError>>;
    /// Up to 1000 members with a higher ID than `after`, in order. Empty at the end.
    fn page(&self, after: Option<Id<UserMarker>>) -> Boxed<'_, Result<Vec<Member>, SendError>>;
}

/// Answers a button or form. These also work in practice mode, because only the person who
/// pressed sees them: in a server channel, a new message must be private, or it is refused.
pub trait InteractionReplies: Send + Sync {
    /// The first response, due within 3 seconds.
    fn respond<'a>(
        &'a self,
        to: &'a Interaction,
        response: &'a InteractionResponse,
    ) -> Boxed<'a, Result<(), SendError>>;
    /// Replaces the first response, for up to 15 minutes.
    fn edit<'a>(
        &'a self,
        to: &'a Interaction,
        message: &'a Outgoing,
    ) -> Boxed<'a, Result<(), SendError>>;
}

/// Refuses a first response that would post a message for everyone in a server channel. Discord
/// decides from the first response whether later edits are private too.
pub(crate) fn check_private(
    to: &Interaction,
    response: &InteractionResponse,
) -> Result<(), SendError> {
    let new_message = matches!(
        response.kind,
        InteractionResponseType::ChannelMessageWithSource
            | InteractionResponseType::DeferredChannelMessageWithSource
    );
    let private = response
        .data
        .as_ref()
        .and_then(|data| data.flags)
        .is_some_and(|flags| flags.contains(MessageFlags::EPHEMERAL));
    if new_message && to.guild_id.is_some() && !private {
        return Err(SendError::Refused(
            "a response in a server channel must be private",
        ));
    }
    Ok(())
}

/// Stands in for a service that no feature has set up.
#[derive(Clone, Copy, Debug)]
pub struct NotSetUp;

impl MailSender for NotSetUp {
    fn send<'a>(&'a self, _: &'a Mail) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async { Err(SendError::Refused("email is not set up")) })
    }
}

impl AccountList for NotSetUp {
    fn save<'a>(&'a self, _: &'a [MemberAccount]) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async { Err(SendError::Refused("the list of accounts is not set up")) })
    }
}

const NO_LOOKUP: SendError = SendError::Refused("the membership lookup is not set up");

impl MemberLookup for NotSetUp {
    fn find<'a>(&'a self, _: &'a SecretString) -> Boxed<'a, Result<Option<String>, SendError>> {
        Box::pin(async { Err(NO_LOOKUP) })
    }

    fn existing<'a>(&'a self, _: &'a [String]) -> Boxed<'a, Result<Existing, SendError>> {
        Box::pin(async { Err(NO_LOOKUP) })
    }

    fn display_name<'a>(&'a self, _: &'a str) -> Boxed<'a, Result<Option<String>, SendError>> {
        Box::pin(async { Err(NO_LOOKUP) })
    }

    fn linked<'a>(&'a self, _: &'a [Id<UserMarker>]) -> Boxed<'a, Result<Vec<Linked>, SendError>> {
        Box::pin(async { Err(NO_LOOKUP) })
    }
}

/// What a nonce belongs to. Discord drops a message whose nonce it saw in the last minutes, so no
/// two kinds may share one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NonceFor {
    Request = 0,
    SecondAccount = 1,
    RoleLog = 2,
    /// Also verification's alerts that were held back.
    DeletedMeanwhile = 3,
    LeftUnsure = 4,
    ReadBack = 5,
}

/// The same for every try at one message, and different for one that gets the same `id` after the
/// database was replaced. `at` must stay the same too.
#[must_use]
pub const fn nonce(kind: NonceFor, at: i64, id: i64) -> u64 {
    // Below 2^53, because JSON readers may lose digits above that.
    ((kind as u64) << 50)
        | ((at.cast_unsigned() & 0x7fff_ffff) << 19)
        | (id.cast_unsigned() & 0x7_ffff)
}

/// Whether something was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum Sent {
    Yes,
    /// Practice mode is on, so the bot only recorded it.
    Practice,
}

/// The real senders. `Outbound` takes them and keeps them private.
#[derive(Clone)]
pub struct Senders {
    pub direct_messages: Arc<dyn DirectMessages>,
    pub channels: Arc<dyn ChannelMessages>,
    pub mail: Arc<dyn MailSender>,
    pub accounts: Arc<dyn AccountList>,
    pub roles: Arc<dyn RoleChanges>,
    pub nicknames: Arc<dyn Nicknames>,
    pub officers: Arc<dyn OfficerNotices>,
}

/// The only way for a feature to change anything outside the bot.
#[derive(Clone)]
pub struct Outbound {
    senders: Senders,
    /// Shared by all copies.
    practice_mode: Arc<AtomicBool>,
    store: Store,
    clock: Arc<dyn Clock>,
    officer_channel: Option<Arc<OfficerChannel>>,
}

impl fmt::Debug for Outbound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Outbound")
            .field("practice_mode", &self.is_practicing())
            .finish_non_exhaustive()
    }
}

impl Outbound {
    #[must_use]
    pub fn new(senders: Senders, practice_mode: bool, store: Store, clock: Arc<dyn Clock>) -> Self {
        Self {
            senders,
            practice_mode: Arc::new(AtomicBool::new(practice_mode)),
            store,
            clock,
            officer_channel: None,
        }
    }

    #[must_use]
    pub fn is_practicing(&self) -> bool {
        self.practice_mode.load(Ordering::SeqCst)
    }

    /// Nothing new goes out any more until the bot restarts. What Discord or the email service is
    /// being asked at this moment still does.
    pub fn practice_from_now_on(&self) {
        self.practice_mode.store(true, Ordering::SeqCst);
    }

    /// Holds officer notices back while this channel is not known to be private.
    #[must_use]
    pub fn with_officer_channel(mut self, channel: Arc<OfficerChannel>) -> Self {
        self.officer_channel = Some(channel);
        self
    }

    pub(crate) const fn officer_channel(&self) -> Option<&Arc<OfficerChannel>> {
        self.officer_channel.as_ref()
    }

    /// Resolves when officer notices that were held back may go out. Only one job can wait for it.
    pub async fn officer_channel_opened(&self) {
        match &self.officer_channel {
            Some(channel) => channel.opened().await,
            None => std::future::pending().await,
        }
    }

    /// Says in practice mode what would go wrong for real. It only reads.
    async fn rehearse(&self, change: RoleChange) {
        if self.is_practicing()
            && change.action == RoleAction::Add
            && let Err(error) = self.senders.roles.check(change.role).await
        {
            tracing::warn!("practice mode: this role would not be given: {error}");
        }
    }

    /// Every sending goes through here, so that practice mode cannot be forgotten. In practice
    /// mode the sender is not even called.
    async fn send<'a>(
        &self,
        what: &'static str,
        send: impl FnOnce() -> Boxed<'a, Result<(), SendError>>,
    ) -> Result<Sent, SendError> {
        let sent = if self.is_practicing() {
            Err(PRACTICE_MODE_ON)
        } else {
            send().await
        };
        if sent == Err(PRACTICE_MODE_ON) {
            tracing::info!("practice mode: would send {what}");
            return Ok(Sent::Practice);
        }
        sent.map(|()| Sent::Yes)
    }

    pub async fn direct_message(
        &self,
        to: Id<UserMarker>,
        message: &Outgoing,
    ) -> Result<Sent, SendError> {
        self.send("a direct message", || {
            self.senders.direct_messages.send(to, message)
        })
        .await
    }

    /// Posts a message that everyone in the channel sees, as a reply if `reply_to` is set.
    pub async fn post(
        &self,
        channel: Id<ChannelMarker>,
        reply_to: Option<Id<MessageMarker>>,
        message: &Outgoing,
    ) -> Result<Sent, SendError> {
        self.send("a channel message", || {
            self.senders.channels.post(channel, reply_to, message, None)
        })
        .await
    }

    /// Like [`Self::post`], but if Discord's answer is lost, trying again within a few minutes with
    /// the same `marker` does not post it twice.
    pub async fn post_once(
        &self,
        channel: Id<ChannelMarker>,
        reply_to: Option<Id<MessageMarker>>,
        message: &Outgoing,
        marker: u64,
    ) -> Result<Sent, SendError> {
        self.send("a channel message", || {
            let channels = &self.senders.channels;
            channels.post(channel, reply_to, message, Some(marker))
        })
        .await
    }

    /// Starts a public thread from a message, or finds the one it has. Returns `None` in practice
    /// mode. Trying again never makes a second one.
    pub async fn open_thread(
        &self,
        channel: Id<ChannelMarker>,
        message: Id<MessageMarker>,
        name: &str,
    ) -> Result<Option<Id<ChannelMarker>>, SendError> {
        let id = OnceLock::new();
        let _ = self
            .send("a new thread", || {
                Box::pin(async {
                    let channels = &self.senders.channels;
                    let _ = id.set(channels.open_thread(channel, message, name).await?);
                    Ok(())
                })
            })
            .await?;
        Ok(id.into_inner())
    }

    /// Whether the bot can answer in threads of this channel. It only reads, so it also works in
    /// practice mode.
    pub async fn check_channel(&self, channel: Id<ChannelMarker>) -> Result<(), SendError> {
        self.senders.channels.check_access(channel).await
    }

    pub async fn mail(&self, mail: &Mail) -> Result<Sent, SendError> {
        self.send("an email", || self.senders.mail.send(mail)).await
    }

    /// Tells the website which accounts its members have. At most 50 at a time.
    pub async fn save_accounts(&self, accounts: &[MemberAccount]) -> Result<Sent, SendError> {
        self.send("members' Discord accounts to the website", || {
            self.senders.accounts.save(accounts)
        })
        .await
    }

    pub async fn set_nickname(
        &self,
        member: Id<UserMarker>,
        name: &str,
    ) -> Result<Sent, SendError> {
        self.send("a nickname change", || {
            self.senders.nicknames.set(member, name)
        })
        .await
    }

    /// Fails with [`HELD_BACK`] while others than officers may see the channel. Keep the notice then,
    /// and try again later.
    pub async fn officer_notice(&self, message: &Outgoing) -> Result<Sent, SendError> {
        Ok(match self.post_notice(message, None).await? {
            Some(_) => Sent::Yes,
            None => Sent::Practice,
        })
    }

    /// An officer notice that must not come twice, or may have to be changed later. Returns its ID,
    /// or `None` in practice mode. If Discord's answer is lost, trying again within a few minutes
    /// with the same `marker` does not post it twice.
    pub async fn officer_question(
        &self,
        message: &Outgoing,
        marker: u64,
    ) -> Result<Option<Id<MessageMarker>>, SendError> {
        self.post_notice(message, Some(marker)).await
    }

    async fn post_notice(
        &self,
        message: &Outgoing,
        marker: Option<u64>,
    ) -> Result<Option<Id<MessageMarker>>, SendError> {
        let id = OnceLock::new();
        let _ = self
            .send("an officer notice", || {
                Box::pin(async {
                    let channel = self.officer_channel.as_ref();
                    if channel.is_some_and(|channel| !channel.is_open()) {
                        return Err(HELD_BACK);
                    }
                    let posted = self.senders.officers.notify(message, marker).await;
                    if let Some(channel) = channel {
                        channel.note_post(posted.err());
                    }
                    let _ = id.set(posted?);
                    Ok(())
                })
            })
            .await?;
        Ok(id.into_inner())
    }

    /// This is not held back: use it only to take text away, as after a deletion.
    pub async fn edit_officer_notice(
        &self,
        notice: Id<MessageMarker>,
        message: &Outgoing,
    ) -> Result<Sent, SendError> {
        self.send("a change to an officer notice", || {
            self.senders.officers.edit(notice, message)
        })
        .await
    }

    /// Whether the bot may give out this role and is able to. It only reads, so it also works in
    /// practice mode.
    pub async fn check_role(&self, role: Id<RoleMarker>) -> Result<(), SendError> {
        self.senders.roles.check(role).await
    }

    /// Changes a role and records it in `role_log`, before and after.
    pub async fn change_role(&self, change: RoleChange) -> Result<Sent, SendError> {
        let (at, status) = (self.clock.now(), self.first_status());
        let id = self
            .store
            .call(move |db| log_role_change(db, change, at, status))
            .await
            .map_err(Failure::from)?;
        self.logged_role_change(change, id, &mut false).await
    }

    /// The same, but only if the change is still `due` when its log entry is written, in one
    /// transaction. Otherwise nothing happens, and it returns `None`.
    pub async fn change_role_if(
        &self,
        change: RoleChange,
        due: fn(&Connection, Id<UserMarker>) -> rusqlite::Result<bool>,
    ) -> Result<Option<Sent>, SendError> {
        let due = move |db: &Connection| due(db, change.member);
        self.try_role_change(change, due, &mut false).await
    }

    /// The same. Also sets `touched` if the role may have changed, which an error alone does not
    /// say: Discord's answer can get lost.
    pub(crate) async fn try_role_change(
        &self,
        change: RoleChange,
        due: impl FnOnce(&Connection) -> rusqlite::Result<bool> + Send + 'static,
        touched: &mut bool,
    ) -> Result<Option<Sent>, SendError> {
        let (at, status) = (self.clock.now(), self.first_status());
        let logged = self.store.call(move |db| {
            let tx = db.transaction()?;
            if !due(&tx)? {
                return Ok(None);
            }
            let id = log_role_change(&tx, change, at, status)?;
            tx.commit()?;
            Ok(Some(id))
        });
        match logged.await.map_err(Failure::from)? {
            Some(id) => self.logged_role_change(change, id, touched).await.map(Some),
            None => Ok(None),
        }
    }

    /// What the role log says until a change is over, and for good if the bot stops before that. In
    /// practice mode nothing can happen, so nobody has to check it.
    fn first_status(&self) -> &'static str {
        if self.is_practicing() {
            "practice"
        } else {
            "started"
        }
    }

    async fn logged_role_change(
        &self,
        change: RoleChange,
        id: i64,
        touched: &mut bool,
    ) -> Result<Sent, SendError> {
        self.rehearse(change).await;
        let result = self
            .send("a role change", || {
                let roles = &self.senders.roles;
                roles.change(change, &self.practice_mode)
            })
            .await;
        *touched |= !matches!(result, Ok(Sent::Practice) | Err(SendError::Refused(_)));
        let status = match result {
            Ok(Sent::Yes) => "done",
            Ok(Sent::Practice) => "practice",
            Err(_) => "failed",
        };
        // The entry may have been deleted meanwhile, and its ID used again for someone else.
        let update = "UPDATE role_log SET status = ?1 WHERE id = ?2 AND discord_id = ?3";
        let member = change.member.get().cast_signed();
        let logged = self
            .store
            .call(move |db| db.execute(update, params![status, id, member]))
            .await;
        if let Err(error) = logged {
            // The change itself is over, so report that and not this.
            tracing::error!("a role change could not be marked {status}: {error}");
        }
        result
    }
}

fn log_role_change(
    db: &Connection,
    change: RoleChange,
    at: i64,
    status: &str,
) -> rusqlite::Result<i64> {
    let action = match change.action {
        RoleAction::Add => "add",
        RoleAction::Remove => "remove",
    };
    db.execute(
        "INSERT INTO role_log (at, discord_id, role_id, action, reason, status)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            at,
            change.member.get().cast_signed(),
            change.role.get().cast_signed(),
            action,
            change.reason,
            status
        ],
    )?;
    Ok(db.last_insert_rowid())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tls_implementation_is_picked() {
        install_tls();
        assert!(rustls::crypto::CryptoProvider::get_default().is_some());
    }

    #[tokio::test]
    async fn plain_http_is_refused_before_connecting() {
        let request = client().unwrap().get("http://127.0.0.1:9/").send();
        let error = request.await.unwrap_err();
        assert!(error.is_builder(), "{error:?}");
    }

    #[tokio::test]
    async fn an_answer_without_a_length_is_limited_and_must_be_complete() {
        const END: &str = "0\r\n\r\n";
        let cases = [
            ("4\r\n5678\r\n", END, Some(b"12345678".to_vec())),
            ("5\r\n56789\r\n", END, None),
            ("4\r\n5678\r\n", "", None),
        ];
        for (second, end, expected) in cases {
            let answer = format!(
                "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n4\r\n1234\r\n{second}{end}"
            );
            let (url, _) = crate::testing::http::raw(answer).await;
            let client = crate::testing::http::client();
            let response = client.get(url).send().await.unwrap();
            assert_eq!(response.content_length(), None);
            assert_eq!(
                read_answer(response, 8).await,
                expected,
                "{second:?} {end:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_service_that_is_not_set_up_says_so() {
        let mail = Mail {
            to: "a@example.com".into(),
            subject: String::new(),
            text: "".into(),
            idempotency_key: String::new(),
        };
        let error = MailSender::send(&NotSetUp, &mail).await.unwrap_err();
        assert_eq!(error.to_string(), "email is not set up");
        assert_eq!(NotSetUp.find(&mail.to).await, Err(NO_LOOKUP));
        assert_eq!(NotSetUp.existing(&[]).await, Err(NO_LOOKUP));
        assert_eq!(NotSetUp.display_name("m-1").await, Err(NO_LOOKUP));
    }
}
