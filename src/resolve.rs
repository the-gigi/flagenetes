//! The lookup order and type conversion, with no I/O.

use std::collections::BTreeMap;
use std::env::VarError;
use std::fmt;

use crate::Error;

/// A flag's value, where it came from and any problem reading it.
#[derive(Debug)]
pub struct Flag<T> {
    /// The value to use. It's always valid, even when `error` is set.
    pub value: T,
    /// Where `value` came from.
    pub source: Source,
    /// What went wrong, if anything did.
    pub error: Option<Error>,
}

/// Where a flag's value came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The ConfigMap.
    ConfigMap,
    /// An environment variable.
    Env,
    /// The default passed by the caller.
    Default,
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ConfigMap => "the ConfigMap",
            Self::Env => "the environment",
            Self::Default => "the default",
        })
    }
}

/// The types a flag can have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlagType {
    /// `true` or `false`, in any case.
    Bool,
    /// A signed 64-bit integer.
    Int,
    /// Any text.
    String,
}

impl FlagType {
    /// Whether `value` can be read as this type.
    #[must_use]
    pub fn accepts(self, value: &str) -> bool {
        match self {
            Self::Bool => bool::parse(value).is_some(),
            Self::Int => i64::parse(value).is_some(),
            Self::String => true,
        }
    }
}

impl fmt::Display for FlagType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Bool => "bool",
            Self::Int => "int",
            Self::String => "string",
        })
    }
}

pub(crate) trait Value: Sized {
    const TYPE: FlagType;
    fn parse(raw: &str) -> Option<Self>;
}

impl Value for bool {
    const TYPE: FlagType = FlagType::Bool;
    fn parse(raw: &str) -> Option<Self> {
        raw.trim().to_ascii_lowercase().parse().ok()
    }
}

impl Value for i64 {
    const TYPE: FlagType = FlagType::Int;
    fn parse(raw: &str) -> Option<Self> {
        raw.trim().parse().ok()
    }
}

impl Value for String {
    const TYPE: FlagType = FlagType::String;
    fn parse(raw: &str) -> Option<Self> {
        Some(raw.to_owned())
    }
}

/// Check that `key` is lowercase letters, digits and inner hyphens.
///
/// The rule keeps every key valid in a ConfigMap and gives each one its own
/// environment variable.
pub fn validate_key(key: &str) -> Result<(), Error> {
    let valid = !key.is_empty()
        && key.len() <= 253
        && !key.starts_with('-')
        && !key.ends_with('-')
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if valid {
        Ok(())
    } else {
        Err(Error::InvalidKey(key.to_owned()))
    }
}

/// The environment variable for `key`: `new-scheduler` is `FLAG_NEW_SCHEDULER`.
#[must_use]
pub fn env_var_name(key: &str) -> String {
    format!("FLAG_{}", key.to_ascii_uppercase().replace('-', "_"))
}

/// What's known about the ConfigMap. `data` is `None` until the first load,
/// and `problem` is set while the ConfigMap can't be read.
#[derive(Debug, Default)]
pub(crate) struct Snapshot {
    pub(crate) data: Option<BTreeMap<String, String>>,
    pub(crate) problem: Option<String>,
}

pub(crate) fn resolve<T: Value>(
    snapshot: &Snapshot,
    env: impl FnOnce(&str) -> Result<String, VarError>,
    key: &str,
    default: T,
) -> Flag<T> {
    let use_default = |default, error| Flag {
        value: default,
        source: Source::Default,
        error,
    };

    if let Err(error) = validate_key(key) {
        return use_default(default, Some(error));
    }
    let unavailable = snapshot.problem.clone().map(Error::Unavailable);

    // Without a first load, the ConfigMap might hold a value that should win
    // over the environment, so don't guess.
    let Some(data) = &snapshot.data else {
        let error = unavailable.unwrap_or_else(|| Error::Unavailable("not loaded yet".into()));
        return use_default(default, Some(error));
    };

    let (raw, source) = if let Some(raw) = data.get(key) {
        (raw.clone(), Source::ConfigMap)
    } else {
        match env(&env_var_name(key)) {
            Ok(raw) => (raw, Source::Env),
            Err(VarError::NotPresent) => return use_default(default, unavailable),
            Err(VarError::NotUnicode(raw)) => (raw.to_string_lossy().into_owned(), Source::Env),
        }
    };

    match T::parse(&raw) {
        Some(value) => Flag {
            value,
            source,
            error: unavailable,
        },
        None => use_default(
            default,
            Some(Error::WrongType {
                key: key.to_owned(),
                value: raw,
                expected: T::TYPE,
                from: source,
            }),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded(pairs: &[(&str, &str)]) -> Snapshot {
        Snapshot {
            data: Some(
                pairs
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                    .collect(),
            ),
            problem: None,
        }
    }

    fn no_env(_: &str) -> Result<String, VarError> {
        Err(VarError::NotPresent)
    }

    #[test]
    fn configmap_wins_over_env() {
        let flag = resolve(&loaded(&[("a", "8")]), |_| Ok("9".into()), "a", 1_i64);
        assert_eq!((flag.value, flag.source), (8, Source::ConfigMap));
        assert!(flag.error.is_none());
    }

    #[test]
    fn env_is_used_when_the_configmap_lacks_the_key() {
        let env = |name: &str| {
            assert_eq!(name, "FLAG_NEW_SCHEDULER");
            Ok("TRUE".into())
        };
        let flag = resolve(&loaded(&[]), env, "new-scheduler", false);
        assert_eq!((flag.value, flag.source), (true, Source::Env));
        assert!(flag.error.is_none());
    }

    #[test]
    fn missing_everywhere_is_the_default_without_an_error() {
        let flag = resolve(&loaded(&[]), no_env, "a", "info".to_owned());
        assert_eq!(
            (flag.value.as_str(), flag.source),
            ("info", Source::Default)
        );
        assert!(flag.error.is_none());
    }

    #[test]
    fn a_bad_configmap_value_does_not_fall_through_to_env() {
        let flag = resolve(&loaded(&[("a", "ture")]), |_| Ok("true".into()), "a", false);
        assert_eq!((flag.value, flag.source), (false, Source::Default));
        assert!(matches!(
            flag.error,
            Some(Error::WrongType {
                from: Source::ConfigMap,
                expected: FlagType::Bool,
                ..
            })
        ));
    }

    #[test]
    fn a_bad_env_value_is_the_default_with_an_error() {
        let flag = resolve(&loaded(&[]), |_| Ok("many".into()), "a", 3_i64);
        assert_eq!(flag.value, 3);
        assert!(matches!(
            flag.error,
            Some(Error::WrongType {
                from: Source::Env,
                ..
            })
        ));
    }

    #[test]
    fn nothing_loaded_does_not_fall_through_to_env() {
        let snapshot = Snapshot {
            data: None,
            problem: Some("down".into()),
        };
        let flag = resolve(&snapshot, |_| Ok("true".into()), "a", false);
        assert_eq!((flag.value, flag.source), (false, Source::Default));
        assert!(matches!(flag.error, Some(Error::Unavailable(_))));
    }

    #[test]
    fn an_outage_keeps_the_last_value_and_reports_it() {
        let mut snapshot = loaded(&[("a", "true")]);
        snapshot.problem = Some("down".into());
        let flag = resolve(&snapshot, no_env, "a", false);
        assert_eq!((flag.value, flag.source), (true, Source::ConfigMap));
        assert!(matches!(flag.error, Some(Error::Unavailable(_))));
    }

    #[test]
    fn strings_are_kept_exactly() {
        let flag = resolve(&loaded(&[("a", " x \n")]), no_env, "a", String::new());
        assert_eq!(flag.value, " x \n");
    }

    #[test]
    fn keys_are_checked() {
        for key in ["a", "new-scheduler", "v2"] {
            assert!(validate_key(key).is_ok(), "{key}");
        }
        for key in ["", "-a", "a-", "A", "a_b", "a.b", "a b"] {
            assert!(validate_key(key).is_err(), "{key}");
        }
        let flag = resolve(&loaded(&[("a_b", "true")]), no_env, "a_b", false);
        assert!(matches!(flag.error, Some(Error::InvalidKey(_))));
    }
}
