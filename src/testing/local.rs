//! Connections to a fake server on this computer. Some programs look at every new port: they
//! connect and send nothing, or send `HEAD /` for `localhost`. Only those are skipped.

use futures_util::{StreamExt as _, stream::FuturesUnordered};
use tokio::{
    io::AsyncReadExt as _,
    net::{TcpListener, TcpStream},
};

/// The next connection with a request that is not such a look at the port. Use it wherever a test
/// listens by itself.
pub async fn accept(listener: &TcpListener) -> TcpStream {
    // Side by side, because another program may keep a connection open without using it.
    let mut waiting = FuturesUnordered::new();
    loop {
        tokio::select! {
            Some(ready) = waiting.next() => {
                if let Some(stream) = ready {
                    return stream;
                }
            }
            accepted = listener.accept() => waiting.push(with_request(accepted.unwrap().0)),
        }
    }
}

/// The connection once it has a request, which is still unread. `None` if it is to be skipped.
async fn with_request(mut stream: TcpStream) -> Option<TcpStream> {
    let mut first = [0];
    if stream.peek(&mut first).await.ok()? == 0 {
        return None;
    }
    // No other method starts with this letter, and no user of `accept` answers this one.
    if first == *b"H" {
        let head = read_head(&mut stream).await?;
        assert!(is_look(&head), "a wrong request: {head}");
        return None;
    }
    Some(stream)
}

/// Up to the empty line after the headers. `None` if the client closes the connection before.
pub(super) async fn read_head(stream: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.ok()?);
    }
    Some(String::from_utf8(head).unwrap())
}

/// The bot asks for the address that the fake gave it, which is never `localhost`.
pub(super) fn is_look(head: &str) -> bool {
    head.starts_with("HEAD / ") && head.to_lowercase().contains("\r\nhost: localhost:")
}
