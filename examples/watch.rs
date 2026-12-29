//! Prints 4 flags every second. Change them from another terminal and watch:
//!
//! ```sh
//! cargo run --example watch
//! cargo run -- -n default -c the-flags set new-scheduler true
//! ```

use std::time::Duration;

use flagenetes::Flagenetes;

#[tokio::main]
async fn main() {
    let flags = Flagenetes::new("default", "the-flags").await;
    loop {
        println!("{:?}", flags.get_bool("new-scheduler").with_default(false));
        println!("{:?}", flags.get_int("max-workers").with_default(4));
        println!("{:?}", flags.get_float("sample-rate").with_default(0.1));
        println!("{:?}\n", flags.get_string("log-level").with_default("info"));
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
