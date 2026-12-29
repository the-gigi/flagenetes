use crate::{FlagType, Source};

/// What can go wrong when reading or writing a flag.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The key isn't lowercase letters, digits and inner hyphens.
    #[error("invalid flag key {0:?}: use lowercase letters, digits and inner hyphens")]
    InvalidKey(String),

    /// The stored value can't be read as the requested type.
    #[error("flag {key:?} from {from} is {value:?}, which isn't a valid {expected}")]
    WrongType {
        /// The flag key.
        key: String,
        /// The value as stored.
        value: String,
        /// The type the caller asked for.
        expected: FlagType,
        /// Where the value came from.
        from: Source,
    },

    /// The ConfigMap can't be read right now, so the value may be out of date.
    #[error("can't read the ConfigMap: {0}")]
    Unavailable(String),

    /// The Kubernetes API rejected a request.
    #[error("Kubernetes API request failed: {}", describe(.0))]
    Kubernetes(#[source] Box<kube::Error>),
}

impl From<kube::Error> for Error {
    fn from(error: kube::Error) -> Self {
        Self::Kubernetes(Box::new(error))
    }
}

/// The API server's own message, without the full status dump around it.
fn describe(error: &kube::Error) -> String {
    match error {
        kube::Error::Api(status) if !status.message.is_empty() => status.message.clone(),
        other => other.to_string(),
    }
}
