//! View and manage flags stored in a Kubernetes ConfigMap.

use std::collections::BTreeMap;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use flagenetes::{ConfigMapStore, FlagType, validate_key};
use kube::config::{KubeConfigOptions, Kubeconfig};
use kube::{Client, Config};

type Failure = Box<dyn std::error::Error>;

/// View and manage feature flags stored in a Kubernetes ConfigMap.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Namespace [default: the kubeconfig context's namespace]
    #[arg(short, long, global = true, env = "FLAGENETES_NAMESPACE")]
    namespace: Option<String>,

    /// ConfigMap that holds the flags
    #[arg(
        short,
        long,
        global = true,
        env = "FLAGENETES_CONFIGMAP",
        default_value = "flags"
    )]
    configmap: String,

    /// Kubeconfig context [default: the current one]
    #[arg(long, global = true)]
    context: Option<String>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List every flag
    List {
        /// Print JSON instead of a table
        #[arg(long)]
        json: bool,
    },
    /// Print one flag's value
    Get {
        /// The flag's key
        key: String,
    },
    /// Set a flag, creating the ConfigMap if needed
    Set {
        /// The flag's key
        key: String,
        /// The new value
        #[arg(allow_hyphen_values = true)]
        value: String,
        /// Required type [default: the type the current value looks like]
        #[arg(short, long = "type")]
        kind: Option<Kind>,
    },
    /// Remove a flag, so apps use their fallback or default
    Unset {
        /// The flag's key
        key: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Kind {
    Bool,
    Int,
    Float,
    String,
}

impl From<Kind> for FlagType {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Bool => Self::Bool,
            Kind::Int => Self::Int,
            Kind::Float => Self::Float,
            Kind::String => Self::String,
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Cli::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<(), Failure> {
    let config = connect(cli.context).await?;
    let namespace = cli
        .namespace
        .unwrap_or_else(|| config.default_namespace.clone());
    let store = ConfigMapStore::new(Client::try_from(config)?, &namespace, &cli.configmap);
    let place = format!("{namespace}/{}", cli.configmap);

    match cli.command {
        Command::List { json } => {
            let flags = store.load().await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&flags)?);
            } else if flags.is_empty() {
                eprintln!("no flags in {place}");
            } else {
                print!("{}", table(&flags));
            }
        }
        Command::Get { key } => {
            validate_key(&key)?;
            match store.load().await?.get(&key) {
                Some(value) => println!("{value}"),
                None => return Err(format!("{key} isn't set in {place}").into()),
            }
        }
        Command::Set { key, value, kind } => {
            validate_key(&key)?;
            let flags = store.load().await?;
            let old = flags.get(&key);
            check_type(&key, &value, old.map(String::as_str), kind)?;
            store.set(&key, &value).await?;
            let old = old.map_or("(unset)".to_owned(), |old| format!("{old:?}"));
            println!("{key}: {old} -> {value:?} in {place}");
        }
        Command::Unset { key } => {
            validate_key(&key)?;
            match store.load().await?.get(&key) {
                Some(old) => {
                    store.unset(&key).await?;
                    println!("{key}: {old:?} -> (unset) in {place}");
                }
                None => println!("{key} already isn't set in {place}"),
            }
        }
    }
    Ok(())
}

async fn connect(context: Option<String>) -> Result<Config, Failure> {
    if context.is_none() {
        return Ok(Config::infer().await?);
    }
    let options = KubeConfigOptions {
        context,
        ..Default::default()
    };
    Ok(Config::from_custom_kubeconfig(Kubeconfig::read()?, &options).await?)
}

/// ConfigMaps only hold text, so go by what a value looks like.
fn looks_like(value: &str) -> FlagType {
    [FlagType::Bool, FlagType::Int, FlagType::Float]
        .into_iter()
        .find(|kind| kind.accepts(value))
        .unwrap_or(FlagType::String)
}

/// Catch typos like `ture`, which would silently put apps on their defaults.
fn check_type(key: &str, new: &str, old: Option<&str>, kind: Option<Kind>) -> Result<(), String> {
    if let Some(kind) = kind.map(FlagType::from) {
        return if kind.accepts(new) {
            Ok(())
        } else {
            Err(format!("{new:?} isn't a valid {kind}"))
        };
    }
    match old.map(looks_like) {
        Some(kind) if !kind.accepts(new) => Err(format!(
            "{new:?} doesn't match {key}'s current type, {kind}; pass --type to set it anyway"
        )),
        _ => Ok(()),
    }
}

fn table(flags: &BTreeMap<String, String>) -> String {
    let width = flags.keys().map(String::len).max().unwrap_or(0).max(3);
    let mut out = format!("{:width$}  {:6}  VALUE\n", "KEY", "TYPE");
    for (key, value) in flags {
        let kind = looks_like(value).to_string();
        // Keep a multi-line value on one row.
        let value = value.replace('\n', "\\n");
        out.push_str(&format!("{key:width$}  {kind:6}  {value}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_consistent() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    #[test]
    fn a_negative_value_is_not_an_option() {
        let cli = Cli::try_parse_from(["flagenetes", "set", "offset", "-5"]).unwrap();
        assert!(matches!(cli.command, Command::Set { value, .. } if value == "-5"));
    }

    #[test]
    fn a_change_of_type_needs_to_be_explicit() {
        assert!(check_type("a", "ture", Some("true"), None).is_err());
        assert!(check_type("a", "ture", Some("true"), Some(Kind::String)).is_ok());
        assert!(check_type("a", "-9", Some("8"), None).is_ok());
        assert!(check_type("a", "x", Some("8"), Some(Kind::Int)).is_err());
        assert!(check_type("a", "8", Some("info"), None).is_ok());
        assert!(check_type("a", "1", Some("0.5"), None).is_ok());
        assert!(check_type("a", "0.5", Some("1"), None).is_err());
        assert!(check_type("a", "0.5", Some("1"), Some(Kind::Float)).is_ok());
        assert!(check_type("a", "anything", None, None).is_ok());
    }

    #[test]
    fn the_table_lines_up() {
        let flags = BTreeMap::from([
            ("log-level".to_owned(), "debug".to_owned()),
            ("on".to_owned(), "true".to_owned()),
        ]);
        assert_eq!(
            table(&flags),
            "KEY        TYPE    VALUE\nlog-level  string  debug\non         bool    true\n"
        );
    }
}
