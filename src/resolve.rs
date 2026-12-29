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
    /// The environment variable named by `with_env_fallback`.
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
    /// Environment variables may predate this crate, so be more lenient there.
    fn parse_env(raw: &str) -> Option<Self> {
        Self::parse(raw)
    }
}

impl Value for bool {
    const TYPE: FlagType = FlagType::Bool;
    fn parse(raw: &str) -> Option<Self> {
        raw.trim().to_ascii_lowercase().parse().ok()
    }
    fn parse_env(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Some(true),
            "false" | "0" | "no" | "off" => Some(false),
            _ => None,
        }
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

/// Check that `key` is one Kubernetes accepts in a ConfigMap: letters, digits,
/// `-`, `_` and `.`, up to 253 characters, and not `.` or starting with `..`.
pub fn validate_key(key: &str) -> Result<(), Error> {
    let valid = !key.is_empty()
        && key.len() <= 253
        && key != "."
        && !key.starts_with("..")
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    if valid {
        Ok(())
    } else {
        Err(Error::InvalidKey(key.to_owned()))
    }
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
    env_var: Option<&str>,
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

    let (raw, parsed, source) = if let Some(raw) = data.get(key) {
        (raw.clone(), T::parse(raw), Source::ConfigMap)
    } else {
        let raw = match env_var.map(env) {
            None | Some(Err(VarError::NotPresent)) => return use_default(default, unavailable),
            Some(Ok(raw)) => raw,
            Some(Err(VarError::NotUnicode(raw))) => raw.to_string_lossy().into_owned(),
        };
        let parsed = T::parse_env(&raw);
        (raw, parsed, Source::Env)
    };

    match parsed {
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
                env_var: env_var.filter(|_| source == Source::Env).map(str::to_owned),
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

    const ENV: Option<&str> = Some("ENABLE_IT");

    #[test]
    fn configmap_wins_over_env() {
        let flag = resolve(&loaded(&[("a", "8")]), |_| Ok("9".into()), "a", ENV, 1_i64);
        assert_eq!((flag.value, flag.source), (8, Source::ConfigMap));
        assert!(flag.error.is_none());
    }

    #[test]
    fn the_named_variable_is_used_when_the_configmap_lacks_the_key() {
        let env = |name: &str| {
            assert_eq!(name, "ENABLE_IT");
            Ok("TRUE".into())
        };
        let flag = resolve(&loaded(&[]), env, "a", ENV, false);
        assert_eq!((flag.value, flag.source), (true, Source::Env));
        assert!(flag.error.is_none());
    }

    #[test]
    fn the_environment_is_not_read_unless_asked() {
        let env = |_: &str| panic!("read the environment");
        let flag = resolve(&loaded(&[]), env, "a", None, false);
        assert_eq!((flag.value, flag.source), (false, Source::Default));
        assert!(flag.error.is_none());
    }

    #[test]
    fn missing_everywhere_is_the_default_without_an_error() {
        let flag = resolve(&loaded(&[]), no_env, "a", ENV, "info".to_owned());
        assert_eq!(
            (flag.value.as_str(), flag.source),
            ("info", Source::Default)
        );
        assert!(flag.error.is_none());
    }

    #[test]
    fn env_bools_have_more_spellings_than_configmap_bools() {
        for (raw, expected) in [
            ("1", true),
            ("Yes", true),
            ("on", true),
            ("0", false),
            ("no", false),
            ("OFF", false),
        ] {
            let flag = resolve(&loaded(&[]), |_| Ok(raw.into()), "a", ENV, !expected);
            assert_eq!((flag.value, flag.source), (expected, Source::Env), "{raw}");
            let flag = resolve(&loaded(&[("a", raw)]), no_env, "a", None, !expected);
            assert!(flag.error.is_some(), "{raw}");
        }
    }

    #[test]
    fn a_bad_configmap_value_does_not_fall_through_to_env() {
        let flag = resolve(
            &loaded(&[("a", "ture")]),
            |_| Ok("true".into()),
            "a",
            ENV,
            false,
        );
        assert_eq!((flag.value, flag.source), (false, Source::Default));
        let error = flag.error.unwrap().to_string();
        assert_eq!(
            error,
            r#"flag "a" is "ture" in the ConfigMap, which isn't a valid bool"#
        );
    }

    #[test]
    fn a_bad_env_value_is_the_default_with_an_error_naming_the_variable() {
        let flag = resolve(&loaded(&[]), |_| Ok("many".into()), "a", ENV, 3_i64);
        assert_eq!((flag.value, flag.source), (3, Source::Default));
        let error = flag.error.unwrap().to_string();
        assert_eq!(
            error,
            r#"flag "a" is "many" in ENABLE_IT, which isn't a valid int"#
        );
    }

    #[test]
    fn nothing_loaded_does_not_fall_through_to_env() {
        let snapshot = Snapshot {
            data: None,
            problem: Some("down".into()),
        };
        let flag = resolve(&snapshot, |_| Ok("true".into()), "a", ENV, false);
        assert_eq!((flag.value, flag.source), (false, Source::Default));
        assert!(matches!(flag.error, Some(Error::Unavailable(_))));
    }

    #[test]
    fn an_outage_keeps_the_last_value_and_reports_it() {
        let mut snapshot = loaded(&[("a", "true")]);
        snapshot.problem = Some("down".into());
        let flag = resolve(&snapshot, no_env, "a", None, false);
        assert_eq!((flag.value, flag.source), (true, Source::ConfigMap));
        assert!(matches!(flag.error, Some(Error::Unavailable(_))));
    }

    #[test]
    fn strings_are_kept_exactly() {
        let flag = resolve(&loaded(&[("a", " x \n")]), no_env, "a", None, String::new());
        assert_eq!(flag.value, " x \n");
    }

    #[test]
    fn keys_follow_the_configmap_rules() {
        for key in [
            "a",
            "new-scheduler",
            "new_scheduler",
            "scheduler.enabled",
            "V2",
            ".a",
        ] {
            assert!(validate_key(key).is_ok(), "{key}");
        }
        for key in ["", ".", "..", "..a", "a b", "a/b", "é", &"a".repeat(254)] {
            assert!(validate_key(key).is_err(), "{key}");
        }
        let flag = resolve(&loaded(&[]), no_env, "a b", ENV, false);
        assert!(matches!(flag.error, Some(Error::InvalidKey(_))));
    }
}
