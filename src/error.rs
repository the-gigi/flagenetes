use crate::FlagType;

/// What can go wrong when reading or writing a flag.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// Kubernetes doesn't allow this key in a ConfigMap.
    #[error("invalid flag key {0:?}: use letters, digits, '-', '_' and '.'")]
    InvalidKey(String),

    /// The stored value can't be read as the requested type.
    #[error("flag {key:?} is {value:?} in {}, which isn't a valid {expected}", env_var.as_deref().unwrap_or("the ConfigMap"))]
    WrongType {
        /// The flag key.
        key: String,
        /// The value as stored.
        value: String,
        /// The type the caller asked for.
        expected: FlagType,
        /// The environment variable it came from, or `None` for the ConfigMap.
        env_var: Option<String>,
    },

    /// A float flag can't be set to an infinity or NaN.
    #[error("a float flag must be a finite number, not {0}")]
    NotFinite(f64),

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
