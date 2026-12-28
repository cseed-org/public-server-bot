//! Settings from the environment, with secrets read from files.

use crate::{
    features::{self, Registry},
    services::Services,
};
use secrecy::SecretString;
use std::{fmt, fs::File, io::Read as _, path::PathBuf};
use tracing::Level;
use twilight_model::id::{Id, marker::GuildMarker};

const MAX_SECRET_BYTES: u64 = 4096;

/// Reads one setting from the process environment.
#[must_use]
pub fn environment(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

#[derive(Debug)]
pub struct Config {
    pub discord_token: SecretString,
    pub guild_id: Id<GuildMarker>,
    /// On unless turned off: record what the bot would do, and change nothing outside it.
    pub practice_mode: bool,
    pub database: PathBuf,
    pub health_file: PathBuf,
    pub log_level: Level,
    /// False if these are not the settings that someone chose. The bot is unhealthy then.
    pub settings_fit: bool,
}

impl Config {
    /// Reads every setting, the features' included, so one failed start reports every problem.
    pub fn load(get: &dyn Fn(&str) -> Option<String>) -> Result<(Self, Registry), ConfigError> {
        Self::load_with(get, Services::default())
    }

    pub(crate) fn load_with(
        get: &dyn Fn(&str) -> Option<String>,
        services: Services,
    ) -> Result<(Self, Registry), ConfigError> {
        let mut reader = Reader::new(get);
        let discord_token = reader.secret("DISCORD_TOKEN_FILE");
        let guild_id = reader.id("DISCORD_GUILD_ID");
        let practice_mode = reader.practice_mode();
        let database = reader.text("DATABASE_FILE");
        let log_level = reader.log_level();
        let mut registry = Registry {
            services,
            ..Registry::default()
        };
        features::register(&mut reader, &mut registry);
        reader.same_role("VERIFICATION_MEMBER_ROLE_ID", "ROLES_MEMBER_ID");
        reader.same_role("VERIFICATION_OFFICER_ROLE_ID", "ROLES_OFFICER_ID");
        match (discord_token, guild_id) {
            (Some(discord_token), Some(guild_id)) if reader.problems.is_empty() => {
                let config = Self {
                    discord_token,
                    guild_id,
                    practice_mode,
                    database: database.unwrap_or_else(|| DATABASE.into()).into(),
                    health_file: health_file(get),
                    log_level,
                    settings_fit: true,
                };
                Ok((config, registry))
            }
            _ => Err(reader.finish()),
        }
    }
}

const DATABASE: &str = "data/bot.sqlite3";

/// The import from the old bot needs only this path.
pub fn database_file(get: &dyn Fn(&str) -> Option<String>) -> PathBuf {
    let path = Reader::new(get).text("DATABASE_FILE");
    path.unwrap_or_else(|| DATABASE.into()).into()
}

/// The health check needs only this path, so it works without the other settings.
pub fn health_file(get: &dyn Fn(&str) -> Option<String>) -> PathBuf {
    Reader::new(get)
        .text("HEALTH_FILE")
        .unwrap_or_else(|| "/tmp/bot-health".into())
        .into()
}

/// Every problem found. It holds only fixed text, so it cannot repeat a value.
#[derive(Debug, PartialEq, Eq)]
pub struct ConfigError(Vec<(&'static str, &'static str)>);

impl ConfigError {
    pub(crate) fn problems(&self) -> &[(&'static str, &'static str)] {
        &self.0
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid settings:")?;
        for (name, problem) in &self.0 {
            write!(f, "\n  {name} {problem}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ConfigError {}

/// Reads settings and collects the problems. A method that finds one returns `None`.
pub struct Reader<'a> {
    get: &'a dyn Fn(&str) -> Option<String>,
    problems: Vec<(&'static str, &'static str)>,
}

impl<'a> Reader<'a> {
    #[must_use]
    pub fn new(get: &'a dyn Fn(&str) -> Option<String>) -> Self {
        Self {
            get,
            problems: Vec::new(),
        }
    }

    #[must_use]
    pub fn finish(self) -> ConfigError {
        ConfigError(self.problems)
    }

    /// `problem` completes a sentence that starts with the setting's name.
    pub fn problem(&mut self, name: &'static str, problem: &'static str) {
        self.problems.push((name, problem));
    }

    /// An optional setting. Empty counts as unset, because Compose passes `NAME=` that way.
    #[must_use]
    pub fn text(&self, name: &str) -> Option<String> {
        (self.get)(name).filter(|value| !value.is_empty())
    }

    /// A required secret, read from the file that the setting names.
    pub fn secret(&mut self, name: &'static str) -> Option<SecretString> {
        let result = match self.text(name) {
            None => Err("is not set"),
            Some(path) => read_secret(&path),
        };
        result.map_err(|problem| self.problem(name, problem)).ok()
    }

    /// A required Discord ID.
    pub fn id<T>(&mut self, name: &'static str) -> Option<Id<T>> {
        let result = match self.text(name) {
            None => Err("is not set"),
            Some(value) => value
                .parse()
                .ok()
                .and_then(Id::new_checked)
                .ok_or("must be a Discord ID, digits only"),
        };
        result.map_err(|problem| self.problem(name, problem)).ok()
    }

    /// Two features that each name a role must mean the same one, if both are set up.
    fn same_role(&mut self, name: &'static str, other: &str) {
        let read = |name| self.text(name)?.parse::<u64>().ok();
        if let (Some(one), Some(two)) = (read(name), read(other))
            && one != two
        {
            self.problem(
                name,
                "must be the same role as the one for the roles feature",
            );
        }
    }

    /// Only an exact `false` turns practice mode off; a typo must not.
    fn practice_mode(&mut self) -> bool {
        match self.text("PRACTICE_MODE").as_deref() {
            None | Some("true") => true,
            Some("false") => false,
            Some(_) => {
                self.problem("PRACTICE_MODE", "must be true or false");
                true
            }
        }
    }

    fn log_level(&mut self) -> Level {
        match self.text("LOG_LEVEL").as_deref() {
            None | Some("info") => Level::INFO,
            Some("error") => Level::ERROR,
            Some("warn") => Level::WARN,
            Some("debug") => Level::DEBUG,
            Some(_) => {
                self.problem("LOG_LEVEL", "must be error, warn, info or debug");
                Level::INFO
            }
        }
    }
}

/// The problem never includes the path: someone may paste the secret itself there.
fn read_secret(path: &str) -> Result<SecretString, &'static str> {
    let mut text = String::new();
    File::open(path)
        .and_then(|file| file.take(MAX_SECRET_BYTES + 1).read_to_string(&mut text))
        .map_err(|_| "names a file that cannot be read as text")?;
    if text.len() as u64 > MAX_SECRET_BYTES {
        return Err("names a file that is too large");
    }
    let secret = text.trim();
    if secret.is_empty() {
        return Err("names an empty file");
    }
    if !secret.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err("names a file that must hold only the secret, on one line");
    }
    Ok(secret.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use secrecy::ExposeSecret as _;
    use std::{
        cell::RefCell,
        collections::{BTreeSet, HashMap},
        io::Write as _,
    };
    use tempfile::NamedTempFile;

    const FAKE_TOKEN: &str = "not-a-real-token";

    fn file(contents: &[u8]) -> NamedTempFile {
        let mut file = NamedTempFile::new().unwrap();
        file.write_all(contents).unwrap();
        file
    }

    fn load(settings: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let settings: HashMap<_, _> = settings.iter().copied().collect();
        Config::load(&|name| settings.get(name).map(|value| (*value).to_owned()))
            .map(|(config, _)| config)
    }

    fn load_with(extra: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let token = file(b"not-a-real-token\n");
        let mut settings = vec![
            ("DISCORD_TOKEN_FILE", token.path().to_str().unwrap()),
            ("DISCORD_GUILD_ID", "42"),
        ];
        settings.extend(extra);
        load(&settings)
    }

    #[test]
    fn features_that_share_a_role_must_agree() {
        for (one, two) in [
            ("VERIFICATION_MEMBER_ROLE_ID", "ROLES_MEMBER_ID"),
            ("VERIFICATION_OFFICER_ROLE_ID", "ROLES_OFFICER_ID"),
        ] {
            let differs = format!("{one} must be the same role");
            let error = load_with(&[(one, "5"), (two, "6")]).unwrap_err();
            assert!(error.to_string().contains(&differs), "{error}");
            let error = load_with(&[(one, "5"), (two, "5")]).unwrap_err();
            assert!(!error.to_string().contains(&differs), "{error}");
        }
    }

    #[test]
    fn defaults_are_safe() {
        let config = load_with(&[("PRACTICE_MODE", ""), ("LOG_LEVEL", "")]).unwrap();
        assert!(config.practice_mode);
        assert_eq!(config.discord_token.expose_secret(), FAKE_TOKEN);
        assert_eq!(config.guild_id.get(), 42);
        assert_eq!(config.database, PathBuf::from("data/bot.sqlite3"));
        assert_eq!(config.health_file, PathBuf::from("/tmp/bot-health"));
        assert_eq!(config.log_level, Level::INFO);
    }

    #[test]
    fn settings_can_be_changed() {
        let config = load_with(&[
            ("PRACTICE_MODE", "false"),
            ("DATABASE_FILE", "/data/x"),
            ("HEALTH_FILE", "/run/health"),
        ])
        .unwrap();
        assert!(!config.practice_mode);
        assert_eq!(config.database, PathBuf::from("/data/x"));
        assert_eq!(config.health_file, PathBuf::from("/run/health"));
        for (name, level) in [
            ("error", Level::ERROR),
            ("warn", Level::WARN),
            ("debug", Level::DEBUG),
        ] {
            assert_eq!(load_with(&[("LOG_LEVEL", name)]).unwrap().log_level, level);
        }
    }

    /// A typo must not be ignored: the bot would start with a setting that nobody chose.
    #[test]
    fn one_bad_setting_stops_the_start() {
        for setting in [("PRACTICE_MODE", "no"), ("LOG_LEVEL", "loud")] {
            let error = load_with(&[setting]).unwrap_err().to_string();
            assert!(error.contains(setting.0), "{error}");
        }
    }

    #[test]
    fn debug_hides_the_token() {
        let shown = format!("{:?}", load_with(&[]).unwrap());
        assert!(!shown.contains(FAKE_TOKEN), "{shown}");
        assert!(shown.contains("REDACTED"), "{shown}");
    }

    #[test]
    fn every_problem_is_reported_without_its_value() {
        let error = load(&[
            ("DISCORD_TOKEN_FILE", "pasted-secret"),
            ("DISCORD_GUILD_ID", "wrong-guild"),
            ("PRACTICE_MODE", "False"),
            ("LOG_LEVEL", "trace"),
        ])
        .unwrap_err()
        .to_string();
        for name in [
            "DISCORD_TOKEN_FILE",
            "DISCORD_GUILD_ID",
            "PRACTICE_MODE",
            "LOG_LEVEL",
        ] {
            assert!(error.contains(name), "{error}");
        }
        for value in ["pasted-secret", "wrong-guild", "False", "trace"] {
            assert!(!error.contains(value), "{error}");
        }
    }

    /// The names and values in `bot.env.example`.
    fn example() -> HashMap<&'static str, &'static str> {
        include_str!("../bot.env.example")
            .lines()
            .filter(|line| !line.starts_with('#') && !line.is_empty())
            .map(|line| line.split_once('=').unwrap())
            .collect()
    }

    /// The settings that compose.yaml gives the bot itself.
    fn composed() -> HashMap<&'static str, &'static str> {
        include_str!("../compose.yaml")
            .lines()
            .skip_while(|line| line.trim() != "environment:")
            .skip(1)
            .map_while(|line| line.strip_prefix("      ")?.split_once(": "))
            .collect()
    }

    /// With another name, the bot would start with an empty volume, and the import would fill it.
    #[test]
    fn the_volume_keeps_its_name() {
        let compose = include_str!("../compose.yaml");
        for line in [
            "name: public-server-bot-rust",
            "      - state:/data",
            "  state:",
        ] {
            assert!(compose.lines().any(|other| other == line), "{line}");
        }
    }

    #[test]
    fn the_example_has_every_setting_that_the_bot_reads() {
        let read = RefCell::new(BTreeSet::new());
        let note = |name: &str| {
            read.borrow_mut().insert(name.to_owned());
            None
        };
        assert!(Config::load(&note).is_err());
        // Set in the image, or right as it is.
        let fixed = ["DATABASE_FILE", "HEALTH_FILE"].map(str::to_owned);
        let read: BTreeSet<_> = read
            .into_inner()
            .into_iter()
            .filter(|name| !fixed.contains(name))
            .collect();
        let offered = example().into_keys().chain(composed().into_keys());
        assert_eq!(offered.map(str::to_owned).collect::<BTreeSet<_>>(), read);
    }

    #[test]
    fn the_example_works_once_it_is_filled_in() {
        let secrets = RefCell::new(Vec::new());
        let id = |name: &str| match name {
            "VERIFICATION_MEMBER_ROLE_ID" | "ROLES_MEMBER_ID" => "1".to_owned(),
            "VERIFICATION_OFFICER_ROLE_ID" | "ROLES_OFFICER_ID" => "2".to_owned(),
            _ => (100 + example().keys().filter(|other| **other < name).count()).to_string(),
        };
        let filled = |name: &str| {
            let given = example().get(name).or(composed().get(name)).copied()?;
            Some(match (name, given) {
                (_, path) if path.starts_with("/run/secrets/") => {
                    let secret = file(format!("{path}-not-a-real-secret").as_bytes());
                    let path = secret.path().to_str().unwrap().to_owned();
                    secrets.borrow_mut().push(secret);
                    path
                }
                (_, given) if !given.is_empty() => given.to_owned(),
                (name, _) if name.ends_with("_URL") => "https://service.example.com".into(),
                ("VERIFICATION_EMAIL_FROM", _) => "bot@example.com".into(),
                (name, _) if name.ends_with("_ID") || name.ends_with("_IDS") => id(name),
                // Optional, so it stays empty.
                _ => given.to_owned(),
            })
        };
        let (config, registry) = Config::load(&filled).unwrap();
        assert!(config.practice_mode);
        assert_eq!(registry.features.len(), 3);
    }

    #[test]
    fn missing_settings_are_named() {
        assert_eq!(
            load(&[("DISCORD_GUILD_ID", "")]).unwrap_err().to_string(),
            "invalid settings:\n  DISCORD_TOKEN_FILE is not set\n  DISCORD_GUILD_ID is not set"
        );
        assert!(load_with(&[("DISCORD_GUILD_ID", "0")]).is_err());
    }

    #[test]
    fn a_secret_may_be_as_long_as_the_limit() {
        let longest = vec![b'x'; 4096];
        let secret = read_secret(file(&longest).path().to_str().unwrap()).unwrap();
        assert_eq!(secret.expose_secret().len(), 4096);
    }

    #[test]
    fn unusable_secret_files_are_refused() {
        let too_large = vec![b'x'; 5000];
        let cases: [(&[u8], &str); 4] = [
            (b" \n", "empty"),
            (b"two words", "only the secret"),
            (&too_large, "too large"),
            (&[0xff, 0xfe], "cannot be read"),
        ];
        for (contents, expected) in cases {
            let problem = read_secret(file(contents).path().to_str().unwrap()).unwrap_err();
            assert!(problem.contains(expected), "{problem}");
        }
    }
}
