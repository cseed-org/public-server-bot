//! Launchpad roles, removal review and the officer channel.

mod alerts;
mod dashboard;
mod left;
mod messages;
mod officers;
mod review;
mod state;
mod status;
#[cfg(test)]
mod tests;

use super::{Context, Feature, Incoming, Registry, ThreadAlert, officer_command};
use crate::{
    Boxed,
    config::Reader,
    error::{Failure, SendError},
    officer_channel::{Audience, HELD_BACK},
    outbound::{NOT_SENT, NonceFor, Sent, nonce},
};
use alerts::{Alerts, Service, Signals, Watched};
use dashboard::Dashboard;
use state::{List, LogEntry, Posted};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use twilight_model::{
    application::command::{Command, CommandOption, CommandOptionType},
    gateway::Intents,
    id::{
        Id,
        marker::{ChannelMarker, GenericMarker, MessageMarker, RoleMarker, UserMarker},
    },
};

pub(crate) use messages::{FAILED, private_text};

pub const NAME: &str = "roles";

pub const MIGRATIONS: &[&str] = &[
    include_str!("0001_requests.sql"),
    include_str!("0002_left.sql"),
    include_str!("0003_membership_reviews.sql"),
];

const TICK: Duration = Duration::from_secs(60);
const LAUNCHPAD_EVERY: i64 = 10 * 60;
const ROLE_CHECK_EVERY: i64 = 60 * 60;
const HOUR: i64 = 60 * 60;
const DAY: i64 = 24 * HOUR;
const REVIEW_EVERY: i64 = DAY;
const REVIEW_RETRY: i64 = 60 * 60;
/// Sooner after an officer confirmed a list, because that counts for an hour.
const CONFIRMED_RETRY: i64 = 10 * 60;
/// Questions to officers sent in one tick, so that a long list does not flood the channel.
const POSTS: i64 = 5;
/// For all the lookups of the names in one role log message.
const NAMES_WITHIN: Duration = Duration::from_secs(2);

const SETTINGS: [&str; 10] = [
    "ROLES_MEMBER_ID",
    "ROLES_BUILDER_ID",
    "ROLES_MENTOR_ID",
    "ROLES_OFFICER_ID",
    "ROLES_OFFICER_CHANNEL_ID",
    VIEWERS,
    "ROLES_DASHBOARD_URL",
    "ROLES_DASHBOARD_TOKEN_FILE",
    "ROLES_ACCESS_ID_FILE",
    "ROLES_ACCESS_SECRET_FILE",
];

/// The only optional one: roles and people besides officers who may see the officer channel.
const VIEWERS: &str = "ROLES_OFFICER_CHANNEL_VIEWERS";

/// The feature is off while none of its settings is there, and needs all of them otherwise, except
/// for [`VIEWERS`].
pub fn register(reader: &mut Reader<'_>, registry: &mut Registry) {
    if SETTINGS.iter().all(|name| reader.text(name).is_none()) {
        return;
    }
    let member = reader.id("ROLES_MEMBER_ID");
    let builder = reader.id("ROLES_BUILDER_ID");
    let mentor = reader.id("ROLES_MENTOR_ID");
    let officer = reader.id("ROLES_OFFICER_ID");
    let channel = reader.id("ROLES_OFFICER_CHANNEL_ID");
    let mut allowed = viewers(reader);
    let url = reader.text("ROLES_DASHBOARD_URL");
    if !url.as_ref().is_some_and(|url| is_origin(url)) {
        let problem = "must be the dashboard's address, such as https://dashboard.example.com";
        reader.problem("ROLES_DASHBOARD_URL", problem);
    }
    let token = reader.secret("ROLES_DASHBOARD_TOKEN_FILE");
    let access_id = reader.secret("ROLES_ACCESS_ID_FILE");
    let access_secret = reader.secret("ROLES_ACCESS_SECRET_FILE");
    let (Some(member), Some(builder), Some(mentor), Some(officer), Some(channel)) =
        (member, builder, mentor, officer, channel)
    else {
        return;
    };
    // Mixing them up could make every builder an officer.
    if BTreeSet::from([member, builder, mentor, officer]).len() < 4 {
        reader.problem("ROLES_OFFICER_ID", "and the other roles must all differ");
    }
    let everyone = reader.text("DISCORD_GUILD_ID");
    let is_everyone = |id: &Id<GenericMarker>| everyone.as_ref() == Some(&id.to_string());
    let never = vec![member, builder, mentor];
    if allowed
        .iter()
        .any(|id| never.contains(&id.cast()) || is_everyone(id))
    {
        let problem = "must not name everyone or the Member, Builder or Mentor role";
        reader.problem(VIEWERS, problem);
    }
    allowed.push(officer.cast());
    let (Some(url), Some(token), Some(access_id), Some(access_secret)) =
        (url, token, access_id, access_secret)
    else {
        return;
    };
    let Ok(client) = registry.services.client() else {
        reader.problem("ROLES_DASHBOARD_URL", "cannot be used: HTTPS does not work");
        return;
    };
    registry.officer_channel = Some(channel);
    registry.officer_role = Some(officer);
    registry.officer_audience = Audience { allowed, never };
    let settings = Settings {
        member,
        builder,
        mentor,
        officer,
        channel,
    };
    let dashboard = Dashboard {
        client,
        url: registry.services.url(url.trim_end_matches('/')),
        token,
        access_id,
        access_secret,
    };
    registry.dashboard = Some(dashboard.clone());
    let mut roles = Roles::new(settings, dashboard);
    if registry.account_list.is_none() {
        roles.alerts.get_mut().leave_out(Service::Accounts);
    }
    let signals = &roles.signals;
    registry.mail = registry.mail.take().map(|inner| {
        let signals = signals.clone();
        Arc::new(Watched { inner, signals }) as _
    });
    registry.member_lookup = registry.member_lookup.take().map(|inner| {
        let signals = signals.clone();
        Arc::new(Watched { inner, signals }) as _
    });
    registry.account_list = registry.account_list.take().map(|inner| {
        let signals = signals.clone();
        Arc::new(Watched { inner, signals }) as _
    });
    registry.thread_alert = Some(thread_alert(signals.clone()));
    registry
        .features
        .push(Arc::new(RolesFeature(Arc::new(roles))));
}

/// IDs with commas between them, or none.
fn viewers(reader: &mut Reader<'_>) -> Vec<Id<GenericMarker>> {
    let Some(list) = reader.text(VIEWERS) else {
        return vec![];
    };
    let ids = list.split(',').map(|id| id.trim().parse().ok());
    ids.collect::<Option<_>>().unwrap_or_else(|| {
        reader.problem(
            VIEWERS,
            "must be Discord IDs, digits only, with commas between them",
        );
        vec![]
    })
}

fn thread_alert(signals: Arc<Signals>) -> ThreadAlert {
    Arc::new(move |result| signals.note(Service::Threads, result))
}

fn is_origin(url: &str) -> bool {
    let host = url.trim_end_matches('/').strip_prefix("https://");
    host.is_some_and(|host| {
        !host.is_empty()
            && host
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".-:".contains(&byte))
    })
}

#[derive(Clone, Copy, Debug)]
struct Settings {
    member: Id<RoleMarker>,
    builder: Id<RoleMarker>,
    mentor: Id<RoleMarker>,
    officer: Id<RoleMarker>,
    channel: Id<ChannelMarker>,
}

/// When the jobs that run after every start last ran.
#[derive(Debug, Default)]
struct LastRuns {
    launchpad: Option<i64>,
    role_check: Option<i64>,
    forget_left: Option<i64>,
}

struct Roles {
    settings: Settings,
    dashboard: Dashboard,
    signals: Arc<Signals>,
    alerts: tokio::sync::Mutex<Alerts>,
    last_runs: Mutex<LastRuns>,
    waiting: Mutex<Waiting>,
    left_trouble: Mutex<left::Trouble>,
    /// Held while deleted people are taken out of messages, so that officers hear only once about
    /// what they have to delete by hand.
    deletions: tokio::sync::Mutex<()>,
    /// Held while one message is changed, by a decision or to take a deleted person out, so that a
    /// decision never puts a name back. Taken after `deletions`, and for one message at a time:
    /// officers wait for it.
    edits: tokio::sync::Mutex<()>,
    /// Questions to officers whether to delete someone's data that were answered with a press. The
    /// IDs are of messages, not people.
    pressed: Mutex<BTreeSet<Id<MessageMarker>>>,
}

/// Launchpad roles that the bot does not try to give again before this time: Discord refused, or
/// practice mode is on and the bot has noted it once.
type Waiting = BTreeMap<(Id<UserMarker>, Id<RoleMarker>), i64>;

struct RolesFeature(Arc<Roles>);

impl Feature for RolesFeature {
    fn name(&self) -> &'static str {
        NAME
    }

    /// Joins and leaves.
    fn intents(&self) -> Intents {
        Intents::GUILD_MEMBERS
    }

    fn commands(&self) -> Vec<Command> {
        let person = CommandOption {
            autocomplete: None,
            channel_types: None,
            choices: None,
            description: "The person, or their Discord ID if they left".to_owned(),
            description_localizations: None,
            file_types: None,
            kind: CommandOptionType::User,
            max_length: None,
            max_value: None,
            min_length: None,
            min_value: None,
            name: "person".to_owned(),
            name_localizations: None,
            options: None,
            required: Some(true),
        };
        vec![
            officer_command(
                officers::SUMMARY,
                "What the bot did today, or would have done in practice mode",
                vec![],
            ),
            officer_command(
                officers::FORGET,
                "Delete what the bot stores about a person",
                vec![person],
            ),
        ]
    }

    fn handle<'a>(
        &'a self,
        incoming: Incoming,
        context: &'a Context,
    ) -> Boxed<'a, Result<(), Failure>> {
        Box::pin(async move {
            match incoming {
                Incoming::Interaction(press) => self.0.interaction(&press, context).await,
                Incoming::MemberJoined(joined) => {
                    self.0.member_joined(joined.member.user.id, context).await
                }
                Incoming::MemberLeft(left) => self.0.member_left(left.user.id, context).await,
                Incoming::MemberUpdated(_) | Incoming::Mention(_) => Ok(()),
            }
        })
    }

    fn tasks(&self, context: &Context) -> Vec<Boxed<'static, ()>> {
        let (roles, context) = (self.0.clone(), context.clone());
        // Apart from the rest, because asking Discord about many people can take minutes.
        let (roles_left, context_left) = (roles.clone(), context.clone());
        let left = async move {
            loop {
                roles_left.look_after_left(&context_left).await;
                tokio::time::sleep(TICK).await;
            }
        };
        let (roles_status, context_status) = (roles.clone(), context.clone());
        let status = async move { roles_status.report_status(&context_status).await };
        vec![
            Box::pin(left),
            Box::pin(status),
            Box::pin(async move {
                loop {
                    roles.tick(&context).await;
                    tokio::select! {
                        () = tokio::time::sleep(TICK) => {}
                        () = context.outbound.officer_channel_opened() => {}
                    }
                }
            }),
        ]
    }
}

impl Roles {
    fn new(settings: Settings, dashboard: Dashboard) -> Self {
        Self {
            settings,
            dashboard,
            signals: Arc::default(),
            alerts: tokio::sync::Mutex::default(),
            last_runs: Mutex::default(),
            waiting: Mutex::default(),
            left_trouble: Mutex::default(),
            deletions: tokio::sync::Mutex::default(),
            edits: tokio::sync::Mutex::default(),
            pressed: Mutex::default(),
        }
    }

    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Forgets what the bot remembers about this person outside the database.
    fn stop_waiting(&self, person: Id<UserMarker>) {
        self.waiting().retain(|(waiting, _), _| *waiting != person);
    }

    /// Whether a job is due, noting that it runs now if so.
    fn starts(&self, job: fn(&mut LastRuns) -> &mut Option<i64>, every: i64, now: i64) -> bool {
        let mut runs = self
            .last_runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let last = job(&mut runs);
        let due = last.is_none_or(|last| now - last >= every);
        if due {
            *last = Some(now);
        }
        due
    }

    /// Does everything that is due. One failure does not stop the rest.
    async fn tick(&self, context: &Context) {
        let now = context.clock.now();
        self.signals.works(Service::Database);
        if self.starts(|runs| &mut runs.role_check, ROLE_CHECK_EVERY, now) {
            self.check_roles(context).await;
        }
        let mut results = Vec::new();
        if self.starts(|runs| &mut runs.launchpad, LAUNCHPAD_EVERY, now) {
            results.push(self.give_launchpad_roles(context).await);
        }
        results.push(self.reviews(context).await);
        results.push(self.finish_deletions(context).await);
        results.push(self.post_requests(context).await);
        results.push(self.post_role_log(context).await);
        results.push(self.tell_unsure(context).await);
        results.extend(self.left_trouble().map(Err));
        for error in results.into_iter().filter_map(Result::err) {
            // Everything else that can fail there is noted where it happens.
            let error = Err::<(), _>(SendError::from(error));
            self.signals.note(Service::Database, &error);
        }
        let mut alerts = self.alerts.lock().await;
        alerts.report(&self.signals, context).await;
    }

    /// Tells officers if a role cannot be given: it is gone, too powerful, or above the bot's.
    async fn check_roles(&self, context: &Context) {
        for (service, role) in [
            (Service::MemberRole, self.settings.member),
            (Service::BuilderRole, self.settings.builder),
            (Service::MentorRole, self.settings.mentor),
        ] {
            let result = context.outbound.check_role(role).await;
            self.signals.note(service, &result);
        }
    }

    /// The daily removal reviews. If the list is missing or looks wrong, it tries again in an hour.
    async fn reviews(&self, context: &Context) -> Result<(), Failure> {
        let now = context.clock.now();
        let list = List::Launchpad;
        let name = list.checked();
        let checked = state::number(&context.store, name).await?;
        if checked.is_some_and(|checked| now - checked < REVIEW_EVERY) {
            return Ok(());
        }
        let next = if self.review_launchpad(context).await? {
            REVIEW_EVERY
        } else if state::is_confirmed(&context.store, list, now).await? {
            CONFIRMED_RETRY
        } else {
            REVIEW_RETRY
        };
        let checked = now - REVIEW_EVERY + next;
        state::set_numbers(&context.store, vec![(name, checked)]).await
    }

    /// Shows waiting requests to officers. In practice mode they keep waiting.
    async fn post_requests(&self, context: &Context) -> Result<(), Failure> {
        let store = &context.store;
        for _ in 0..POSTS {
            let now = context.clock.now();
            let Some(next) = state::next_unposted(store, now).await? else {
                break;
            };
            let request = &next.request;
            let message = messages::request(request);
            let sent = context
                .outbound
                .officer_question(
                    &message,
                    nonce(NonceFor::Request, request.created_at, request.id),
                )
                .await;
            self.signals.note(Service::Discord, &sent);
            match sent {
                Ok(Some(message)) => {
                    let posted = Posted {
                        message,
                        channel: self.settings.channel,
                        request: request.id,
                    };
                    state::mark_posted(store, posted, now).await?;
                }
                // Nothing was sent, so the next try need not wait.
                Ok(None) | Err(HELD_BACK | NOT_SENT) => {
                    state::not_tried(store, &next).await?;
                    break;
                }
                Err(_) => break,
            }
        }
        Ok(())
    }

    /// Takes people out of the messages in [`state::redactions`]. Returns messages that
    /// Discord does not let the bot change, which officers have to delete by hand: at most as many
    /// as fit in one message.
    async fn redact(&self, context: &Context) -> Result<Vec<Posted>, Failure> {
        let mut by_hand = Vec::new();
        for posted in state::redactions(&context.store).await? {
            let _turn = self.edits.lock().await;
            // A decision may have done it meanwhile, and says more.
            if !state::redactions(&context.store).await?.contains(&posted) {
                continue;
            }
            let text = messages::taken_out(posted.request);
            let edited = if posted.channel == self.settings.channel {
                let outbound = &context.outbound;
                outbound.edit_officer_notice(posted.message, &text).await
            } else {
                Err(SendError::Refused("the officer channel is another one now"))
            };
            match edited {
                Ok(Sent::Yes) => state::redacted(&context.store, posted.message).await?,
                Err(SendError::Refused(_)) => {
                    by_hand.push(posted);
                    if by_hand.len() == messages::LINKS {
                        break;
                    }
                }
                other => {
                    // Try again later.
                    self.signals.note(Service::Discord, &other);
                    break;
                }
            }
        }
        Ok(by_hand)
    }

    /// Does what an earlier deletion could not finish.
    async fn finish_deletions(&self, context: &Context) -> Result<(), Failure> {
        let _turn = self.deletions.lock().await;
        let by_hand = self.redact(context).await?;
        if by_hand.is_empty() {
            return Ok(());
        }
        state::note_try(&context.store, context.clock.now()).await?;
        let notice = messages::text(messages::delete_by_hand(context.guild, &by_hand));
        if context.outbound.officer_notice(&notice).await == Ok(Sent::Yes) {
            for posted in by_hand {
                state::redacted(&context.store, posted.message).await?;
            }
        }
        Ok(())
    }

    /// Shows new role changes, those of other features included, to officers.
    async fn post_role_log(&self, context: &Context) -> Result<(), Failure> {
        let store = &context.store;
        let Some(next) = state::next_role_log(store, context.clock.now()).await? else {
            return Ok(());
        };
        let names = names(context, &next.entries).await;
        let message = messages::role_changes(&next.entries, &names);
        let marker = nonce(NonceFor::RoleLog, next.first_try, 0);
        let sent = context.outbound.officer_question(&message, marker).await;
        self.signals.note(Service::Discord, &sent);
        if let Ok(Some(_)) = sent {
            state::role_log_shown(store).await?;
        }
        Ok(())
    }
}

/// The server's names for the people in these entries, as far as Discord gives them in time.
async fn names(context: &Context, entries: &[LogEntry]) -> BTreeMap<Id<UserMarker>, String> {
    let mut names = BTreeMap::new();
    if context.outbound.is_practicing() {
        return names;
    }
    let people: BTreeSet<_> = entries.iter().map(|entry| entry.person).collect();
    let lookups = async {
        for person in people {
            if let Ok(Some(member)) = context.members.fetch(person).await {
                let name = member.nick.or(member.user.global_name);
                names.insert(person, name.unwrap_or(member.user.name));
            }
        }
    };
    // Those not found in time stay mentions.
    let _ = tokio::time::timeout(NAMES_WITHIN, lookups).await;
    names
}
