//! Errors for the calling crate.

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Proto(#[from] teams_proto::Error),
    #[error("{op}: HTTP {status}: {body}")]
    Status {
        op: &'static str,
        status: u16,
        body: String,
    },
    #[error("protocol: {0}")]
    Protocol(String),
    #[error("media: {0}")]
    Media(String),
    #[error("audio: {0}")]
    Audio(String),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// The service answered that the call or conversation is not there (any more): a request to
    /// leave it that gets this has nothing left to do.
    pub fn is_call_gone(&self) -> bool {
        matches!(
            self,
            Error::Status {
                status: 404 | 410,
                ..
            }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(status: u16) -> Error {
        Error::Status {
            op: "leave",
            status,
            body: "{}".into(),
        }
    }

    #[test]
    fn a_404_or_410_says_the_call_is_gone() {
        assert!(status(404).is_call_gone());
        assert!(status(410).is_call_gone());
    }

    #[test]
    fn other_failures_are_not_a_gone_call() {
        assert!(!status(500).is_call_gone());
        assert!(!status(403).is_call_gone());
        assert!(!Error::Media("x".into()).is_call_gone());
    }
}
