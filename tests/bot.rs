//! Runs the real program. None of these runs reaches the network.

use public_server_bot::{health, testing::TOKEN};
use std::{
    path::Path,
    process::{Command, Output},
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
