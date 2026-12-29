//! Tells officers when a service stops working, without repeating itself.

use super::messages;
use crate::{
    Boxed,
    error::{Failure, SendError},
    features::Context,
    health::{PATIENCE, Use},
    officer_channel::HELD_BACK,
    outbound::{
        AccountList, Existing, Linked, Mail, MailSender, MemberAccount, MemberLookup, NOT_SENT,
        Sent,
    },
    store::Store,
};
use rusqlite::params;
use secrecy::SecretString;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, PoisonError},
};
use twilight_model::id::{Id, marker::UserMarker};

const HOUR: i64 = 60 * 60;
/// While something keeps failing, officers hear about it again this often.
const REPEAT: i64 = 24 * HOUR;
/// When something fails, recovers and fails again, they hear about it at most this often.
const QUIET: i64 = HOUR;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Service {
    Discord,
    People,
    Email,
    Database,
    Membership,
    MembershipCheck,
    MemberName,
    Accounts,
    Dashboard,
    MemberRole,
    BuilderRole,
    MentorRole,
    MembershipList,
    LaunchpadList,
    ServerList,
    Threads,
}

impl Service {
    const ALL: [Self; 16] = [
        Self::Discord,
        Self::People,
        Self::Email,
        Self::Database,
        Self::Membership,
        Self::MembershipCheck,
        Self::MemberName,
        Self::Accounts,
        Self::Dashboard,
        Self::MemberRole,
        Self::BuilderRole,
        Self::MentorRole,
        Self::MembershipList,
        Self::LaunchpadList,
        Self::ServerList,
        Self::Threads,
    ];

    /// How it is named to officers and in the database.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Discord => "Discord",
            Self::People => "Reading the server's members",
            Self::Email => "Email",
            Self::Database => "The bot's database",
            Self::Membership => "The website's membership lookup",
            Self::MembershipCheck => "The website's check for lapsed memberships",
            Self::MemberName => "The website's name lookup",
            Self::Accounts => "The website's list of Discord accounts",
            Self::Dashboard => "The officer dashboard",
            Self::MemberRole => "The Member role",
            Self::BuilderRole => "The Launchpad builder role",
            Self::MentorRole => "The Launchpad mentor role",
            Self::MembershipList => "The membership list",
            Self::LaunchpadList => "The Launchpad list",
            Self::ServerList => "The list of people in the server",
            Self::Threads => "Answering mentions in threads",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trouble {
    /// Fixed text, so it cannot hold anything private.
    pub text: &'static str,
    /// It will not pass by itself.
    pub lasting: bool,
    pub question: Option<Question>,
}

/// A list that looks wrong, for officers to confirm.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    /// The action of the button that says it is right.
    pub accept: String,
    /// How many people would then be put up for review, or count as having left the server.
    pub people: i64,
}

/// What was last seen of each service. Anything may note a result; [`Alerts::report`] tells
/// officers later.
#[derive(Debug, Default)]
pub struct Signals {
    /// What officers have not been told about yet.
    new: Mutex<BTreeMap<Service, Option<Trouble>>>,
    uses: Mutex<BTreeMap<Service, Use>>,
}

impl Signals {
    fn set(&self, service: Service, trouble: Option<Trouble>) {
        let lasting = trouble.as_ref().map(|trouble| trouble.lasting);
        let mut uses = self.uses.lock().unwrap_or_else(PoisonError::into_inner);
        let before = uses.get(&service).copied();
        uses.insert(service, Use::again(before, lasting));
        drop(uses);
        self.new
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(service, trouble);
    }

    /// The services among these that were used since the bot started.
    fn used(&self, services: &[Service]) -> Vec<Use> {
        let uses = self.uses.lock().unwrap_or_else(PoisonError::into_inner);
        let used = services.iter().filter_map(|service| uses.get(service));
        used.copied().collect()
    }

    /// Whether the last use of any of these worked. `None` before the first one.
    pub fn last_worked(&self, services: &[Service]) -> Option<bool> {
        let used = self.used(services).into_iter();
        used.max_by_key(|one| one.last).map(Use::works)
    }

    /// Whether all of these worked the last time. `None` before the first use of any.
    pub fn all_work(&self, services: &[Service]) -> Option<bool> {
        let used = self.used(services);
        (!used.is_empty()).then(|| used.into_iter().all(Use::works))
    }

    pub fn works(&self, service: Service) {
        self.set(service, None);
    }

    pub fn trouble(&self, service: Service, trouble: Trouble) {
        self.set(service, Some(trouble));
    }

    pub fn note<T>(&self, service: Service, result: &Result<T, SendError>) {
        match result {
            Ok(_) => self.works(service),
            // One person's setting, not a fault.
            Err(SendError::Closed) => {}
            // Not a fault of the service. The log and the health check report it.
            Err(error) if *error == HELD_BACK => {}
            Err(error) => self.trouble(
                service,
                Trouble {
                    text: Failure::from(*error).0,
                    lasting: error.is_lasting(),
                    question: None,
                },
            ),
        }
    }

    /// Puts back what officers could not be told yet, unless something newer is known.
    fn put_back(&self, service: Service, trouble: Option<Trouble>) {
        self.new
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(service)
            .or_insert(trouble);
    }

    fn take(&self) -> BTreeMap<Service, Option<Trouble>> {
        std::mem::take(&mut *self.new.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Notes how a service answers the other features.
pub struct Watched<T: ?Sized> {
    pub inner: Arc<T>,
    pub signals: Arc<Signals>,
}

impl MailSender for Watched<dyn MailSender> {
    fn send<'a>(&'a self, mail: &'a Mail) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            let result = self.inner.send(mail).await;
            self.signals.note(Service::Email, &result);
            result
        })
    }
}

impl AccountList for Watched<dyn AccountList> {
    fn save<'a>(&'a self, accounts: &'a [MemberAccount]) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            let result = self.inner.save(accounts).await;
            self.signals.note(Service::Accounts, &result);
            result
        })
    }
}

impl MemberLookup for Watched<dyn MemberLookup> {
    fn find<'a>(&'a self, email: &'a SecretString) -> Boxed<'a, Result<Option<String>, SendError>> {
        Box::pin(async move {
            let result = self.inner.find(email).await;
            self.signals.note(Service::Membership, &result);
            result
        })
    }

    fn existing<'a>(&'a self, ids: &'a [String]) -> Boxed<'a, Result<Existing, SendError>> {
        Box::pin(async move {
            let result = self.inner.existing(ids).await;
            self.signals.note(Service::MembershipCheck, &result);
            result
        })
    }

    fn display_name<'a>(&'a self, id: &'a str) -> Boxed<'a, Result<Option<String>, SendError>> {
        Box::pin(async move {
            let result = self.inner.display_name(id).await;
            self.signals.note(Service::MemberName, &result);
            result
        })
    }

    fn linked<'a>(
        &'a self,
        accounts: &'a [Id<UserMarker>],
    ) -> Boxed<'a, Result<Vec<Linked>, SendError>> {
        // Not noted: the website may not have this question yet, and the bot asks again later.
        self.inner.linked(accounts)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct History {
    failing_since: Option<i64>,
    /// When officers were last told, and of which problem.
    alerted_at: Option<i64>,
    problem: Option<String>,
}

impl History {
    /// Whether officers know about the failure that is going on now.
    fn reported(&self) -> bool {
        self.failing_since
            .is_some_and(|since| self.alerted_at >= Some(since))
    }

    fn is_due(&self, trouble: &Trouble, since: i64, now: i64) -> bool {
        // Another lasting problem needs something else done, so it does not wait a day.
        let known = !trouble.lasting || self.problem.as_deref() == Some(trouble.text);
        let wait = if self.reported() && known {
            REPEAT
        } else {
            QUIET
        };
        (trouble.lasting || now - since >= PATIENCE.as_secs().cast_signed())
            && self.alerted_at.is_none_or(|at| now - at >= wait)
    }
}

/// What officers were told. Kept in memory too, because the database itself can fail.
#[derive(Debug, Default)]
pub struct Alerts {
    known: Option<BTreeMap<Service, History>>,
    /// Put back because the notice was certainly not sent, and already logged.
    waiting: BTreeSet<Service>,
    /// Work again, but practice mode kept officers from being told.
    solved: BTreeSet<Service>,
    /// Not set up, so an earlier failure of it is over.
    unused: Option<Service>,
}

impl Alerts {
    /// Does not count this service as failing, whatever happened before the start.
    pub const fn leave_out(&mut self, service: Service) {
        self.unused = Some(service);
    }

    /// Tells officers about new failures, long ones and recoveries.
    pub async fn report(&mut self, signals: &Signals, context: &Context) {
        if self.known.is_none() {
            // On an error, try to read it again next time.
            self.known = load(&context.store).await.ok();
        }
        let now = context.clock.now();
        for (service, trouble) in signals.take() {
            let known = self.known.get_or_insert_default();
            let before = known.get(&service).cloned().unwrap_or_default();
            let mut after = before.clone();
            let message = match &trouble {
                Some(trouble) => {
                    self.solved.remove(&service);
                    let since = *after.failing_since.get_or_insert(now);
                    if !self.waiting.remove(&service) {
                        tracing::warn!(service = service.name(), "{}", trouble.text);
                    }
                    before
                        .is_due(trouble, since, now)
                        .then(|| messages::alert(service, trouble))
                }
                None => {
                    after.failing_since = None;
                    before.reported().then(|| messages::recovered(service))
                }
            };
            if let Some(message) = message {
                match (context.outbound.officer_notice(&message).await, &trouble) {
                    (Ok(Sent::Yes), Some(trouble)) => {
                        after.alerted_at = Some(now);
                        after.problem = Some(trouble.text.to_owned());
                    }
                    // Officers still believe that it fails, so tell them after practice mode.
                    (Ok(Sent::Practice), None) => {
                        self.solved.insert(service);
                        continue;
                    }
                    // In practice mode, officers were not told anything.
                    (Ok(_), _) => {}
                    (Err(error @ (HELD_BACK | NOT_SENT)), _) => {
                        // The officer channel logs the other one itself.
                        if error == NOT_SENT {
                            tracing::error!("officers could not be told about a failure: {error}");
                        }
                        signals.put_back(service, trouble.clone());
                        if trouble.is_none() {
                            continue;
                        }
                        self.waiting.insert(service);
                    }
                    (Err(error), _) => {
                        tracing::error!("officers could not be told about a failure: {error}");
                        // Keep that they do not know, or that they were not told of the recovery.
                        if trouble.is_none() {
                            signals.put_back(service, None);
                            continue;
                        }
                    }
                }
            }
            if after != before {
                known.insert(service, after.clone());
                if let Err(error) = save(&context.store, service, after).await {
                    tracing::error!("an alert could not be recorded: {error}");
                }
            }
        }
    }

    /// Lets the next alert about this service go out at once: an officer answered the last one.
    pub async fn answered(&mut self, service: Service, store: &Store) -> Result<(), Failure> {
        if self.known.is_none() {
            self.known = Some(load(store).await?);
        }
        let Some(history) = self.known.get_or_insert_default().get_mut(&service) else {
            return Ok(());
        };
        history.alerted_at = None;
        save(store, service, history.clone()).await
    }

    /// The services that are failing now.
    pub fn failing(&self) -> Vec<Service> {
        let known = self.known.iter().flatten();
        known
            .filter(|(service, history)| {
                history.failing_since.is_some()
                    && !self.solved.contains(service)
                    && self.unused != Some(**service)
            })
            .map(|(service, _)| *service)
            .collect()
    }
}

async fn load(store: &Store) -> Result<BTreeMap<Service, History>, Failure> {
    let rows: Vec<(String, History)> = store
        .call(|db| {
            db.prepare("SELECT service, failing_since, alerted_at, problem FROM roles_alerts")?
                .query_map([], |row| {
                    let history = History {
                        failing_since: row.get(1)?,
                        alerted_at: row.get(2)?,
                        problem: row.get(3)?,
                    };
                    Ok((row.get(0)?, history))
                })?
                .collect()
        })
        .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(name, history)| {
            let service = Service::ALL.into_iter().find(|one| one.name() == name)?;
            Some((service, history))
        })
        .collect())
}

async fn save(store: &Store, service: Service, history: History) -> Result<(), Failure> {
    store
        .call(move |db| {
            db.execute(
                "INSERT OR REPLACE INTO roles_alerts (service, failing_since, alerted_at, problem)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    service.name(),
                    history.failing_since,
                    history.alerted_at,
                    history.problem
                ],
            )
        })
        .await?;
    Ok(())
}
