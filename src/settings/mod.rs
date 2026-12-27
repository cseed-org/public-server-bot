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

#[cfg(test)]
mod tests;

use crate::{
    config::{Config, ConfigError},
    dashboard::{Dashboard, NoAnswer},
    discord::rest::Rest,
    error::SendError,
    features::{Context, Registry},
    officer_channel::{ChannelPrivacy, NotPrivate},
    outbound::{Outgoing, RoleChanges},
    services::Services,
    store::{Store, StoreError},
};
use rusqlite::{OptionalExtension as _, params};
use serde_json::{Map, Value};
use std::{sync::Arc, time::Duration};
use twilight_model::id::{Id, marker::GuildMarker};

pub const NAME: &str = "settings";

pub const MIGRATIONS: &[&str] = &[include_str!("0001_settings.sql")];

/// Reads one setting that was made on this computer.
pub type Files = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

const PATH: &str = "/api/bot/settings";

/// How often to ask for a new revision.
pub const EVERY: Duration = Duration::from_secs(5 * 60);
/// While officers still have to hear about a refusal.
const RETRY: Duration = Duration::from_secs(60);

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
const CHANNEL: &str = "ROLES_OFFICER_CHANNEL_ID";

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
}

impl Refusal {
    fn new(field: &Field, why: impl Into<String>) -> Self {
        Self {
            field: field.name,
            label: field.label,
            why: why.into(),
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
                        Kind::Ids => "must be a list of Discord IDs, 17 to 20 digits each",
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
            let ids: Option<Vec<_>> = value.as_array()?.iter().map(id).collect();
            Some(ids?.join(","))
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
    /// The last revision that was valid when it was saved.
    revision: i64,
    /// Its settings, or `None` if they cannot be used any more, for example because the files
    /// changed.
    chosen: Option<Chosen>,
    refused: Option<(i64, Refusal)>,
    told_revision: i64,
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
                "SELECT revision, settings, told_revision FROM settings_dashboard",
                [],
                |row| Ok((row.get(0)?, row.get::<_, String>(1)?, row.get(2)?)),
            )
            .optional()
        });
        let (revision, saved, told_revision) = read.await?.unwrap_or_default();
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
            refused: None,
            told_revision,
            logged: None,
        })
    }

    /// The settings to run with: the files, with the dashboard's last good ones in their place.
    pub fn settings(&self) -> Result<(Config, Registry), ConfigError> {
        if let Some(chosen) = &self.chosen {
            return combine(&self.files, chosen, &self.services);
        }
        tracing::error!(
            revision = self.revision,
            "the saved settings from the dashboard cannot be used any more, so the bot runs with \
             the ones from its files, in practice mode, until they are saved again"
        );
        let (mut config, registry) = combine(&self.files, &Chosen::default(), &self.services)?;
        // Nobody chose this mix, so it must not change anything outside the bot.
        config.practice_mode = true;
        Ok((config, registry))
    }

    /// Asks for a new revision, and saves it if it is good. True if so.
    pub async fn check(&mut self) -> bool {
        let answer = match self.dashboard.get(PATH).await {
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
        match self.judge(revision, &answer["settings"]).await {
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
            }
            Answer::Good(chosen) => {
                if let Err(error) = self.save(revision, &chosen).await {
                    self.log_once(&format!("revision {revision} could not be saved: {error}"));
                    return false;
                }
                self.log_solved();
                tracing::info!(revision, "new settings from the dashboard were saved");
                self.revision = revision;
                self.chosen = Some(chosen);
                self.refused = None;
                self.told_revision = 0;
                return true;
            }
        }
        false
    }

    async fn judge(&self, revision: i64, settings: &Value) -> Answer {
        // A lower one counts too: the dashboard may have been restored from a backup.
        if revision == self.revision && self.chosen.is_some() {
            return Answer::Unchanged;
        }
        let Some(settings) = settings.as_object() else {
            return Answer::Unclear(explain(NoAnswer::Unreadable));
        };
        let chosen = match Chosen::parse(settings) {
            Ok(chosen) => chosen,
            Err(refusal) => return Answer::Bad(refusal),
        };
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
                match check_discord(&chosen.over(&self.files), &config, &registry).await {
                    Ok(()) => Answer::Good(chosen),
                    Err(answer) => answer,
                }
            }
        }
    }

    async fn save(&self, revision: i64, chosen: &Chosen) -> Result<(), StoreError> {
        let settings = Value::Object(chosen.0.clone()).to_string();
        let save = self.store.call(move |db| {
            db.execute(
                "UPDATE settings_dashboard SET revision = ?1, settings = ?2, told_revision = 0",
                params![revision, settings],
            )
        });
        save.await.map(drop)
    }

    /// Tells officers about a refused revision, once. True if they still have to hear of it.
    async fn tell(&mut self, context: &Context) -> bool {
        let Some((revision, refusal)) = &self.refused else {
            return false;
        };
        let revision = *revision;
        if revision == self.told_revision {
            return false;
        }
        if let Err(error) = context
            .outbound
            .officer_notice(&notice(revision, refusal))
            .await
        {
            tracing::warn!("officers could not be told about the refused settings yet: {error}");
            return true;
        }
        self.told_revision = revision;
        let save = self.store.call(move |db| {
            db.execute(
                "UPDATE settings_dashboard SET told_revision = ?1",
                [revision],
            )
        });
        if let Err(error) = save.await {
            tracing::error!("that officers were told about the settings was not saved: {error}");
        }
        false
    }

    /// Asks again and again. Resolves once new settings are saved, for a restart.
    pub async fn follow(mut self, context: Context) {
        let every = self.services.settings_every;
        loop {
            let waiting = self.tell(&context).await;
            tokio::time::sleep(if waiting { every.min(RETRY) } else { every }).await;
            if self.check().await {
                tracing::info!("stopping, to start again with the new settings");
                return;
            }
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

/// The files with the dashboard's fields in their place, through the same checks as the files.
fn combine(
    files: &Files,
    chosen: &Chosen,
    services: &Services,
) -> Result<(Config, Registry), ConfigError> {
    Config::load_with(&*chosen.over(files), services.clone())
}

/// Whether the bot can work with these roles and this channel. While it runs, it keeps checking.
async fn check_discord(get: &Files, config: &Config, registry: &Registry) -> Result<(), Answer> {
    let discord = Rest::new(
        &config.discord_token,
        config.guild_id,
        registry.officer_channel,
        registry.services.discord_host(),
    );
    let refuse = |setting: &str, why: String| match field(setting) {
        Some(field) => Answer::Bad(Refusal::new(field, why)),
        None => Answer::Unclear("a check has no field"),
    };
    for setting in GIVEN {
        let Some(role) = get(setting).and_then(|id| id.parse().ok()) else {
            return Err(refuse(setting, "is not set".to_owned()));
        };
        match RoleChanges::check(&discord, role).await {
            Ok(()) => {}
            Err(SendError::Refused(why)) => {
                return Err(refuse(setting, format!("cannot be used: {why}")));
            }
            Err(_) => return Err(DISCORD_SILENT),
        }
    }
    match ChannelPrivacy::check(&discord, &registry.officer_audience).await {
        Ok(()) => Ok(()),
        Err(NotPrivate::Unknown(SendError::Temporary(_) | SendError::Limited)) => {
            Err(DISCORD_SILENT)
        }
        Err(why) => Err(refuse(CHANNEL, format!("cannot be used: {why}"))),
    }
}

const DISCORD_SILENT: Answer =
    Answer::Unclear("they could not be checked, because Discord did not answer");

const fn explain(problem: NoAnswer) -> &'static str {
    match problem {
        NoAnswer::Unreachable => "the dashboard could not be reached",
        NoAnswer::Refused => "the dashboard or Cloudflare Access refused the bot",
        NoAnswer::BadToken => "the dashboard's token for the bot expired or was revoked",
        NoAnswer::MissingScope => "the dashboard's token for the bot lacks the scope bot:settings",
        NoAnswer::SignIn => "Cloudflare Access refused the bot's credentials",
        NoAnswer::Failed => "the dashboard reported an error, or does not offer settings yet",
        NoAnswer::Unreadable => "the dashboard's answer could not be read",
    }
}

fn notice(revision: i64, refusal: &Refusal) -> Outgoing {
    let Refusal { label, why, .. } = refusal;
    Outgoing {
        text: format!(
            "**New settings were not used**\nThe bot refused revision {revision} from the \
             dashboard and keeps its earlier settings.\n**{label}** {why}.\nFix it in the \
             dashboard or in Discord. The bot checks again every few minutes."
        ),
        components: vec![],
    }
}
