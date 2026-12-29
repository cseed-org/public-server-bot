//! Sends email with Resend.

use crate::{
    Boxed,
    error::SendError,
    outbound::{Mail, MailSender, read_answer},
};
use reqwest::{StatusCode, header::RETRY_AFTER};
use secrecy::{ExposeSecret as _, SecretString};
use serde_json::json;
use std::time::Duration;
use tokio::time;

const TRIES: u32 = 3;
/// For all tries together. After that, the person asks for a new code.
const TIME_LIMIT: Duration = Duration::from_secs(50);
const LONGEST_WAIT: Duration = Duration::from_secs(10);

const UNREACHABLE: SendError = SendError::Temporary("Resend could not be reached");

pub(super) struct Resend {
    client: reqwest::Client,
    url: String,
    key: SecretString,
    from: String,
    reply_to: Option<String>,
    /// How long to wait between tries, unless Resend says.
    pub pause: Duration,
}

impl Resend {
    pub(super) const fn new(
        client: reqwest::Client,
        url: String,
        key: SecretString,
        from: String,
        reply_to: Option<String>,
    ) -> Self {
        Self {
            client,
            url,
            key,
            from,
            reply_to,
            pause: Duration::from_secs(1),
        }
    }

    /// The error comes with how long to wait, if trying again makes sense.
    async fn try_once(&self, mail: &Mail) -> Result<(), (SendError, Option<Duration>)> {
        let mut body = json!({
            "from": self.from,
            "to": [mail.to.expose_secret()],
            "subject": mail.subject,
            "text": mail.text.expose_secret(),
        });
        if let Some(reply_to) = &self.reply_to {
            body["reply_to"] = json!(reply_to);
        }
        let soon = Some(self.pause);
        let response = self
            .client
            .post(format!("{}/emails", self.url))
            .bearer_auth(self.key.expose_secret())
            .header("Idempotency-Key", &mail.idempotency_key)
            .json(&body)
            .send()
            .await
            .map_err(|_| (UNREACHABLE, soon))?;
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        let wait = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|value| value.to_str().ok()?.parse().ok())
            .map_or(self.pause, Duration::from_secs);
        // Only searched for Resend's own error names, because it can repeat the address.
        let body = read_answer(response, super::ANSWER_LIMIT)
            .await
            .unwrap_or_default();
        let answer = String::from_utf8_lossy(&body);
        Err(match status {
            StatusCode::TOO_MANY_REQUESTS if answer.contains("quota_exceeded") => {
                (SendError::Refused("Resend's email quota is used up"), None)
            }
            StatusCode::TOO_MANY_REQUESTS => (
                SendError::Temporary("Resend got too many requests"),
                Some(wait),
            ),
            StatusCode::CONFLICT if answer.contains("concurrent_idempotent_requests") => {
                (SendError::Temporary("Resend is still sending"), soon)
            }
            status if status.is_server_error() => {
                (SendError::Temporary("Resend is unavailable"), Some(wait))
            }
            _ => (
                SendError::Refused("Resend refused the email; check its key and the sender"),
                None,
            ),
        })
    }

    async fn send_with_retries(&self, mail: &Mail) -> Result<(), SendError> {
        let mut tries = 1;
        let mut may_have_it = false;
        loop {
            match self.try_once(mail).await {
                Ok(()) => return Ok(()),
                Err((_, Some(wait))) if tries < TRIES && wait <= LONGEST_WAIT => {
                    may_have_it = true;
                    time::sleep(wait).await;
                    tries += 1;
                }
                // `Refused` promises that Resend has not taken the email in any try.
                Err((SendError::Refused(reason), _)) if may_have_it => {
                    return Err(SendError::Temporary(reason));
                }
                Err((error, _)) => return Err(error),
            }
        }
    }
}

impl MailSender for Resend {
    fn send<'a>(&'a self, mail: &'a Mail) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            time::timeout(TIME_LIMIT, self.send_with_retries(mail))
                .await
                .unwrap_or(Err(UNREACHABLE))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::http::{FakeHttp, client, raw};
    use serde_json::Value;

    fn mail() -> Mail {
        Mail {
            to: "a@uw.edu".into(),
            subject: "Subject".into(),
            text: "Text".into(),
            idempotency_key: "verification-1".into(),
        }
    }

    async fn send(status: u16, body: Value) -> (Result<(), SendError>, FakeHttp) {
        let server = FakeHttp::start(vec![("POST /emails", status, body)]).await;
        let mut resend = Resend::new(
            client(),
            server.url.clone(),
            "synthetic-key".into(),
            "cseed <bot@example.com>".into(),
            Some("questions@example.com".into()),
        );
        resend.pause = Duration::ZERO;
        (resend.send(&mail()).await, server)
    }

    #[tokio::test]
    async fn an_email_is_sent_once() {
        let (result, server) = send(200, json!({"id": "1"})).await;
        assert_eq!(result, Ok(()));
        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        let headers = &requests[0].headers;
        assert!(headers.contains("authorization: bearer synthetic-key"));
        assert!(headers.contains("idempotency-key: verification-1"));
        assert!(headers.contains("user-agent: public-server-bot/"));
        assert_eq!(
            serde_json::from_str::<Value>(&requests[0].body).unwrap(),
            json!({
                "from": "cseed <bot@example.com>",
                "to": ["a@uw.edu"],
                "reply_to": "questions@example.com",
                "subject": "Subject",
                "text": "Text",
            })
        );
    }

    #[tokio::test]
    async fn oversized_answer_uses_the_status_for_retries() {
        let (short, expected) = send(429, json!({})).await;
        let message = format!("{}quota_exceeded", "x".repeat(64 * 1024));
        let (long, actual) = send(429, json!({"message": message})).await;
        assert_eq!(long, short);
        assert_eq!(actual.requests().len(), expected.requests().len());
    }

    #[tokio::test]
    async fn oversized_answer_keeps_the_wait_that_resend_asks_for() {
        let wait = LONGEST_WAIT.as_secs() + 1;
        let body = "x".repeat(super::super::ANSWER_LIMIT + 1);
        let (url, requests) = raw(format!(
            "HTTP/1.1 429 Synthetic\r\nconnection: close\r\nretry-after: {wait}\r\n\
             content-length: {}\r\n\r\n{body}",
            body.len()
        ))
        .await;
        let mut resend = Resend::new(client(), url, "key".into(), "a@b.c".into(), None);
        resend.pause = Duration::ZERO;
        let error = resend.send(&mail()).await.unwrap_err();
        assert!(matches!(error, SendError::Temporary(_)), "{error:?}");
        // The wait is too long to try again. Other programs may look at the port, so count emails.
        let mut requests = requests.lock().unwrap().clone();
        requests.retain(|request| request.line == "POST /emails");
        assert_eq!(requests.len(), 1);
    }

    #[tokio::test]
    async fn only_failures_that_may_pass_are_tried_again() {
        let named = |name: &str| json!({"name": name, "message": "to a@uw.edu"});
        let cases = [
            (500, named("application_error"), 3),
            (503, named("service_unavailable"), 3),
            (429, named("rate_limit_exceeded"), 3),
            (409, named("concurrent_idempotent_requests"), 3),
            (409, named("invalid_idempotent_request"), 1),
            (429, named("daily_quota_exceeded"), 1),
            (429, named("monthly_quota_exceeded"), 1),
            (401, named("missing_api_key"), 1),
            (403, named("validation_error"), 1),
            (422, named("validation_error"), 1),
        ];
        for (status, body, tries) in cases {
            let (result, server) = send(status, body.clone()).await;
            let error = result.unwrap_err();
            assert_eq!(server.requests().len(), tries, "{status} {body}");
            assert_eq!(matches!(error, SendError::Temporary(_)), tries > 1);
            assert!(!error.to_string().contains('@'));
            let keys: Vec<_> = server
                .requests()
                .iter()
                .map(|request| request.headers.contains("idempotency-key: verification-1"))
                .collect();
            assert!(keys.iter().all(|same| *same));
        }
    }

    #[tokio::test]
    async fn an_unreachable_service_is_a_passing_failure() {
        let mut resend = Resend::new(
            client(),
            "http://127.0.0.1:9".into(),
            "synthetic-key".into(),
            "bot@example.com".into(),
            None,
        );
        resend.pause = Duration::ZERO;
        assert_eq!(resend.send(&mail()).await, Err(UNREACHABLE));
    }

    /// The first try may have worked although its answer was an error, so the refusal of the second
    /// does not prove that no email went out.
    #[tokio::test]
    async fn a_refusal_after_an_unclear_try_is_not_a_promise() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let both = tokio::spawn(async move {
            for status in [500, 403] {
                let mut stream = crate::testing::local::accept(&listener).await;
                let mut request = Vec::new();
                while !request.ends_with(b"}") {
                    request.push(stream.read_u8().await.unwrap());
                }
                let answer = format!(
                    "HTTP/1.1 {status} Synthetic\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                );
                stream.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        let mut resend = Resend::new(client(), url, "key".into(), "a@b.c".into(), None);
        resend.pause = Duration::ZERO;
        let error = resend.send(&mail()).await.unwrap_err();
        assert!(matches!(error, SendError::Temporary(_)), "{error:?}");
        crate::testing::within(both).await.unwrap();
    }
}
