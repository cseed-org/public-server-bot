//! Start-up, logging and shutdown.

use crate::{
    config::{self, Config},
    discord::{self, Gateway, GatewayError, rest::Rest},
    error::SendError,
    features::{Context, Feature, Registry},
    health,
    officer_channel::OfficerChannel,
    outbound::{self, NotSetUp, Outbound, Senders},
    settings::{self, Files, Follower},
    store::Store,
};
use futures_util::future::Either;
use std::{
    io::{self, Write as _},
    panic,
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

/// How long to wait before setting the slash commands again. Each wait is twice the one before.
const FIRST_PAUSE: Duration = Duration::from_secs(10);
const LONGEST_PAUSE: Duration = Duration::from_secs(60 * 60);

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
    match arguments {
        [] => {}
        [command] if command == "healthcheck" => {
            return if health::is_healthy(&config::health_file(&*files)) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
        }
        _ => {
            eprintln!("usage: bot [healthcheck]");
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
    let mut used = files.clone();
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
        used = following.used();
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
    match settings::claim_roles(&store, used, !config.practice_mode).await {
        Ok(true) => {}
        Ok(false) => return stay_unhealthy(&config, shutdown).await,
        Err(error) => {
            tracing::error!("cannot check or save what the roles are for: {error}");
            return ExitCode::FAILURE;
        }
    }
    if let Some(following) = &follower {
        tokio::select! {
            () = &mut shutdown => return ExitCode::SUCCESS,
            () = following.tell_changes() => {}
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
    let officer_role = registry.officer_role;
    let new_settings = match follower {
        Some(follower) => Either::Left(follower.follow(context.clone())),
        None => Either::Right(std::future::pending()),
    };
    // The bot works without either, so they must not stop it.
    let beside = async {
        tokio::join!(
            settings::log_unusable(&discord, officer_role),
            set_commands(|| discord.set_commands(commands.clone())),
        );
        std::future::pending::<()>().await;
    };
    let shutdown = async {
        tokio::select! {
            () = &mut shutdown => {}
            () = new_settings => {}
            () = beside => {}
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

/// Tries again only if the failure may pass by itself.
async fn set_commands<Attempt>(attempt: impl Fn() -> Attempt)
where
    Attempt: Future<Output = Result<(), SendError>>,
{
    let mut pause = FIRST_PAUSE;
    loop {
        match attempt().await {
            Ok(()) => return,
            Err(error @ SendError::Temporary(_)) => {
                tracing::warn!(
                    "the slash commands could not be set, next try in {} seconds: {error}",
                    pause.as_secs()
                );
            }
            Err(error) => {
                tracing::error!("the slash commands could not be set: {error}");
                return;
            }
        }
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(LONGEST_PAUSE);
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
    use std::{cell::RefCell, pin::pin, process::Command};
    use tokio::time::Instant;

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

    /// The seconds from the start to each try, when Discord gives these answers in turn.
    async fn tries(answers: Vec<Result<(), SendError>>) -> Vec<u64> {
        let start = Instant::now();
        let (answers, tries) = (RefCell::new(answers.into_iter()), RefCell::default());
        set_commands(|| {
            let tries: &RefCell<Vec<u64>> = &tries;
            tries.borrow_mut().push(start.elapsed().as_secs());
            std::future::ready(answers.borrow_mut().next().unwrap())
        })
        .await;
        assert_eq!(answers.borrow().len(), 0, "it must not give up early");
        tries.into_inner()
    }

    #[tokio::test(start_paused = true)]
    async fn slash_commands_are_set_again_after_an_outage() {
        let outage = Err(SendError::Temporary("synthetic"));
        assert_eq!(tries(vec![outage, Ok(())]).await, [0, 10]);

        let mut long = vec![outage; 12];
        long.push(Ok(()));
        let tries = tries(long).await;
        let pauses: Vec<_> = tries.windows(2).map(|pair| pair[1] - pair[0]).collect();
        let expected = [10, 20, 40, 80, 160, 320, 640, 1280, 2560, 3600, 3600, 3600];
        assert_eq!(pauses, expected);
    }

    #[tokio::test(start_paused = true)]
    async fn refused_slash_commands_are_not_sent_again() {
        let refused = Err(SendError::Refused("synthetic"));
        assert_eq!(tries(vec![refused]).await, [0]);
    }

    #[test]
    fn a_long_wait_to_sign_in_is_not_silence() {
        assert!(SILENCE_LIMIT > discord::LONGEST_SIGN_IN_WAIT);
    }
}
