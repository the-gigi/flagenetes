//! End-to-end tests against the cluster in the current kubeconfig context.
//! They create and delete a ConfigMap in the `default` namespace.
//!
//! Run with `cargo test --test cluster -- --ignored`.

use std::time::Duration;

use flagenetes::{Error, Flagenetes, Source};
use k8s_openapi::api::core::v1::ConfigMap;
use kube::api::{DeleteParams, Patch, PatchParams};
use kube::{Api, Client};
use serde_json::json;

const NAMESPACE: &str = "default";

async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    for _ in 0..200 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for: {what}");
}

async fn fresh(name: &str) -> Api<ConfigMap> {
    let client = Client::try_default()
        .await
        .expect("a cluster to test against");
    let api: Api<ConfigMap> = Api::namespaced(client, NAMESPACE);
    let _ = api.delete(name, &DeleteParams::default()).await;
    api
}

#[tokio::test]
#[ignore = "needs a cluster"]
async fn flags_are_shared_and_follow_changes() {
    let name = "flagenetes-test-shared";
    let api = fresh(name).await;
    let alice = Flagenetes::new(NAMESPACE, name).await;
    let bob = Flagenetes::new(NAMESPACE, name).await;

    let missing = alice.get_bool("new-scheduler").with_default(false);
    assert_eq!(missing.source, Source::Default);
    assert!(
        missing.error.is_none(),
        "a missing ConfigMap is empty: {missing:?}"
    );

    // Cargo sets this variable for tests.
    let fallback = alice
        .get_string("package")
        .with_env_fallback("CARGO_PKG_NAME");
    let fallback = fallback.with_default("none");
    assert_eq!(
        (fallback.value.as_str(), fallback.source),
        ("flagenetes", Source::Env)
    );

    // The first set creates the ConfigMap and is visible to the writer at once.
    alice.set_bool("new-scheduler", true).await.unwrap();
    alice.set_int("max-workers", 8).await.unwrap();
    alice.set_float("sample-rate", 1.0).await.unwrap();
    assert!(alice.set_float("sample-rate", f64::NAN).await.is_err());
    alice.set_string("log-level", "debug").await.unwrap();
    assert!(alice.get_bool("new-scheduler").with_default(false).value);
    assert_eq!(alice.get_int("max-workers").with_default(1).value, 8);

    eventually("bob to see alice's flags", || {
        bob.get_string("log-level").with_default("info").value == "debug"
    })
    .await;
    assert!(bob.get_bool("new-scheduler").value);
    let rate = bob.get_float("sample-rate");
    assert_eq!((rate.value, rate.source), (1.0, Source::ConfigMap));

    // A bad hand edit is reported.
    let edit = Patch::Merge(json!({ "data": { "max-workers": "lots" } }));
    api.patch(name, &PatchParams::default(), &edit)
        .await
        .unwrap();
    eventually("the bad value to be reported", || {
        let flag = bob.get_int("max-workers").with_default(1);
        flag.value == 1 && matches!(flag.error, Some(Error::WrongType { .. }))
    })
    .await;

    bob.unset("new-scheduler").await.unwrap();
    assert_eq!(
        bob.get_bool("new-scheduler").with_default(false).source,
        Source::Default
    );

    // Deleting and recreating the ConfigMap is followed too.
    api.delete(name, &DeleteParams::default()).await.unwrap();
    eventually("the deletion to be seen", || {
        alice.get_string("log-level").with_default("info").source == Source::Default
    })
    .await;
    bob.unset("log-level").await.unwrap();
    bob.set_string("log-level", "warn").await.unwrap();
    eventually("the new ConfigMap to be seen", || {
        alice.get_string("log-level").with_default("info").value == "warn"
    })
    .await;
    api.delete(name, &DeleteParams::default()).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a cluster"]
async fn concurrent_sets_of_different_flags_all_survive() {
    let name = "flagenetes-test-concurrent";
    let api = fresh(name).await;
    let flags = Flagenetes::new(NAMESPACE, name).await;

    // The ConfigMap doesn't exist, so these also race to create it.
    let sets = (0..20).map(|i| {
        let flags = flags.clone();
        async move { flags.set_int(&format!("flag-{i}"), i).await }
    });
    for result in futures::future::join_all(sets).await {
        result.unwrap();
    }
    for i in 0..20 {
        assert_eq!(
            flags.get_int(&format!("flag-{i}")).with_default(-1).value,
            i
        );
    }
    let stored = api.get(name).await.unwrap().data.unwrap();
    assert_eq!(stored.len(), 20);
    api.delete(name, &DeleteParams::default()).await.unwrap();
}
