//! Where the services outside the bot are. Always the real ones, except in end-to-end tests.

use crate::{
    clock::{Clock, SystemClock},
    error::Failure,
    outbound, settings,
};
use std::{sync::Arc, time::Duration};

#[derive(Clone)]
pub struct Services {
    pub clock: Arc<dyn Clock>,
    /// How often to ask the dashboard for new settings.
    pub(crate) settings_every: Duration,
    /// Only `testing` sets this.
    pub(crate) fakes: Option<FakeAddresses>,
}

/// Local servers that stand in for the real services.
#[derive(Clone, Debug)]
pub(crate) struct FakeAddresses {
    pub gateway_url: String,
    pub discord_host: String,
    /// The real address of a service, and the fake's.
    pub urls: Vec<(String, String)>,
}

impl Default for Services {
    fn default() -> Self {
        Self {
            clock: Arc::new(SystemClock),
            settings_every: settings::EVERY,
            fakes: None,
        }
    }
}

impl Services {
    /// The address to use for a service with a fixed one, such as `https://api.resend.com`.
    #[must_use]
    pub fn url(&self, real: &str) -> String {
        self.fakes
            .iter()
            .flat_map(|fakes| &fakes.urls)
            .find(|(url, _)| url == real)
            .map_or(real, |(_, fake)| fake)
            .to_owned()
    }

    /// The HTTP client for outside services. See `outbound::client`.
    pub fn client(&self) -> Result<reqwest::Client, Failure> {
        if self.fakes.is_none() {
            return outbound::client();
        }
        outbound::client_builder()
            .build()
            .map_err(|_| Failure("the HTTP client could not be set up"))
    }

    pub(crate) fn gateway_url(&self) -> Option<String> {
        self.fakes.as_ref().map(|fakes| fakes.gateway_url.clone())
    }

    pub(crate) fn discord_host(&self) -> Option<&str> {
        self.fakes.as_ref().map(|fakes| fakes.discord_host.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_replaced_service_gets_another_address() {
        let services = Services {
            fakes: Some(FakeAddresses {
                gateway_url: String::new(),
                discord_host: String::new(),
                urls: vec![("https://one.example".into(), "http://127.0.0.1:1".into())],
            }),
            ..Services::default()
        };
        assert_eq!(services.url("https://one.example"), "http://127.0.0.1:1");
        assert_eq!(services.url("https://two.example"), "https://two.example");
    }
}
