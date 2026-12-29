use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use http::{Request, Response};
use kube::client::Body;
use serde_json::json;

use super::*;
use crate::Source;

fn configmap(version: &str, value: &str) -> ConfigMap {
    serde_json::from_value(json!({
        "metadata": { "name": "the-flags", "resourceVersion": version },
        "data": { "a": value },
    }))
    .unwrap()
}

/// A fake API server: it answers lists, and watches unless `watch_down` is set.
fn fake_api(up: Arc<AtomicBool>, seen: Arc<Mutex<Vec<String>>>) -> Client {
    let service = tower::service_fn(move |request: Request<Body>| {
        let uri = request.uri().to_string();
        seen.lock().unwrap().push(uri.clone());
        let up = up.load(Ordering::SeqCst);
        async move {
            let (status, body) = if !up {
                let body = json!({
                    "kind": "Status", "apiVersion": "v1", "status": "Failure",
                    "message": "the API is down", "reason": "InternalError", "code": 500,
                });
                (500, body.to_string())
            } else if uri.contains("watch=true") {
                (200, String::new())
            } else {
                let body = json!({
                    "kind": "ConfigMapList", "apiVersion": "v1",
                    "metadata": { "resourceVersion": "5" },
                    "items": [configmap("5", "true")],
                });
                (200, body.to_string())
            };
            let response = Response::builder().status(status);
            Ok::<_, std::convert::Infallible>(response.body(Body::from(body.into_bytes())).unwrap())
        }
    });
    Client::new(service, "default")
}

async fn eventually(mut check: impl FnMut() -> bool) {
    for _ in 0..200 {
        if check() {
            return;
        }
        sleep(Duration::from_millis(50)).await;
    }
    panic!("condition not met in time");
}

#[tokio::test]
async fn an_outage_keeps_the_last_values_and_then_recovers() {
    let up = Arc::new(AtomicBool::new(true));
    let seen = Arc::default();
    let client = fake_api(Arc::clone(&up), Arc::clone(&seen));
    let flags = Flagenetes::with_client(client, "the-namespace", "the-flags").await;

    let flag = flags.get_bool("a").with_default(false);
    assert!(flag.value && flag.error.is_none(), "{flag:?}");
    assert!(
        seen.lock().unwrap()[0].contains("fieldSelector=metadata.name%3Dthe-flags"),
        "RBAC limited by resourceNames needs the field selector"
    );

    up.store(false, Ordering::SeqCst);
    eventually(|| flags.get_bool("a").with_default(false).error.is_some()).await;
    let flag = flags.get_bool("a").with_default(false);
    assert_eq!((flag.value, flag.source), (true, Source::ConfigMap));

    up.store(true, Ordering::SeqCst);
    eventually(|| flags.get_bool("a").with_default(false).error.is_none()).await;
}

#[tokio::test]
async fn starting_during_an_outage_uses_defaults_and_then_recovers() {
    let up = Arc::new(AtomicBool::new(false));
    let client = fake_api(Arc::clone(&up), Arc::default());
    let flags = Flagenetes::with_client(client, "the-namespace", "the-flags").await;

    let flag = flags.get_bool("a").with_default(false);
    assert_eq!((flag.value, flag.source), (false, Source::Default));
    assert!(matches!(flag.error, Some(Error::Unavailable(_))));

    up.store(true, Ordering::SeqCst);
    eventually(|| flags.get_bool("a").with_default(false).value).await;
}

#[tokio::test]
async fn dropping_the_last_clone_stops_the_watch() {
    let client = fake_api(Arc::new(AtomicBool::new(true)), Arc::default());
    let flags = Flagenetes::with_client(client, "the-namespace", "the-flags").await;
    let watcher = flags.inner.watcher.clone().unwrap();
    let clone = flags.clone();
    drop(flags);
    sleep(Duration::from_millis(50)).await;
    assert!(!watcher.is_finished());
    drop(clone);
    eventually(|| watcher.is_finished()).await;
}

#[test]
fn an_older_change_never_replaces_a_newer_one() {
    let cache = Cache::default();
    cache.apply(configmap("10", "new"));
    cache.apply(configmap("9", "old"));
    assert_eq!(cache.read().snapshot.data.as_ref().unwrap()["a"], "new");
    cache.replace(BTreeMap::from([("a".into(), "restored".into())]), "3");
    assert_eq!(
        cache.read().snapshot.data.as_ref().unwrap()["a"],
        "restored"
    );
}
