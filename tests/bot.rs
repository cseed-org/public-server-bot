//! Runs the real program. None of these runs reaches the network.

use public_server_bot::{app, health, privacy_check, testing::TOKEN};
use std::{
    path::Path,
    process::{Command, Output},
    sync::Arc,
};

fn bot(dir: &Path, arguments: &[&str], settings: &[(&str, &str)]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bot"))
        .args(arguments)
        .current_dir(dir)
        .envs(settings.iter().copied())
        .env("HEALTH_FILE", dir.join("health"))
        .output()
        .unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

#[test]
fn healthcheck_reads_the_health_file() {
    let dir = tempfile::tempdir().unwrap();
    let check = || bot(dir.path(), &["healthcheck"], &[]).status.code();
    assert_eq!(check(), Some(1));
    health::record(&dir.path().join("health"), true).unwrap();
    assert_eq!(check(), Some(0));
}

#[test]
fn bad_settings_stop_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let output = bot(dir.path(), &[], &[("DISCORD_GUILD_ID", "wrong-guild")]);
    assert_eq!(output.status.code(), Some(2));
    let text = stderr(&output);
    assert!(text.contains("DISCORD_TOKEN_FILE is not set"), "{text}");
    assert!(!text.contains("wrong-guild"), "{text}");
    assert_eq!(bot(dir.path(), &["other"], &[]).status.code(), Some(2));
}

#[test]
fn an_unusable_database_stops_the_start() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("token"), TOKEN).unwrap();
    let settings = [
        ("DISCORD_TOKEN_FILE", "token"),
        ("DISCORD_GUILD_ID", "200"),
        ("DATABASE_FILE", "missing/bot.sqlite3"),
    ];
    let output = bot(dir.path(), &[], &settings);
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(text.contains("cannot open the database"), "{text}");
    assert!(!text.contains(TOKEN), "{text}");
}

#[test]
fn the_privacy_check_does_not_start_without_settings() {
    let output = Command::new(env!("CARGO_BIN_EXE_privacy_check"))
        .env_clear()
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let text = stderr(&output);
    assert!(text.contains("PRIVACY_CHECK_TEST_SERVER"), "{text}");
}

/// Tells this test program to crash instead of testing, after one program's own start.
const CRASH: &str = "TEST_CRASH_AFTER";

#[tokio::test]
async fn a_crash_logs_only_its_place() {
    const PRIVATE: &str = "private-words";
    let nothing = |_: &str| None;
    match std::env::var(CRASH).as_deref() {
        Ok("bot") => {
            let check = ["healthcheck".to_owned()];
            let _ = app::main(&check, Arc::new(nothing)).await;
        }
        Ok("privacy_check") => drop(privacy_check::main(&nothing).await),
        _ => {
            for program in ["bot", "privacy_check"] {
                let output = Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "a_crash_logs_only_its_place", "--nocapture"])
                    .env(CRASH, program)
                    .output()
                    .unwrap();
                let text = stderr(&output) + &String::from_utf8(output.stdout).unwrap();
                assert!(
                    text.contains("the program crashed at tests/bot.rs:"),
                    "{text}"
                );
                assert!(!text.contains(PRIVATE), "{text}");
            }
            return;
        }
    }
    let crashed = tokio::spawn(async { panic!("{PRIVATE}") });
    assert!(crashed.await.is_err());
}
