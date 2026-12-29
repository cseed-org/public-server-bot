//! Settings that owners change in the officer dashboard. They win over the files, field by field.
//!
//! | Field | Settings that it replaces |
//! | --- | --- |
//! | `memberRoleId` | `ROLES_MEMBER_ID`, `VERIFICATION_MEMBER_ROLE_ID` |
//! | `builderRoleId` | `ROLES_BUILDER_ID` |
//! | `mentorRoleId` | `ROLES_MENTOR_ID` |
//! | `officerRoleId` | `ROLES_OFFICER_ID`, `VERIFICATION_OFFICER_ROLE_ID` |
//! | `officerChannelId` | `ROLES_OFFICER_CHANNEL_ID` |
//! | `officerChannelViewerIds` | `ROLES_OFFICER_CHANNEL_VIEWERS` |
//! | `mentionChannelIds` | `MENTIONS_CHANNEL_IDS` |
//! | `practiceMode` | `PRACTICE_MODE` |
//!
//! A new revision counts as a whole or not at all. It is put together with the files and goes
//! through the same checks as they do, and through the checks against Discord. If it passes, it is
//! saved and the bot restarts with it. Otherwise the bot keeps what it has and tells officers.
//!
//! At a start with practice mode off, officers hear what differs from the last time that it was
//! off, in the channel that was in use then. So they also hear of what changed in practice mode.
//!
//! There is one exception: a clear `practiceMode: true` counts at once, whatever else is wrong. It
//! ends only with a revision that is accepted, also one without the field if the files say `false`.

#[cfg(test)]
mod tests;

use crate::{
    app,
    config::{Config, ConfigError},
    dashboard::{Dashboard, NoAnswer},
    discord::rest::{BAD_TOKEN, IS_THREAD, NOT_IN_SERVER, Rest},
    error::{Failure, SendError},
    features::{Context, Registry},
    officer_channel::{ChannelPrivacy, NotPrivate, Viewer},
    outbound::{ChannelMessages as _, Outbound, Outgoing, RoleChanges, Sent},
    services::Services,
    store::{Store, StoreError},
};
use rusqlite::{Connection, params};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    hash::{DefaultHasher, Hash as _, Hasher as _},
    sync::Arc,
    time::Duration,
};
use twilight_model::id::{
    Id,
    marker::{GenericMarker, GuildMarker, RoleMarker},
};

pub const NAME: &str = "settings";

pub const MIGRATIONS: &[&str] = &[
    include_str!("0001_settings.sql"),
    include_str!("0002_live.sql"),
];

/// Reads one setting that was made on this computer.
pub type Files = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

const PATH: &str = "/api/bot/settings";
const REPORT_PATH: &str = "/api/bot/settings/current";
/// In seconds.
const REPORT_AGAIN: i64 = 24 * 60 * 60;

/// How often to ask for a new revision.
pub const EVERY: Duration = Duration::from_secs(5 * 60);
/// While officers still have to hear about a refusal.
const RETRY: Duration = Duration::from_secs(60);

/// The dashboard's own limit for a list.
const LIST_MAX: u64 = 20;

/// Many times what the largest settings need.
const ANSWER_MAX: usize = 64 * 1024;

/// The checks in Discord and a notice to officers take a few seconds each. But after too many
/// requests, each can take much longer, and turning practice mode on must not wait with it.
const DISCORD_LIMIT: Duration = Duration::from_secs(120);

/// Telling officers what changed holds up the start.
const CHANGES_LIMIT: Duration = Duration::from_secs(15);

const TOO_SLOW: SendError = SendError::Temporary("Discord took too long");

/// How many of the roles that can see the officer channel a refusal names, and how many channels a
/// notice of changes. Discord takes 2000 characters.
const NAMED: usize = 10;

#[derive(Clone, Copy, Debug)]
enum Kind {
    Id,
    Ids,
    Flag,
}

#[derive(Debug)]
struct Field {
    /// Its name in the dashboard's answer.
    name: &'static str,
    /// Its name to officers.
    label: &'static str,
    kind: Kind,
    replaces: &'static [&'static str],
}

const FIELDS: [Field; 8] = [
    Field {
        name: "memberRoleId",
        label: "Member role",
        kind: Kind::Id,
        replaces: &["ROLES_MEMBER_ID", "VERIFICATION_MEMBER_ROLE_ID"],
    },
    Field {
        name: "builderRoleId",
        label: "Builder role",
        kind: Kind::Id,
        replaces: &["ROLES_BUILDER_ID"],
    },
    Field {
        name: "mentorRoleId",
        label: "Mentor role",
        kind: Kind::Id,
        replaces: &["ROLES_MENTOR_ID"],
    },
    Field {
        name: "officerRoleId",
        label: "Officer role",
        kind: Kind::Id,
        replaces: &["ROLES_OFFICER_ID", "VERIFICATION_OFFICER_ROLE_ID"],
    },
    Field {
        name: "officerChannelId",
        label: "Officer channel",
        kind: Kind::Id,
        replaces: &["ROLES_OFFICER_CHANNEL_ID"],
    },
    Field {
        name: "officerChannelViewerIds",
        label: "Others who may see the officer channel",
        kind: Kind::Ids,
        replaces: &["ROLES_OFFICER_CHANNEL_VIEWERS"],
    },
    Field {
        name: "mentionChannelIds",
        label: "Channels for @mentions",
        kind: Kind::Ids,
        replaces: &["MENTIONS_CHANNEL_IDS"],
    },
    Field {
        name: "practiceMode",
        label: "Practice mode",
        kind: Kind::Flag,
        replaces: &["PRACTICE_MODE"],
    },
];

/// The roles that the bot gives out, by the setting that names each.
const GIVEN: [&str; 3] = ["ROLES_MEMBER_ID", "ROLES_BUILDER_ID", "ROLES_MENTOR_ID"];
const OFFICER: &str = "ROLES_OFFICER_ID";
const CHANNEL: &str = "ROLES_OFFICER_CHANNEL_ID";
const VIEWERS: &str = "ROLES_OFFICER_CHANNEL_VIEWERS";
const MENTIONS: &str = "MENTIONS_CHANNEL_IDS";

/// The field that replaces this setting.
fn field(setting: &str) -> Option<&'static Field> {
    FIELDS
        .iter()
        .find(|field| field.replaces.contains(&setting))
}

/// Why a revision cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Refusal {
    /// The field's name, for the log.
    field: &'static str,
    /// Its name to officers.
    label: &'static str,
    /// Fixed text, except for the IDs of who can see the officer channel.
    why: String,
    /// What officers can do about it.
    remedy: &'static str,
}

impl Refusal {
    fn new(field: &Field, why: impl Into<String>) -> Self {
        Self {
            field: field.name,
            label: field.label,
            why: why.into(),
            remedy: "Fix it in the dashboard or in Discord.",
        }
    }
}

/// The fields that the dashboard sets, checked for their form only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Chosen(Map<String, Value>);

impl Chosen {
    /// A field that is missing or null comes from the files. Unknown ones are ignored.
    fn parse(settings: &Map<String, Value>) -> Result<Self, Refusal> {
        let mut chosen = Map::new();
        for field in &FIELDS {
            let Some(value) = settings.get(field.name).filter(|value| !value.is_null()) else {
                continue;
            };
            if as_setting(field.kind, value).is_none() {
                return Err(Refusal::new(
                    field,
                    match field.kind {
                        Kind::Id => "must be a Discord ID, 17 to 20 digits",
                        Kind::Ids => "must be a list of up to 20 Discord IDs, 17 to 20 digits each",
                        Kind::Flag => "must be on or off",
                    },
                ));
            }
            chosen.insert(field.name.to_owned(), value.clone());
        }
        Ok(Self(chosen))
    }

    /// What the dashboard says about this setting, written as in the files.
    fn setting(&self, name: &str) -> Option<String> {
        let field = field(name)?;
        as_setting(field.kind, self.0.get(field.name)?)
    }

    /// The files' settings with these in their place.
    fn over(&self, files: &Files) -> Files {
        let (chosen, files) = (self.clone(), files.clone());
        Arc::new(move |name| {
            let own = files(name);
            // Verification stays off if the files do not set it up.
            let off =
                name.starts_with("VERIFICATION_") && own.as_ref().is_none_or(String::is_empty);
            if off {
                return own;
            }
            chosen.setting(name).or(own)
        })
    }
}

fn id(value: &Value) -> Option<&str> {
    let id = value.as_str()?;
    // The dashboard has the same rule. `parse` alone would also accept a plus sign.
    let digits = (17..=20).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_digit());
    (digits && id.parse::<u64>().is_ok_and(|id| id > 0)).then_some(id)
}

fn as_setting(kind: Kind, value: &Value) -> Option<String> {
    match kind {
        Kind::Id => id(value).map(str::to_owned),
        Kind::Ids => {
            let ids = value.as_array()?;
            let ids: Option<Vec<_>> = ids.iter().map(id).collect();
            let ids = ids.filter(|ids| ids.len() as u64 <= LIST_MAX)?;
            Some(ids.join(","))
        }
        Kind::Flag => value.as_bool().map(|on| on.to_string()),
    }
}

/// Notes that the database belongs to this server. False if it belongs to another one.
pub async fn claim(store: &Store, guild: Id<GuildMarker>) -> Result<bool, StoreError> {
    let guild = guild.get().cast_signed();
    let owner = store.call(move |db| {
        db.execute(
            "INSERT OR IGNORE INTO settings_server (id, guild_id) VALUES (1, ?1)",
            [guild],
        )?;
        db.query_row("SELECT guild_id FROM settings_server", [], |row| {
            row.get::<_, i64>(0)
        })
    });
    Ok(owner.await? == guild)
}

/// Whether the dashboard changed something that would be lost without it.
pub async fn left_over(store: &Store) -> Result<bool, StoreError> {
    let left = store.call(|db| {
        db.query_row(
            "SELECT practice = 1 OR settings <> '{}' FROM settings_dashboard",
            [],
            |row| row.get(0),
        )
    });
    left.await
}

/// Checks the roles in use against everything that they were used for before, and then, if the bot
/// is live, notes what they are for. False, with a line in the log, if they mix up roles for
/// members and for officers.
///
/// Call it at every start: the files can change without a new revision. In practice mode nobody
/// gets a role, so nothing is noted and a mistake there can still be corrected.
pub async fn claim_roles(store: &Store, used: Files, live: bool) -> Result<bool, StoreError> {
    let roles = Purposes::of(&used);
    let checked = store.call(move |db| {
        let transaction = db.transaction()?;
        let checked = roles.clone().read_earlier(&transaction)?.check(&used);
        if live && checked.is_ok() {
            roles.save(&transaction)?;
        }
        transaction.commit()?;
        Ok(checked)
    });
    let Err(answer) = checked.await? else {
        return Ok(true);
    };
    let problem = match answer {
        Answer::Bad(Refusal { field, why, .. }) => {
            let field = FIELDS.iter().find(|known| known.name == field);
            let settings = field.map_or(String::new(), |field| field.replaces.join(" or "));
            format!("{settings} {why}")
        }
        _ => "the roles could not be checked".to_owned(),
    };
    tracing::error!(
        "the bot does not start: {problem}; choose another role in bot.env, or in the dashboard \
         if it is set there, and start the bot again"
    );
    Ok(false)
}

/// The roles in this setting and the others that its field replaces.
fn roles(get: &Files, setting: &str) -> impl Iterator<Item = Id<RoleMarker>> {
    let settings = field(setting).map_or(&[][..], |field| field.replaces);
    settings.iter().filter_map(|name| get(name)?.parse().ok())
}

/// The roles that have a purpose in these settings.
#[derive(Clone, Debug, Default)]
struct Purposes {
    given: BTreeSet<Id<RoleMarker>>,
    officer: BTreeSet<Id<RoleMarker>>,
}

impl Purposes {
    fn of(get: &Files) -> Self {
        Self {
            given: GIVEN
                .into_iter()
                .flat_map(|setting| roles(get, setting))
                .collect(),
            officer: roles(get, OFFICER).collect(),
        }
    }

    /// Adds what earlier settings and the role log say.
    fn read_earlier(mut self, db: &Connection) -> rusqlite::Result<Self> {
        let mut earlier = db.prepare(
            "SELECT role_id, purpose FROM settings_roles
             UNION SELECT role_id, 'given' FROM role_log WHERE status <> 'practice'",
        )?;
        let mut rows = earlier.query([])?;
        while let Some(row) = rows.next()? {
            let Some(id) = Id::new_checked(row.get::<_, i64>(0)?.cast_unsigned()) else {
                continue;
            };
            if row.get::<_, String>(1)? == "given" {
                self.given.insert(id);
            } else {
                self.officer.insert(id);
            }
        }
        Ok(self)
    }

    fn save(&self, db: &Connection) -> rusqlite::Result<()> {
        for (roles, purpose) in [(&self.given, "given"), (&self.officer, "officer")] {
            for role in roles {
                db.execute(
                    "INSERT OR IGNORE INTO settings_roles VALUES (?1, ?2)",
                    params![role.get().cast_signed(), purpose],
                )?;
            }
        }
        Ok(())
    }

    /// Members may still have a role that the bot gave out before, so it must never make an
    /// officer. And whoever the dashboard lists must never get a role that makes one.
    fn check(&self, get: &Files) -> Result<(), Answer> {
        const GIVEN_OUT: &str =
            "the bot gives this role to members, or did before, so they would count as officers";
        let new = Self::of(get);
        if !new.officer.is_disjoint(&self.given) {
            return Err(refuse_used(OFFICER, GIVEN_OUT));
        }
        let viewers = get(VIEWERS).unwrap_or_default();
        for id in viewers.split(',').map(str::trim) {
            if id.parse().is_ok_and(|id| self.given.contains(&id)) {
                let why = format!("{id} is a role that the bot gives to members, or did before");
                return Err(refuse_used(VIEWERS, &why));
            }
        }
        for setting in GIVEN {
            if roles(get, setting).any(|role| self.officer.contains(&role)) {
                let why = "this role makes someone an officer, or did before";
                return Err(refuse_used(setting, why));
            }
        }
        Ok(())
    }
}

/// What came of asking the dashboard.
#[derive(Debug, PartialEq, Eq)]
enum Answer {
    Unchanged,
    Good(Chosen),
    Bad(Refusal),
    /// It says nothing about the settings, so it changes nothing.
    Unclear(&'static str),
}

/// Follows the dashboard's settings.
pub struct Follower {
    files: Files,
    services: Services,
    dashboard: Dashboard,
    store: Store,
    /// The last revision that was accepted.
    revision: i64,
    /// Its settings, or `None` if they cannot be used any more, for example because the files
    /// changed.
    chosen: Option<Chosen>,
    /// A newer revision turned practice mode on, but was not accepted as a whole.
    practice: bool,
    /// That could not be saved yet.
    unsaved: bool,
    /// Set while the bot runs.
    outbound: Option<Outbound>,
    refused: Option<(i64, Refusal)>,
    /// Stands for the refused revision and its content.
    refused_key: String,
    /// The key of the last refusal that officers were told about.
    told: String,
    /// The same for one that was only logged, because practice mode is on.
    rehearsed: String,
    discord_limit: Duration,
    /// The last report that the dashboard took, and when.
    reported: Option<(Value, i64)>,
    report_failed: bool,
    /// The last trouble that was logged, so that each is logged once.
    logged: Option<String>,
}

impl Follower {
    /// Reads what was saved before.
    pub async fn load(
        files: Files,
        services: Services,
        dashboard: Dashboard,
        store: Store,
    ) -> Result<Self, StoreError> {
        let read = store.call(|db| {
            db.query_row(
                "SELECT revision, settings, practice, told FROM settings_dashboard",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get::<_, String>(1)?,
                        row.get(2)?,
                        row.get(3)?,
                    ))
                },
            )
        });
        let (revision, saved, practice, told) = read.await?;
        let saved: Option<Value> = serde_json::from_str(&saved).ok();
        let chosen = saved
            .as_ref()
            .and_then(Value::as_object)
            .and_then(|saved| Chosen::parse(saved).ok())
            .filter(|chosen| combine(&files, chosen, &services).is_ok());
        Ok(Self {
            files,
            services,
            dashboard,
            store,
            revision,
            chosen,
            practice,
            unsaved: false,
            outbound: None,
            refused: None,
            refused_key: String::new(),
            told,
            rehearsed: String::new(),
            discord_limit: DISCORD_LIMIT,
            reported: None,
            report_failed: false,
            logged: None,
        })
    }

    /// The settings to run with: the files, with the dashboard's last good ones in their place.
    pub fn settings(&self) -> Result<(Config, Registry), ConfigError> {
        if self.chosen.is_none() {
            tracing::error!(
                revision = self.revision,
                "the saved settings from the dashboard cannot be used any more, so the bot runs \
                 with the ones from its files, in practice mode, until they are saved again"
            );
        } else if self.practice {
            tracing::warn!(
                "practice mode is on because of a revision from the dashboard that is not \
                 accepted yet"
            );
        }
        self.current()
    }

    fn current(&self) -> Result<(Config, Registry), ConfigError> {
        let none = Chosen::default();
        let chosen = self.chosen.as_ref().unwrap_or(&none);
        let (mut config, registry) = combine(&self.files, chosen, &self.services)?;
        // Nobody chose the files alone, so they must not change anything outside the bot.
        config.settings_fit = self.chosen.is_some();
        config.practice_mode |= self.practice || self.chosen.is_none();
        Ok((config, registry))
    }

    /// The same settings, to read one by one.
    pub fn used(&self) -> Files {
        self.chosen.clone().unwrap_or_default().over(&self.files)
    }

    /// Asks for a new revision, and saves it if it is good. True if the bot has to restart.
    pub async fn check(&mut self) -> bool {
        if self.unsaved && self.save_practice().await {
            return true;
        }
        let answer = match self.dashboard.get(PATH, ANSWER_MAX).await {
            Ok(answer) => answer,
            Err(problem) => {
                self.log_once(explain(problem));
                return false;
            }
        };
        let revision = answer["revision"].as_i64();
        let Some(revision) = revision.filter(|revision| *revision >= 0) else {
            self.log_once(explain(NoAnswer::Unreadable));
            return false;
        };
        if revision == 0 {
            // Going back to the files is a save with a number of its own.
            if self.revision > 0 {
                self.log_once("the dashboard has lost them, so the bot keeps the ones it has");
            }
            return false;
        }
        let Some(settings) = answer["settings"].as_object() else {
            self.log_once(explain(NoAnswer::Unreadable));
            return false;
        };
        let stop = settings.get("practiceMode") == Some(&Value::Bool(true));
        if stop && let Some(outbound) = &self.outbound {
            // The checks and saving can take a while, or fail.
            outbound.practice_from_now_on();
        }
        match self.judge(revision, settings).await {
            Answer::Unchanged => {
                self.refused = None;
                self.log_solved();
            }
            Answer::Unclear(reason) => self.log_once(reason),
            Answer::Bad(refusal) => {
                let Refusal { field, why, .. } = &refusal;
                self.log_once(&format!(
                    "revision {revision} is refused, so the bot keeps its settings: {field} {why}"
                ));
                self.refused = Some((revision, refusal));
                self.refused_key = key(revision, settings);
            }
            Answer::Good(chosen) => match self.save(revision, &chosen).await {
                Ok(()) => {
                    self.log_solved();
                    tracing::info!(revision, "new settings from the dashboard were saved");
                    self.revision = revision;
                    self.chosen = Some(chosen);
                    self.practice = false;
                    self.refused = None;
                    self.told.clear();
                    return true;
                }
                Err(error) => {
                    self.log_once(&format!("revision {revision} could not be saved: {error}"));
                }
            },
        }
        stop && self.practice_at_once().await
    }

    /// Turns practice mode on although the revision that says so is not accepted. True if the bot
    /// has to restart for it.
    async fn practice_at_once(&mut self) -> bool {
        if self.practice || self.revision_is_practicing() {
            return false;
        }
        let was_live = self
            .current()
            .is_ok_and(|(config, _)| !config.practice_mode);
        self.practice = true;
        tracing::warn!("the dashboard turned practice mode on, so it is on from now on");
        self.save_practice().await && was_live
    }

    /// False if it could not be saved. Then the bot must not restart: without the dashboard, it
    /// would not know that practice mode is on. If something else stops the bot before it is saved,
    /// and the dashboard does not answer at the next start, the bot is live again. That takes three
    /// faults at once, and there is nowhere else to note it.
    async fn save_practice(&mut self) -> bool {
        let save = self
            .store
            .call(|db| db.execute("UPDATE settings_dashboard SET practice = 1", []));
        let saved = save.await;
        if let Err(error) = &saved
            && !self.unsaved
        {
            tracing::error!(
                "that practice mode is on could not be saved, so the bot sends nothing and tries \
                 again: {error}"
            );
        }
        self.unsaved = saved.is_err();
        !self.unsaved
    }

    /// Whether the accepted settings already say so, and not only the files.
    fn revision_is_practicing(&self) -> bool {
        let chosen = self.chosen.as_ref();
        chosen.is_some_and(|chosen| chosen.setting("PRACTICE_MODE").as_deref() == Some("true"))
    }

    async fn judge(&self, revision: i64, settings: &Map<String, Value>) -> Answer {
        let chosen = match Chosen::parse(settings) {
            Ok(chosen) => chosen,
            Err(refusal) => return Answer::Bad(refusal),
        };
        // The number alone is not enough, and neither is a higher one: the dashboard may have been
        // restored from a backup.
        if revision == self.revision && self.chosen.as_ref() == Some(&chosen) && !self.practice {
            return Answer::Unchanged;
        }
        match combine(&self.files, &chosen, &self.services) {
            Err(error) => {
                let mut problems = error.problems().iter();
                let of_field = |(name, why): &(&str, &str)| Some(Refusal::new(field(name)?, *why));
                problems.find_map(of_field).map_or(
                    Answer::Unclear("the settings in the bot's files are not valid"),
                    Answer::Bad,
                )
            }
            Ok((config, registry)) => {
                let known = Purposes::of(&self.files);
                let known = self.store.call(move |db| known.read_earlier(db)).await;
                let Ok(known) = known else {
                    return Answer::Unclear("they could not be checked, because of the database");
                };
                if let Err(refused) = known.check(&chosen.over(&self.files)) {
                    return refused;
                }
                let files = chosen.over(&self.files);
                let checks = check_discord(&files, &config, &registry);
                match tokio::time::timeout(self.discord_limit, checks).await {
                    Ok(Ok(())) => Answer::Good(chosen),
                    Ok(Err(answer)) => answer,
                    Err(_) => Answer::Unclear("Discord took too long to check them"),
                }
            }
        }
    }

    async fn save(&self, revision: i64, chosen: &Chosen) -> Result<(), StoreError> {
        let settings = Value::Object(chosen.0.clone()).to_string();
        let roles = Purposes::of(&chosen.over(&self.files));
        let combined = combine(&self.files, chosen, &self.services);
        let live = combined.is_ok_and(|(config, _)| !config.practice_mode);
        let viewers = |chosen: &Chosen| {
            let viewers = chosen.over(&self.files)(VIEWERS).unwrap_or_default();
            let ids = viewers.split(',').filter_map(|id| id.trim().parse().ok());
            ids.collect::<BTreeSet<u64>>()
        };
        let viewers_changed = viewers(chosen) != viewers(&self.chosen.clone().unwrap_or_default());
        let save = self.store.call(move |db| {
            let transaction = db.transaction()?;
            if live {
                roles.save(&transaction)?;
            }
            transaction.execute(
                "UPDATE settings_dashboard
                 SET revision = ?1, settings = ?2, practice = 0, told = '',
                     viewers_changed = viewers_changed OR ?3",
                params![revision, settings, viewers_changed],
            )?;
            transaction.commit()
        });
        save.await
    }

    /// Tells officers how the settings differ from the last live ones, in the channel of those. Call
    /// it at the start, before the bot connects. In practice mode it does nothing, so the next live
    /// start tells what changed meanwhile.
    pub async fn tell_changes(&self) {
        let limit = self.discord_limit.min(CHANGES_LIMIT);
        let told = tokio::time::timeout(limit, self.compare_and_tell()).await;
        if let Err(error) = told.unwrap_or(Err(SendError::Temporary("it took too long"))) {
            tracing::warn!("officers could not be told about the changed settings: {error}");
        }
    }

    /// It first notes that these settings are live, and then tries once. If that fails, or the bot
    /// stops in between, officers do not hear of it. The other order could tell them twice.
    async fn compare_and_tell(&self) -> Result<(), SendError> {
        let Ok((config, mut registry)) = self.current() else {
            return Ok(());
        };
        if config.practice_mode {
            return Ok(());
        }
        let after = without_people(&self.chosen.clone().unwrap_or_default().over(&self.files));
        let live = after.to_string();
        let note = self.store.call(move |db| {
            let transaction = db.transaction()?;
            let before = transaction.query_row(
                "SELECT live, viewers_changed FROM settings_dashboard",
                [],
                |row| Ok((row.get::<_, Option<String>>(0)?, row.get(1)?)),
            )?;
            transaction.execute(
                "UPDATE settings_dashboard SET live = ?1, viewers_changed = 0",
                [live],
            )?;
            transaction.commit()?;
            Ok(before)
        });
        let (before, viewers_changed) = note.await.map_err(Failure::from)?;
        // Nothing was live before, or an earlier version of the bot did not note it.
        let Some(before) = before.and_then(|live| serde_json::from_str::<Value>(&live).ok()) else {
            return Ok(());
        };
        let changes = changes(&before, &after, viewers_changed);
        if changes.is_empty() {
            return Ok(());
        }
        let id = |setting| -> Option<Id<GenericMarker>> {
            before[field(setting)?.name].as_str()?.parse().ok()
        };
        registry.officer_channel = id(CHANNEL).map(Id::cast);
        // The channel may still be open to the officers from before, but to nobody else from then.
        registry.officer_audience.allowed.extend(id(OFFICER));
        let discord = Arc::new(Rest::new(
            &config.discord_token,
            config.guild_id,
            registry.officer_channel,
            registry.services.discord_host(),
        ));
        let outbound = app::outbound(&config, &registry, self.store.clone(), &discord);
        if let Some(channel) = outbound.officer_channel() {
            // No connection reports changes yet, but the notice follows this check at once.
            channel.note_connection(true);
            channel.check_when_due().await;
        }
        let sent = outbound.officer_notice(&change_notice(&changes)).await;
        sent.map(|_| ())
    }

    /// Tells officers about a refused revision, once. True if they still have to hear of it.
    async fn tell(&mut self, context: &Context) -> bool {
        let Some((revision, refusal)) = &self.refused else {
            return false;
        };
        let key = self.refused_key.clone();
        if key == self.told || key == self.rehearsed {
            return false;
        }
        let notice = notice(*revision, refusal);
        let telling = context.outbound.officer_notice(&notice);
        let told = tokio::time::timeout(self.discord_limit, telling).await;
        match told.unwrap_or(Err(TOO_SLOW)) {
            Ok(Sent::Yes) => {}
            Ok(Sent::Practice) => {
                self.rehearsed = key;
                return false;
            }
            Err(error) => {
                tracing::warn!(
                    "officers could not be told about the refused settings yet: {error}"
                );
                return true;
            }
        }
        self.told.clone_from(&key);
        let save = self
            .store
            .call(move |db| db.execute("UPDATE settings_dashboard SET told = ?1", [key]));
        if let Err(error) = save.await {
            tracing::error!("that officers were told about the settings was not saved: {error}");
        }
        false
    }

    /// Tells the dashboard which settings are in use, if it does not know yet, and once a day in
    /// case its database was restored. The bot works the same without: an older dashboard does not
    /// know this request.
    async fn report(&mut self) {
        let Some(report) = self.in_use() else { return };
        let now = self.services.clock.now();
        let known = self.reported.as_ref();
        if known.is_some_and(|(known, at)| *known == report && now - at < REPORT_AGAIN) {
            return;
        }
        let answer = self.dashboard.post(REPORT_PATH, &report).await;
        if answer.is_ok_and(|answer| answer["ok"] == true) {
            self.reported = Some((report, now));
            self.report_failed = false;
        } else if !std::mem::replace(&mut self.report_failed, true) {
            tracing::warn!(
                "the dashboard did not take the report on which settings are in use; the bot \
                 tries again"
            );
        }
    }

    /// The report holds IDs only: no names, reasons, keys or the server's ID.
    fn in_use(&self) -> Option<Value> {
        let (config, _) = self.current().ok()?;
        let (setup, _) = combine(&self.files, &Chosen::default(), &self.services).ok()?;
        let chosen = self.chosen.clone().unwrap_or_default();
        let refused = match &self.refused {
            Some((revision, refusal)) => json!({"revision": revision, "setting": refusal.field}),
            None => Value::Null,
        };
        Some(json!({
            // Also if the saved settings no longer fit the files, so that the bot runs without
            // them. The dashboard goes by the values below.
            "appliedRevision": (self.revision > 0).then_some(self.revision),
            "refused": refused,
            "settings": as_fields(&chosen.over(&self.files), config.practice_mode),
            "setupSettings": as_fields(&self.files, setup.practice_mode),
        }))
    }

    /// Asks again and again. Resolves once new settings are saved, for a restart.
    pub async fn follow(mut self, context: Context) {
        self.outbound = Some(context.outbound.clone());
        loop {
            let waiting = self.tell(&context).await;
            self.report().await;
            tokio::time::sleep(self.pause(waiting)).await;
            if self.check().await {
                tracing::info!("stopping, to start again with the new settings");
                return;
            }
        }
    }

    /// How long to wait before asking again. Shorter if officers are `waiting` to be told something,
    /// or practice mode has to be saved.
    fn pause(&self, waiting: bool) -> Duration {
        let every = self.services.settings_every;
        if waiting || self.unsaved {
            every.min(RETRY)
        } else {
            every
        }
    }

    fn log_once(&mut self, trouble: &str) {
        if self.logged.as_deref() != Some(trouble) {
            tracing::warn!("the dashboard's settings: {trouble}");
            self.logged = Some(trouble.to_owned());
        }
    }

    fn log_solved(&mut self) {
        if self.logged.take().is_some() {
            tracing::info!("the dashboard's settings can be used again");
        }
    }
}

/// Stands for a revision and its content, without holding any of it.
fn key(revision: i64, settings: &Map<String, Value>) -> String {
    let mut hash = DefaultHasher::new();
    Value::Object(settings.clone()).to_string().hash(&mut hash);
    format!("{revision}-{:016x}", hash.finish())
}

/// All settings that the dashboard can change, under its names. An ID that is not set is null.
fn as_fields(get: &Files, practice_mode: bool) -> Value {
    let fields = FIELDS.iter().map(|field| {
        let text = get(field.replaces[0]).unwrap_or_default();
        let mut ids: Vec<String> = Vec::new();
        for id in text.split(',') {
            // As the bot reads them, for example without a zero in front.
            let Ok(id) = id.trim().parse::<u64>() else {
                continue;
            };
            // The dashboard takes none twice.
            let id = id.to_string();
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        let value = match field.kind {
            Kind::Id => json!(ids.first()),
            Kind::Ids => json!(ids),
            Kind::Flag => json!(practice_mode),
        };
        (field.name.to_owned(), value)
    });
    Value::Object(fields.collect())
}

/// The roles and channels in these settings, without who else may see the officer channel: that
/// can name people, and PRIVACY.md promises that their IDs do not stay.
fn without_people(get: &Files) -> Value {
    let mut fields = as_fields(get, false);
    if let Value::Object(fields) = &mut fields {
        for setting in [VIEWERS, "PRACTICE_MODE"] {
            fields.remove(field(setting).map_or("", |field| field.name));
        }
    }
    fields
}

/// The files with the dashboard's fields in their place, through the same checks as the files.
fn combine(
    files: &Files,
    chosen: &Chosen,
    services: &Services,
) -> Result<(Config, Registry), ConfigError> {
    Config::load_with(&*chosen.over(files), services.clone())
}

/// Whether the bot can work with these roles and channels. While it runs, it keeps checking most.
async fn check_discord(get: &Files, config: &Config, registry: &Registry) -> Result<(), Answer> {
    let discord = Rest::new(
        &config.discord_token,
        config.guild_id,
        registry.officer_channel,
        registry.services.discord_host(),
    );
    for setting in GIVEN {
        let role = parse(get(setting))?;
        verdict(setting, RoleChanges::check(&discord, role).await)?;
    }
    let officer = parse(get(OFFICER))?;
    verdict(OFFICER, discord.check_role_exists(officer).await)?;
    verdict(CHANNEL, discord.check_officer_access().await)?;
    match ChannelPrivacy::check(&discord, &registry.officer_audience).await {
        Ok(()) => {}
        Err(NotPrivate::Unknown(error)) => verdict(CHANNEL, Err(error))?,
        Err(NotPrivate::Seen(viewers)) => return Err(refuse(CHANNEL, &can_see(&viewers))),
    }
    let channels = get(MENTIONS).unwrap_or_default();
    for id in channels
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        match discord.check_access(parse(Some(id.to_owned()))?).await {
            Err(IS_THREAD) => {
                let why = format!("{id} is a thread; it needs the channel instead");
                return Err(refuse(MENTIONS, &why));
            }
            // There can be many, so say which.
            Err(SendError::Refused(why)) if !is_the_bots(why) => {
                return Err(refuse(MENTIONS, &format!("{id}: {why}")));
            }
            other => verdict(MENTIONS, other)?,
        }
    }
    Ok(())
}

/// This is logged too, so it counts people and does not say who they are.
fn can_see(viewers: &[Viewer]) -> String {
    let mut people = 0;
    let mut roles = Vec::new();
    for viewer in viewers {
        match viewer {
            Viewer::Everyone => roles.push("everyone".to_owned()),
            Viewer::Role(id) => roles.push(format!("role {id}")),
            Viewer::Person(_) => people += 1,
        }
    }
    let others = roles.len().saturating_sub(NAMED);
    roles.truncate(NAMED);
    match others {
        0 => {}
        1 => roles.push("1 other role".to_owned()),
        _ => roles.push(format!("{others} other roles")),
    }
    match people {
        0 => {}
        1 => roles.push("a person".to_owned()),
        _ => roles.push(format!("{people} people")),
    }
    format!("{} can see the officer channel", roles.join(", "))
}

fn parse<T>(id: Option<String>) -> Result<Id<T>, Answer> {
    let id = id.and_then(|id| id.parse().ok());
    // `combine` has already read it.
    id.ok_or(Answer::Unclear("a setting could not be read again"))
}

fn refuse(setting: &str, why: &str) -> Answer {
    match field(setting) {
        Some(field) => Answer::Bad(Refusal::new(field, format!("cannot be used: {why}"))),
        None => Answer::Unclear("a check has no field"),
    }
}

/// Refuses a role for what it was used for. Nothing in Discord changes that.
fn refuse_used(setting: &str, why: &str) -> Answer {
    let mut answer = refuse(setting, why);
    if let Answer::Bad(refusal) = &mut answer {
        refusal.remedy = "Choose another role, or create a new one.";
    }
    answer
}

/// Trouble of the bot itself, which no field can cause.
fn is_the_bots(why: &'static str) -> bool {
    [BAD_TOKEN, NOT_IN_SERVER].contains(&SendError::Refused(why))
}

/// Only a clear no from Discord is a reason to refuse. Anything else is decided later.
fn verdict(setting: &str, result: Result<(), SendError>) -> Result<(), Answer> {
    match result {
        Ok(()) => Ok(()),
        Err(SendError::Refused(why)) if !is_the_bots(why) => Err(refuse(setting, why)),
        Err(_) => Err(Answer::Unclear(
            "they could not be checked, because Discord did not answer or refused the bot",
        )),
    }
}

/// Logs, once Discord answers, if the officer role is gone or the bot cannot post in the officer
/// channel. The features report the other roles and channels themselves.
pub async fn log_unusable(discord: &Rest, officer: Option<Id<RoleMarker>>) {
    let Some(officer) = officer else { return };
    let mut role = None;
    let mut channel = None;
    loop {
        if role.is_none() {
            role = settled(OFFICER, discord.check_role_exists(officer).await);
        }
        if channel.is_none() {
            channel = settled(CHANNEL, discord.check_officer_access().await);
        }
        if role.is_some() && channel.is_some() {
            return;
        }
        tokio::time::sleep(RETRY).await;
    }
}

/// `None` if Discord has to be asked again.
fn settled(setting: &str, result: Result<(), SendError>) -> Option<()> {
    match result {
        Ok(()) => {}
        Err(SendError::Refused(why)) => tracing::error!("{setting} cannot be used: {why}"),
        Err(_) => return None,
    }
    Some(())
}

const fn explain(problem: NoAnswer) -> &'static str {
    match problem {
        NoAnswer::Unreachable => "the dashboard could not be reached",
        NoAnswer::Refused => "the dashboard or Cloudflare Access refused the bot",
        NoAnswer::BadToken => "the dashboard's token for the bot expired or was revoked",
        NoAnswer::MissingScope => "the dashboard's token for the bot lacks the scope bot:settings",
        NoAnswer::SignIn => "Cloudflare Access refused the bot's credentials",
        NoAnswer::Invalid | NoAnswer::Failed => {
            "the dashboard reported an error, or does not offer settings yet"
        }
        NoAnswer::Unreadable => "the dashboard's answer could not be read",
    }
}

/// One line for each setting that differs. `before` and `after` are [`without_people`].
fn changes(before: &Value, after: &Value, viewers_changed: bool) -> Vec<String> {
    let changed = |field: &Field| {
        let what = if field.replaces[0] == VIEWERS {
            viewers_changed.then(|| "the list changed".to_owned())?
        } else {
            // A later version may know more fields.
            let (old, new) = (ids(before.get(field.name)?), ids(after.get(field.name)?));
            let without = |ids: &[String], others: &[String]| -> Vec<String> {
                let ids = ids.iter().filter(|id| !others.contains(id));
                ids.cloned().collect()
            };
            let (added, removed) = (without(&new, &old), without(&old, &new));
            if added.is_empty() && removed.is_empty() {
                return None;
            }
            match field.replaces[0] {
                MENTIONS => {
                    let parts = [("added", added), ("removed", removed)].into_iter();
                    let parts = parts.filter(|(_, ids)| !ids.is_empty());
                    let parts = parts.map(|(what, ids)| format!("{what} {}", mentions("#", &ids)));
                    parts.collect::<Vec<_>>().join("; ")
                }
                CHANNEL => format!("{} → {}", mentions("#", &old), mentions("#", &new)),
                _ => format!("{} → {}", mentions("@&", &old), mentions("@&", &new)),
            }
        };
        Some(format!("**{}**: {what}", field.label))
    };
    FIELDS.iter().filter_map(changed).collect()
}

/// The IDs in one of [`as_fields`].
fn ids(value: &Value) -> Vec<String> {
    let one = std::slice::from_ref(value);
    let ids = value.as_array().map_or(one, Vec::as_slice);
    ids.iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// Discord shows these as names.
fn mentions(sign: &str, ids: &[String]) -> String {
    if ids.is_empty() {
        return "none".to_owned();
    }
    let named = ids.iter().take(NAMED).map(|id| format!("<{sign}{id}>"));
    let mut text = named.collect::<Vec<_>>().join(", ");
    if ids.len() > NAMED {
        text += &format!(" and {} more", ids.len() - NAMED);
    }
    text
}

fn change_notice(changes: &[String]) -> Outgoing {
    Outgoing {
        text: format!(
            "**Settings changed**\nThe bot uses the new ones from now on.\n{}",
            changes.join("\n")
        ),
        components: vec![],
    }
}

fn notice(revision: i64, refusal: &Refusal) -> Outgoing {
    let Refusal { label, why, .. } = refusal;
    let remedy = refusal.remedy;
    Outgoing {
        text: format!(
            "**New settings were not used**\nThe bot refused revision {revision} from the \
             dashboard and keeps its earlier settings.\n**{label}** {why}.\n{remedy} The bot \
             checks again every few minutes."
        ),
        components: vec![],
    }
}
