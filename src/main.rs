use std::process::ExitCode;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let command = std::env::args().nth(1);
    public_server_bot::app::main(command.as_deref(), &public_server_bot::config::environment).await
}
