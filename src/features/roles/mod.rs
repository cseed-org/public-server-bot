//! Launchpad roles, removal review and the officer channel.

mod alerts;
mod dashboard;
mod messages;
mod officers;
mod review;
mod state;
#[cfg(test)]
mod tests;

use super::{Context, Feature, Incoming, Registry, officer_command};
use crate::{
    Boxed,
    config::Reader,
    error::{Failure, SendError},
    officer_channel::{Audience, HELD_BACK},
    outbound::Sent,
};
use alerts::{Alerts, Service, Signals, Watched};
use dashboard::Dashboard;
use state::{List, Posted, Request};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use twilight_model::{
    application::command::{Command, CommandOption, CommandOptionType},
    id::{
        Id,
        marker::{ChannelMarker, GenericMarker, RoleMarker, UserMarker},
    },
};

pub const NAME: &str = "roles";

pub const MIGRATIONS: &[&str] = &[include_str!("0001_requests.sql")];

/// How far `role_log` was shown to officers.
const ROLE_LOG_SHOWN: &str = "role-log-shown";
/// How far the message goes that was last tried, and when it was first tried.
const ROLE_LOG_TRIED: &str = "role-log-tried";
const ROLE_LOG_TRIED_AT: &str = "role-log-tried-at";

const TICK: Duration = Duration::from_secs(60);
const LAUNCHPAD_EVERY: i64 = 10 * 60;
const ROLE_CHECK_EVERY: i64 = 60 * 60;
const DAY: i64 = 24 * 60 * 60;
const REVIEW_EVERY: i64 = DAY;
const REVIEW_RETRY: i64 = 60 * 60;
/// Sooner after an officer confirmed a list, because that counts for an hour.
const CONFIRMED_RETRY: i64 = 10 * 60;
/// Questions to officers sent in one tick, so that a long list does not flood the channel.
const POSTS: i64 = 5;
/// Role changes in one message, which can hold 2000 characters.
const LOG_LINES: i64 = 12;
/// A role change that is still not finished after this long never will be.
const CHANGE_SECONDS: i64 = 3 * 60;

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
    let roles = Roles::new(settings, dashboard);
    let signals = &roles.signals;
    registry.mail = registry.mail.take().map(|inner| {
        let signals = signals.clone();
        Arc::new(Watched { inner, signals }) as _
    });
    registry.member_lookup = registry.member_lookup.take().map(|inner| {
        let signals = signals.clone();
        Arc::new(Watched { inner, signals }) as _
    });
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
}

struct Roles {
    settings: Settings,
    dashboard: Dashboard,
    signals: Arc<Signals>,
    alerts: tokio::sync::Mutex<Alerts>,
    last_runs: Mutex<LastRuns>,
    waiting: Mutex<Waiting>,
    /// Held while deleted people are taken out of messages, so that officers hear only once about
    /// what they have to delete by hand.
    deletions: tokio::sync::Mutex<()>,
}

/// Launchpad roles that the bot does not try to give again before this time: Discord refused, or
/// practice mode is on and the bot has noted it once.
type Waiting = BTreeMap<(Id<UserMarker>, Id<RoleMarker>), i64>;

struct RolesFeature(Arc<Roles>);

impl Feature for RolesFeature {
    fn name(&self) -> &'static str {
        NAME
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
                _ => Ok(()),
            }
        })
    }

    fn tasks(&self, context: &Context) -> Vec<Boxed<'static, ()>> {
        let (roles, context) = (self.0.clone(), context.clone());
        vec![Box::pin(async move {
            loop {
                roles.tick(&context).await;
                tokio::select! {
                    () = tokio::time::sleep(TICK) => {}
                    () = context.outbound.officer_channel_opened() => {}
                }
            }
        })]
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
            deletions: tokio::sync::Mutex::default(),
        }
    }

    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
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

    /// The daily removal reviews. If a list is missing or looks wrong, it tries again in an hour.
    async fn reviews(&self, context: &Context) -> Result<(), Failure> {
        let now = context.clock.now();
        for list in [List::Members, List::Launchpad] {
            let name = list.checked();
            let checked = state::number(&context.store, name).await?;
            if checked.is_some_and(|checked| now - checked < REVIEW_EVERY) {
                continue;
            }
            let done = match list {
                List::Members => self.review_members(context).await?,
                List::Launchpad => self.review_launchpad(context).await?,
            };
            let next = if done {
                REVIEW_EVERY
            } else if state::is_confirmed(&context.store, list, now).await? {
                CONFIRMED_RETRY
            } else {
                REVIEW_RETRY
            };
            let checked = now - REVIEW_EVERY + next;
            state::set_numbers(&context.store, vec![(name, checked)]).await?;
        }
        Ok(())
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
                .officer_question(&message, nonce(request))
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
                // It was not even tried, so the next try need not wait.
                Ok(None) | Err(HELD_BACK) => {
                    state::not_tried(store, &next).await?;
                    break;
                }
                Err(_) => break,
            }
        }
        Ok(())
    }

    /// Takes people whose data was deleted out of the questions about them. Returns messages that
    /// Discord does not let the bot change, which officers have to delete by hand: at most as many
    /// as fit in one message.
    async fn redact(&self, context: &Context) -> Result<Vec<Posted>, Failure> {
        let mut by_hand = Vec::new();
        for posted in state::redactions(&context.store).await? {
            let text = messages::redacted(posted.request);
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
        let shown = state::number(store, ROLE_LOG_SHOWN).await?.unwrap_or(0);
        let now = context.clock.now();
        let mut entries = state::new_role_changes(store, shown, LOG_LINES).await?;
        // Wait for one that is still being made, so that its result can be shown.
        let running = entries
            .iter()
            .position(|entry| entry.status == "started" && now - entry.at < CHANGE_SECONDS);
        entries.truncate(running.unwrap_or(entries.len()));
        // Discord may already have the message that was last tried. Try exactly that one again:
        // with more in it, it would either come twice or, taken for the old one, lose the rest.
        let tried = state::number(store, ROLE_LOG_TRIED).await?.unwrap_or(0);
        let again = entries.iter().filter(|entry| entry.id <= tried).count();
        if again > 0 {
            entries.truncate(again);
        }
        let Some(last) = entries.last() else {
            return Ok(());
        };
        let first_try = match state::number(store, ROLE_LOG_TRIED_AT).await? {
            Some(at) if again > 0 => at,
            _ => {
                let numbers = vec![(ROLE_LOG_TRIED, last.id), (ROLE_LOG_TRIED_AT, now)];
                state::set_numbers(store, numbers).await?;
                now
            }
        };
        let message = messages::role_changes(&entries);
        let marker = LOG_NONCE | number(first_try, shown);
        let sent = context.outbound.officer_question(&message, marker).await;
        self.signals.note(Service::Discord, &sent);
        if sent.is_ok() {
            state::set_numbers(store, vec![(ROLE_LOG_SHOWN, last.id)]).await?;
        }
        Ok(())
    }
}

/// The same for every try at showing this request, and different for a request that gets the same
/// number after the database was replaced.
fn nonce(request: &Request) -> u64 {
    number(request.created_at, request.id)
}

/// Keeps the nonces of role log messages apart from those of requests.
const LOG_NONCE: u64 = 1 << 52;

/// One number, below [`LOG_NONCE`], from a time and an ID.
fn number(at: i64, id: i64) -> u64 {
    (at.cast_unsigned() << 20) | (id.cast_unsigned() & 0xf_ffff)
}
