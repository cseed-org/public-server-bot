//! Start-up, logging and shutdown.

use crate::{
    config::{self, Config},
    discord::{self, Gateway, GatewayError, rest::Rest},
    features::{Context, Feature, Registry},
    health,
    officer_channel::OfficerChannel,
    old_bot,
    outbound::{self, NotSetUp, Outbound, Senders},
    settings::{self, Files, Follower},
    store::Store,
};
use futures_util::future::Either;
use std::{
    io::{self, Write as _},
    panic,
    path::Path,
    process::ExitCode,
    sync::Arc,
    time::Duration,
};
use tokio::signal::unix::{SignalKind, signal};
use tracing::{Level, Subscriber, level_filters::LevelFilter};
use tracing_subscriber::{
    Layer as _, filter::Targets, fmt::MakeWriter, layer::SubscriberExt as _, registry,
};

const SILENCE_LIMIT: Duration = Duration::from_secs(5 * 60);

/// Our own messages at `level`. Libraries only warn, because their detail can hold event data.
pub fn logging<W>(level: Level, writer: W) -> impl Subscriber + Send + Sync
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    let filter = Targets::new()
        .with_default(LevelFilter::WARN)
        .with_target(env!("CARGO_CRATE_NAME"), level);
    registry().with(
        tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(writer)
            .with_filter(filter),
    )
}

/// Replaces the default panic message, whose text can hold anything, with only its place.
pub(crate) fn hide_panic_text() {
    panic::set_hook(Box::new(|panic| {
        let place = panic.location().map(ToString::to_string);
        let place = place.unwrap_or_default();
        // Not `eprintln`, which would itself panic if this fails.
        let _ = writeln!(io::stderr(), "the program crashed at {place}");
    }));
}

#[allow(clippy::print_stderr)] // Logging starts only once the settings are known.
pub async fn main(arguments: &[String], files: Files) -> ExitCode {
    hide_panic_text();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match arguments[..] {
        [] => {}
        ["healthcheck"] => {
            return if health::is_healthy(&config::health_file(&*files)) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
        }
        ["import-old-bot", old] => return import(old, false, &files),
        ["import-old-bot", old, "--save"] => return import(old, true, &files),
        _ => {
            eprintln!("usage: bot [healthcheck | import-old-bot <file> [--save]]");
            return ExitCode::from(2);
        }
    }
    let (config, registry) = match Config::load(&*files) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    // Fails only when logging already runs, as in tests.
    let _ = tracing::subscriber::set_global_default(logging(config.log_level, std::io::stderr));
    run(config, registry, files, vec![], shutdown()).await
}

#[allow(clippy::print_stderr, clippy::print_stdout)] // An operator runs this by hand.
fn import(old: &str, save: bool, files: &Files) -> ExitCode {
    match old_bot::import(Path::new(old), &config::database_file(&**files), save) {
        Ok(report) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Nothing was imported: {error}.");
            ExitCode::FAILURE
        }
    }
}

/// Runs the bot until `shutdown` resolves or it has to stop. It also stops when the dashboard has
/// new settings, and Docker then starts it with them.
///
/// `config` and `registry` come from `files`. `extra` are features that only tests add.
pub async fn run(
    mut config: Config,
    mut registry: Registry,
    files: Files,
    extra: Vec<Arc<dyn Feature>>,
    shutdown: impl Future<Output = ()>,
) -> ExitCode {
    tokio::pin!(shutdown);
    let store = match Store::open(&config.database) {
        Ok(store) => store,
        Err(error) => {
            tracing::error!("cannot open the database: {error}");
            return ExitCode::FAILURE;
        }
    };
    match settings::claim(&store, config.guild_id).await {
        Ok(true) => {}
        Ok(false) => {
            tracing::error!(
                "the database belongs to another server than DISCORD_GUILD_ID names; go back to \
                 that server's ID, or start with a new database"
            );
            return stay_unhealthy(&config, shutdown).await;
        }
        Err(error) => {
            tracing::error!("cannot read which server the database belongs to: {error}");
            return ExitCode::FAILURE;
        }
    }
    outbound::install_tls();
    let mut follower = None;
    if let Some(dashboard) = registry.dashboard.take() {
        let services = registry.services.clone();
        let following = async {
            let loaded = Follower::load(files, services, dashboard, store.clone()).await;
            let mut following = loaded.map_err(|error| {
                tracing::error!("cannot read the settings from the dashboard: {error}");
            })?;
            // Before the bot does anything with settings that may be out of date.
            following.check().await;
            following.remember_roles().await.map_err(|error| {
                tracing::error!("cannot save what the roles are for: {error}");
            })?;
            let loaded = following.settings().map_err(|error| {
                tracing::error!("{error}");
            })?;
            Ok::<_, ()>((following, loaded))
        };
        let following = tokio::select! {
            () = &mut shutdown => return ExitCode::SUCCESS,
            following = following => following,
        };
        let Ok((following, loaded)) = following else {
            return ExitCode::FAILURE;
        };
        (config, registry) = loaded;
        follower = Some(following);
    } else {
        match settings::left_over(&store).await {
            Ok(false) => {}
            Ok(true) => {
                tracing::error!(
                    "the database has settings from the dashboard, but no dashboard is set up, so \
                     the bot stays in practice mode; set up the roles feature again, or start with \
                     a new database"
                );
                config.practice_mode = true;
                config.settings_fit = false;
            }
            Err(error) => {
                tracing::error!("cannot read the settings from the dashboard: {error}");
                return ExitCode::FAILURE;
            }
        }
    }
    registry.features.extend(extra);
    tracing::info!(practice_mode = config.practice_mode, features = ?registry, "starting");
    let discord = Arc::new(Rest::new(
        &config.discord_token,
        config.guild_id,
        registry.officer_channel,
        registry.services.discord_host(),
    ));
    let commands: Vec<_> = registry
        .features
        .iter()
        .flat_map(|feature| feature.commands())
        .collect();
    let context = context(&config, &registry, store, discord.clone());
    let (officer_role, checked) = (registry.officer_role, discord.clone());
    tokio::spawn(async move {
        // The bot works without them, so a failure here must not stop it.
        if let Err(error) = discord.set_commands(commands).await {
            tracing::error!("the slash commands could not be set: {error}");
        }
    });
    let new_settings = match follower {
        Some(follower) => Either::Left(follower.follow(context.clone())),
        None => Either::Right(std::future::pending()),
    };
    let log_unusable = async {
        settings::log_unusable(&checked, officer_role).await;
        std::future::pending::<()>().await;
    };
    let shutdown = async {
        tokio::select! {
            () = &mut shutdown => {}
            () = new_settings => {}
            () = log_unusable => {}
        }
    };
    tokio::pin!(shutdown);
    let gateway = Gateway {
        token: config.discord_token,
        health_file: config.health_file,
        silence_limit: SILENCE_LIMIT,
        health_interval: health::INTERVAL,
        url: registry.services.gateway_url(),
        settings_fit: config.settings_fit,
    };
    match discord::run(&gateway, registry.features, context, &mut shutdown).await {
        Ok(()) => {
            tracing::info!("stopped");
            ExitCode::SUCCESS
        }
        Err(error) => {
            tracing::error!("{error}");
            if error == GatewayError::Refused {
                // Docker restarts a bot that exits, and each restart uses up a sign-in. Stay up
                // and unhealthy until a person has fixed the cause.
                shutdown.await;
            }
            ExitCode::FAILURE
        }
    }
}

/// Docker restarts a bot that exits, which cannot help here. Waits until a person stops it.
async fn stay_unhealthy(config: &Config, shutdown: impl Future<Output = ()>) -> ExitCode {
    if let Err(error) = health::record(&config.health_file, false) {
        tracing::warn!(kind = ?error.kind(), "the health file could not be updated");
    }
    shutdown.await;
    ExitCode::FAILURE
}

/// Sends as these settings say.
pub(crate) fn outbound(
    config: &Config,
    registry: &Registry,
    store: Store,
    discord: &Arc<Rest>,
) -> Outbound {
    let senders = Senders {
        direct_messages: discord.clone(),
        channels: discord.clone(),
        mail: registry.mail.clone().unwrap_or_else(|| Arc::new(NotSetUp)),
        accounts: registry
            .account_list
            .clone()
            .unwrap_or_else(|| Arc::new(NotSetUp)),
        roles: discord.clone(),
        nicknames: discord.clone(),
        officers: discord.clone(),
    };
    let clock = registry.services.clock.clone();
    let outbound = Outbound::new(senders, config.practice_mode, store, clock);
    let Some(channel) = registry.officer_channel else {
        return outbound;
    };
    let audience = registry.officer_audience.clone();
    let channel = OfficerChannel::new(channel, audience, discord.clone());
    outbound.with_officer_channel(Arc::new(channel))
}

fn context(config: &Config, registry: &Registry, store: Store, discord: Arc<Rest>) -> Context {
    let outbound = outbound(config, registry, store.clone(), &discord);
    Context {
        guild: config.guild_id,
        outbound,
        store,
        clock: registry.services.clock.clone(),
        interactions: discord.clone(),
        members: discord.clone(),
        history: discord,
        member_lookup: registry
            .member_lookup
            .clone()
            .unwrap_or_else(|| Arc::new(NotSetUp)),
        vitals: Arc::default(),
    }
}

/// Resolves on Ctrl+C or when the container is stopped.
async fn shutdown() {
    let stop = async {
        match signal(SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    tokio::select! {
        () = stop => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{pin::pin, process::Command};

    /// Tells this test program to wait for the signal to stop, instead of testing.
    const WAIT: &str = "TEST_WAIT_TO_BE_STOPPED";

    /// In a program of its own: once a program has listened for the signal, the signal no longer
    /// ends it. A test that never ends could then not be stopped.
    #[test]
    fn the_bot_runs_until_it_is_told_to_stop() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "app::tests::waits_to_be_stopped"])
            .env(WAIT, "1")
            .output()
            .unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(output.status.success(), "{text}");
        assert!(text.contains("1 passed"), "{text}");
    }

    #[tokio::test]
    async fn waits_to_be_stopped() {
        if std::env::var_os(WAIT).is_none() {
            return;
        }
        let mut stopped = pin!(shutdown());
        // Asking once also starts listening, so the signal cannot end the test program.
        let early = tokio::select! {
            biased;
            () = &mut stopped => true,
            () = std::future::ready(()) => false,
        };
        assert!(!early);
        let stop = format!("kill -TERM {}", std::process::id());
        let sent = Command::new("sh").args(["-c", &stop]).status().unwrap();
        assert!(sent.success());
        let wait = Duration::from_secs(20);
        tokio::time::timeout(wait, stopped).await.unwrap();
    }

    #[test]
    fn a_long_wait_to_sign_in_is_not_silence() {
        assert!(SILENCE_LIMIT > discord::LONGEST_SIGN_IN_WAIT);
    }
}
