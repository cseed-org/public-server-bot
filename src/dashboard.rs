//! Requests to the officer dashboard. The features that ask it share one address and one token.

use reqwest::{RequestBuilder, Response, StatusCode};
use secrecy::{ExposeSecret as _, SecretString};
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct Dashboard {
    pub client: reqwest::Client,
    /// Without a slash at the end.
    pub url: String,
    /// The dashboard's own service token.
    pub token: SecretString,
    /// Cloudflare Access lets a request through to the dashboard only with these two.
    pub access_id: SecretString,
    pub access_secret: SecretString,
}

/// Why the dashboard gave no answer. What it means for a feature, the feature says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoAnswer {
    Unreachable,
    /// The dashboard or Cloudflare Access refused the bot, and it is not clear which.
    Refused,
    /// The dashboard's token expired or was revoked.
    BadToken,
    /// The token lacks the scope for this request.
    MissingScope,
    /// Cloudflare Access sent the bot to its sign-in page.
    SignIn,
    /// It does not accept what the bot sent, which is a mistake in the bot.
    Invalid,
    /// Any other status, such as 404 from a dashboard that is older than the bot.
    Failed,
    /// Not JSON, or too long.
    Unreadable,
}

impl Dashboard {
    /// Reads JSON of at most `limit` bytes from this path, which starts with a slash.
    pub async fn get(&self, path: &str, limit: usize) -> Result<Value, NoAnswer> {
        self.ask(self.client.get(self.address(path)), limit).await
    }

    /// Sends JSON to this path, and reads a short answer in JSON.
    pub async fn post(&self, path: &str, body: &Value) -> Result<Value, NoAnswer> {
        let request = self.client.post(self.address(path)).json(body);
        self.ask(request, 1024).await
    }

    fn address(&self, path: &str) -> String {
        format!("{}{path}", self.url)
    }

    async fn ask(&self, request: RequestBuilder, limit: usize) -> Result<Value, NoAnswer> {
        let response = request
            .bearer_auth(self.token.expose_secret())
            .header("CF-Access-Client-Id", self.access_id.expose_secret())
            .header(
                "CF-Access-Client-Secret",
                self.access_secret.expose_secret(),
            )
            .send()
            .await
            .map_err(|_| NoAnswer::Unreachable)?;
        match response.status() {
            StatusCode::OK => read(response, limit).await,
            status @ (StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => {
                // Cloudflare Access answers with these too. Only the dashboard's own errors look
                // like {"error": {"code": "…"}}.
                let body: Value = read(response, limit).await.unwrap_or_default();
                Err(if !body["error"]["code"].is_string() {
                    NoAnswer::Refused
                } else if status == StatusCode::UNAUTHORIZED {
                    NoAnswer::BadToken
                } else {
                    NoAnswer::MissingScope
                })
            }
            // Cloudflare Access sends a request it does not accept to its sign-in page.
            status if status.is_redirection() => Err(NoAnswer::SignIn),
            StatusCode::BAD_REQUEST | StatusCode::PAYLOAD_TOO_LARGE => Err(NoAnswer::Invalid),
            _ => Err(NoAnswer::Failed),
        }
    }
}

/// Stops at the limit, so that no answer can use up the memory.
async fn read(mut response: Response, limit: usize) -> Result<Value, NoAnswer> {
    let mut body = Vec::new();
    while let Some(part) = response.chunk().await.map_err(|_| NoAnswer::Unreadable)? {
        if body.len() + part.len() > limit {
            return Err(NoAnswer::Unreadable);
        }
        body.extend_from_slice(&part);
    }
    serde_json::from_slice(&body).map_err(|_| NoAnswer::Unreadable)
}
