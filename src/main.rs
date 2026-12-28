use std::{io, process::ExitCode, sync::Arc};

fn main() -> io::Result<ExitCode> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let settings = Arc::new(public_server_bot::config::environment);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        // Slow DNS lookups take a thread each, and compose.yaml allows 64 in the whole container.
        .max_blocking_threads(32)
        .build()?;
    Ok(runtime.block_on(public_server_bot::app::main(&arguments, settings)))
}
