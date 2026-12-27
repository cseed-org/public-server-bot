//! Checks, on a TEST server, what message text Discord sends the bot. See CONTRIBUTING.md.

use std::process::ExitCode;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    public_server_bot::privacy_check::main(&public_server_bot::config::environment).await
}
