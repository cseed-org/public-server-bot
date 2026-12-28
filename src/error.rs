use std::fmt;

/// A failure described by fixed text. Library errors can quote messages, emails or tokens, so
/// they are turned into one of these before anything can log them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failure(pub &'static str);

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Failure {}

/// Why something could not be sent. It says whether trying again makes sense.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    /// The person does not accept messages from the bot (Discord 50007). Never retry.
    Closed,
    /// Discord limits the bot's direct messages (40003). Stop sending them for now.
    Limited,
    /// It will keep failing until someone changes a setting.
    Refused(&'static str),
    /// It may work later.
    Temporary(&'static str),
}

impl SendError {
    /// Whether it will not pass by itself.
    #[must_use]
    pub const fn is_lasting(self) -> bool {
        matches!(self, Self::Refused(_) | Self::Limited)
    }
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        Failure::from(*self).fmt(f)
    }
}

impl std::error::Error for SendError {}

impl From<Failure> for SendError {
    fn from(failure: Failure) -> Self {
        Self::Temporary(failure.0)
    }
}

impl From<SendError> for Failure {
    fn from(error: SendError) -> Self {
        Self(match error {
            SendError::Closed => "the person does not accept messages from the bot",
            SendError::Limited => "Discord is limiting the bot's direct messages",
            SendError::Refused(reason) | SendError::Temporary(reason) => reason,
        })
    }
}
