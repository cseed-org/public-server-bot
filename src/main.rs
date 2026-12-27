use std::{process::ExitCode, sync::Arc};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let command = std::env::args().nth(1);
    let settings = Arc::new(public_server_bot::config::environment);
    public_server_bot::app::main(command.as_deref(), settings).await
}
