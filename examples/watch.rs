//! Prints 4 flags every second, so you can change them and watch it happen.
//!
//! It runs the same way inside and outside a cluster. See `examples/README.md`.

use std::fmt::Debug;
use std::time::Duration;

use flagenetes::{Flag, Flagenetes};

#[tokio::main]
async fn main() {
    // In a pod this uses its service account, elsewhere your kubeconfig.
    let flags = Flagenetes::new("default", "the-flags").await;
    loop {
        show("new-scheduler", flags.get_bool("new-scheduler"));
        show("max-workers", flags.get_int("max-workers").with_default(4));
        show(
            "sample-rate",
            flags
                .get_float("sample-rate")
                .with_env_fallback("SAMPLE_RATE")
                .with_default(0.1),
        );
        show(
            "log-level",
            flags.get_string("log-level").with_default("info"),
        );
        println!();
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

fn show<T: Debug>(key: &str, flag: Flag<T>) {
    println!("{key} = {:?} from {}", flag.value, flag.source);
    if let Some(error) = flag.error {
        println!("  error: {error}");
    }
}
