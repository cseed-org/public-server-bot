//! Alone in its file, because each file is its own program: another test's collector would hide
//! what this one looks for.

use public_server_bot::testing::Logs;
use tracing::Level;

fn line() {
    tracing::info!(target: "public_server_bot", "synthetic line");
}

#[test]
fn a_line_that_another_thread_reaches_first_is_still_collected() {
    let (logs, _guard) = Logs::collect(Level::INFO);
    // This thread collects nothing.
    std::thread::spawn(line).join().unwrap();
    line();
    assert_eq!(logs.text().matches("synthetic line").count(), 1);
}
