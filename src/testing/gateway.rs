//! A fake Discord gateway: a WebSocket server that the test scripts.

use super::{BOT, GUILD, local, payloads::user, within};
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{
    WebSocketStream, accept_async,
    tungstenite::{Message, protocol::CloseFrame},
};

pub struct FakeGateway {
    listener: TcpListener,
    pub url: String,
}

impl FakeGateway {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        Self { listener, url }
    }

    /// Accepts a connection, says hello and returns it with the bot's identify or resume.
    pub async fn accept(&self) -> (Connection, Value) {
        let stream = within(local::accept(&self.listener)).await;
        let mut connection = Connection(accept_async(stream).await.unwrap());
        connection
            .send(json!({"op": 10, "s": null, "t": null, "d": {"heartbeat_interval": 45_000}}))
            .await;
        let first = connection.receive(&[2, 6]).await;
        (connection, first)
    }

    /// Accepts a new session in the test server.
    pub async fn accept_ready(&self) -> (Connection, Value) {
        let (mut connection, identify) = self.accept().await;
        connection.dispatch(1, "READY", self.ready(GUILD)).await;
        (connection, identify)
    }

    #[must_use]
    pub fn ready(&self, guild: u64) -> Value {
        json!({
            "v": 10,
            "application": {"id": "101", "flags": 0},
            "guilds": [{"id": guild.to_string(), "unavailable": true}],
            "resume_gateway_url": self.url,
            "session_id": "synthetic-session",
            "user": user(BOT, true),
        })
    }
}

pub struct Connection(WebSocketStream<TcpStream>);

impl Connection {
    async fn send(&mut self, payload: Value) {
        self.0
            .send(Message::text(payload.to_string()))
            .await
            .unwrap();
    }

    /// Sends the bot an event.
    pub async fn dispatch(&mut self, sequence: u64, event: &str, data: Value) {
        self.send(json!({"op": 0, "s": sequence, "t": event, "d": data}))
            .await;
    }

    /// The next payload with one of these opcodes.
    async fn receive(&mut self, opcodes: &[u64]) -> Value {
        loop {
            if let Message::Text(text) = self.0.next().await.unwrap().unwrap() {
                let payload: Value = serde_json::from_str(&text).unwrap();
                if opcodes.iter().any(|opcode| payload["op"] == *opcode) {
                    return payload;
                }
            }
        }
    }

    /// Waits until the bot has read every event up to this one. It asks for a heartbeat, whose
    /// answer names the last event read.
    pub async fn synced(&mut self, sequence: u64) {
        self.send(json!({"op": 1, "s": null, "t": null, "d": null}))
            .await;
        while self.receive(&[1]).await["d"] != sequence {}
    }

    pub async fn close(&mut self, code: u16) {
        let frame = CloseFrame {
            code: code.into(),
            reason: "".into(),
        };
        self.0.close(Some(frame)).await.unwrap();
    }

    /// Waits for the bot to close the connection, and returns its code.
    pub async fn closed(&mut self) -> Option<u16> {
        while let Some(message) = self.0.next().await {
            if let Ok(Message::Close(frame)) = message {
                // Completes the closing handshake.
                while self.0.next().await.is_some() {}
                return frame.map(|frame| frame.code.into());
            }
        }
        None
    }
}
