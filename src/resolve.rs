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
    /// The key, when the ConfigMap is known not to have it, so an environment
    /// variable may be used instead.
    unset_key: Option<String>,
}

impl<T: Value> Flag<T> {
    /// If the ConfigMap doesn't have the flag, use this environment variable.
    ///
    /// Bools can also be `1`/`0`, `yes`/`no` or `on`/`off` here, in any case.
    /// If you name several variables, the first one that's set is used.
    #[must_use]
    pub fn with_env_fallback(self, name: &str) -> Self {
        self.or_env(name, |name| std::env::var(name))
    }

    fn or_env(mut self, name: &str, env: impl FnOnce(&str) -> Result<String, VarError>) -> Self {
        let Some(key) = self.unset_key.take() else {
            return self;
        };
        let raw = match env(name) {
            Ok(raw) => raw,
            Err(VarError::NotUnicode(raw)) => raw.to_string_lossy().into_owned(),
            Err(VarError::NotPresent) => {
                self.unset_key = Some(key);
                return self;
            }
        };
        if let Some(value) = T::parse_env(&raw) {
            self.value = value;
            self.source = Source::Env;
        } else {
            self.error = Some(Error::WrongType {
                key,
                value: raw,
                expected: T::TYPE,
                env_var: Some(name.to_owned()),
            });
        }
        self
    }

    fn or_default(mut self, default: T) -> Self {
        if self.source == Source::Default {
            self.value = default;
        }
        self
    }
}

impl Flag<bool> {
    /// Use `default` instead of `false` if the flag isn't set or can't be read.
    #[must_use]
    pub fn with_default(self, default: bool) -> Self {
        self.or_default(default)
    }
}

impl Flag<i64> {
    /// Use `default` instead of 0 if the flag isn't set or can't be read.
    #[must_use]
    pub fn with_default(self, default: i64) -> Self {
        self.or_default(default)
    }
}

impl Flag<f64> {
    /// Use `default` instead of 0 if the flag isn't set or can't be read.
    #[must_use]
    pub fn with_default(self, default: f64) -> Self {
        self.or_default(default)
    }
}

impl Flag<String> {
    /// Use `default` instead of `""` if the flag isn't set or can't be read.
    #[must_use]
    pub fn with_default(self, default: impl Into<String>) -> Self {
        self.or_default(default.into())
    }
}

/// Where a flag's value came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The ConfigMap.
    ConfigMap,
    /// The environment variable named by `with_env_fallback`.
    Env,
    /// The default passed to `with_default`, or the type's zero value.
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
    /// A finite 64-bit floating point number.
    Float,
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
            Self::Float => f64::parse(value).is_some(),
            Self::String => true,
        }
    }
}

impl fmt::Display for FlagType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Bool => "bool",
            Self::Int => "int",
            Self::Float => "float",
            Self::String => "string",
        })
    }
}

/// A type a flag can have. It's public only because [`Flag`]'s methods need it;
/// the crate doesn't export it, so nobody else can implement it.
pub trait Value: Default {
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

impl Value for f64 {
    const TYPE: FlagType = FlagType::Float;
    fn parse(raw: &str) -> Option<Self> {
        raw.trim()
            .parse()
            .ok()
            .filter(|value: &f64| value.is_finite())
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

/// Look `key` up in the ConfigMap, using the type's zero value if it isn't there.
pub(crate) fn resolve<T: Value>(snapshot: &Snapshot, key: &str) -> Flag<T> {
    let zero = |error, unset_key| Flag {
        value: T::default(),
        source: Source::Default,
        error,
        unset_key,
    };

    if let Err(error) = validate_key(key) {
        return zero(Some(error), None);
    }
    let unavailable = snapshot.problem.clone().map(Error::Unavailable);

    // Without a first load, the ConfigMap might hold a value that should win
    // over the environment, so don't guess.
    let Some(data) = &snapshot.data else {
        let error = unavailable.unwrap_or_else(|| Error::Unavailable("not loaded yet".into()));
        return zero(Some(error), None);
    };
    let Some(raw) = data.get(key) else {
        return zero(unavailable, Some(key.to_owned()));
    };
    match T::parse(raw) {
        Some(value) => Flag {
            value,
            source: Source::ConfigMap,
            error: unavailable,
            unset_key: None,
        },
        None => {
            let error = Error::WrongType {
                key: key.to_owned(),
                value: raw.clone(),
                expected: T::TYPE,
                env_var: None,
            };
            zero(Some(error), None)
        }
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

    fn read<T: Value>(
        snapshot: &Snapshot,
        env: impl FnOnce(&str) -> Result<String, VarError>,
        key: &str,
        env_var: Option<&str>,
        default: T,
    ) -> Flag<T> {
        let flag = resolve(snapshot, key);
        match env_var {
            Some(name) => flag.or_env(name, env),
            None => flag,
        }
        .or_default(default)
    }

    const ENV: Option<&str> = Some("ENABLE_IT");

    #[test]
    fn configmap_wins_over_env() {
        let flag = read(&loaded(&[("a", "8")]), |_| Ok("9".into()), "a", ENV, 1_i64);
        assert_eq!((flag.value, flag.source), (8, Source::ConfigMap));
        assert!(flag.error.is_none());
    }

    #[test]
    fn the_named_variable_is_used_when_the_configmap_lacks_the_key() {
        let env = |name: &str| {
            assert_eq!(name, "ENABLE_IT");
            Ok("TRUE".into())
        };
        let flag = read(&loaded(&[]), env, "a", ENV, false);
        assert_eq!((flag.value, flag.source), (true, Source::Env));
        assert!(flag.error.is_none());
    }

    #[test]
    fn the_environment_is_not_read_unless_asked() {
        let env = |_: &str| panic!("read the environment");
        let flag = read(&loaded(&[]), env, "a", None, false);
        assert_eq!((flag.value, flag.source), (false, Source::Default));
        assert!(flag.error.is_none());
    }

    #[test]
    fn missing_everywhere_is_the_default_without_an_error() {
        let flag = read(&loaded(&[]), no_env, "a", ENV, "info".to_owned());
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
            let flag = read(&loaded(&[]), |_| Ok(raw.into()), "a", ENV, !expected);
            assert_eq!((flag.value, flag.source), (expected, Source::Env), "{raw}");
            let flag = read(&loaded(&[("a", raw)]), no_env, "a", None, !expected);
            assert!(flag.error.is_some(), "{raw}");
        }
    }

    #[test]
    fn a_bad_configmap_value_does_not_fall_through_to_env() {
        let flag = read(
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
        let flag = read(&loaded(&[]), |_| Ok("many".into()), "a", ENV, 3_i64);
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
        let flag = read(&snapshot, |_| Ok("true".into()), "a", ENV, false);
        assert_eq!((flag.value, flag.source), (false, Source::Default));
        assert!(matches!(flag.error, Some(Error::Unavailable(_))));
    }

    #[test]
    fn an_outage_keeps_the_last_value_and_reports_it() {
        let mut snapshot = loaded(&[("a", "true")]);
        snapshot.problem = Some("down".into());
        let flag = read(&snapshot, no_env, "a", None, false);
        assert_eq!((flag.value, flag.source), (true, Source::ConfigMap));
        assert!(matches!(flag.error, Some(Error::Unavailable(_))));
    }

    #[test]
    fn an_outage_still_uses_env_for_a_key_known_to_be_unset() {
        let mut snapshot = loaded(&[]);
        snapshot.problem = Some("down".into());
        let flag = read(&snapshot, |_| Ok("true".into()), "a", ENV, false);
        assert_eq!((flag.value, flag.source), (true, Source::Env));
        assert!(matches!(flag.error, Some(Error::Unavailable(_))));
    }

    #[test]
    fn without_a_default_the_zero_value_is_used() {
        let empty = loaded(&[]);
        assert!(!resolve::<bool>(&empty, "a").value);
        assert_eq!(resolve::<i64>(&empty, "a").value, 0);
        assert_eq!(resolve::<f64>(&empty, "a").value.to_bits(), 0);
        let flag = resolve::<String>(&empty, "a");
        assert_eq!((flag.value.as_str(), flag.source), ("", Source::Default));
        assert!(flag.error.is_none());

        let flag = resolve::<i64>(&loaded(&[("a", "lots")]), "a");
        assert_eq!((flag.value, flag.source), (0, Source::Default));
        assert!(flag.error.is_some());
    }

    #[test]
    fn a_default_never_replaces_a_zero_that_was_set() {
        let flag = resolve::<i64>(&loaded(&[("a", "0")]), "a").with_default(5);
        assert_eq!((flag.value, flag.source), (0, Source::ConfigMap));
        let flag = resolve::<bool>(&loaded(&[]), "a")
            .or_env("ENABLE_IT", |_| Ok("off".into()))
            .with_default(true);
        assert_eq!((flag.value, flag.source), (false, Source::Env));
    }

    #[test]
    fn the_default_can_come_before_the_env_fallback() {
        let set = resolve::<i64>(&loaded(&[]), "a")
            .with_default(5)
            .or_env("ENABLE_IT", |_| Ok("9".into()));
        assert_eq!((set.value, set.source), (9, Source::Env));
        let bad = resolve::<i64>(&loaded(&[]), "a")
            .with_default(5)
            .or_env("ENABLE_IT", |_| Ok("many".into()));
        assert_eq!((bad.value, bad.source), (5, Source::Default));
        assert!(bad.error.is_some());
    }

    #[test]
    fn floats_are_finite_numbers() {
        for (raw, expected) in [("0.25", 0.25), ("8", 8.0), ("-1e3", -1000.0)] {
            let flag = resolve::<f64>(&loaded(&[("a", raw)]), "a");
            assert_eq!(flag.value.to_bits(), f64::to_bits(expected), "{raw}");
            assert!(flag.error.is_none(), "{raw}");
        }
        for raw in ["NaN", "inf", "-infinity", "1e999", "50%", ""] {
            let flag = resolve::<f64>(&loaded(&[("a", raw)]), "a").with_default(0.5);
            assert_eq!(flag.value.to_bits(), 0.5_f64.to_bits(), "{raw}");
            assert!(flag.error.is_some(), "{raw}");
        }
    }

    #[test]
    fn strings_are_kept_exactly() {
        let flag = read(&loaded(&[("a", " x \n")]), no_env, "a", None, String::new());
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
        let flag = read(&loaded(&[]), no_env, "a b", ENV, false);
        assert!(matches!(flag.error, Some(Error::InvalidKey(_))));
    }
}
