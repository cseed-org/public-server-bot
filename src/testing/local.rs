//! Connections to a fake server on this computer.

use tokio::net::{TcpListener, TcpStream};

/// The next connection that is not [`is_stray`]. Use it wherever a test listens by itself.
pub async fn accept(listener: &TcpListener) -> TcpStream {
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        if !is_stray(&stream).await {
            return stream;
        }
    }
}

/// Whether another program on this computer opened the connection. Some look at every new port:
/// they send nothing, or ask for `localhost`. The bot asks for the address that the fake gave it,
/// so even a wrong request from it is never stray.
pub(super) async fn is_stray(stream: &TcpStream) -> bool {
    let mut start = [0; 4096];
    let Ok(size @ 1..) = stream.peek(&mut start).await else {
        return true;
    };
    let start = String::from_utf8_lossy(&start[..size]).to_lowercase();
    // The last line may be incomplete.
    let lines = start.rsplit_once("\r\n").map_or("", |(lines, _)| lines);
    let host = lines.lines().find_map(|line| line.strip_prefix("host:"));
    host.is_some_and(|host| host.trim() != stream.local_addr().unwrap().to_string())
}
