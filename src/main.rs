use std::{process::ExitCode, sync::Arc};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let settings = Arc::new(public_server_bot::config::environment);
    public_server_bot::app::main(&arguments, settings).await
}
