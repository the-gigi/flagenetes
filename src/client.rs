use std::collections::BTreeMap;
use std::marker::PhantomData;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::Duration;

use futures::{StreamExt, pin_mut};
use k8s_openapi::api::core::v1::ConfigMap;
use kube::Client;
use kube::api::{WatchEvent, WatchParams};
use tokio::sync::watch;
use tokio::task::AbortHandle;
use tokio::time::{Instant, sleep, timeout};

use crate::resolve::{Snapshot, Value, resolve};
use crate::{ConfigMapStore, Error, Flag};

/// How long `new` waits for the first load before returning anyway.
const FIRST_LOAD_WAIT: Duration = Duration::from_secs(5);
/// The server ends each watch after this long, and the client reopens it.
const WATCH_SECONDS: u32 = 60;
/// A watch still silent after this long has lost its connection.
const WATCH_DEADLINE: Duration = Duration::from_secs(75);
const REQUEST_DEADLINE: Duration = Duration::from_secs(15);
const MIN_RETRY: Duration = Duration::from_millis(500);
const MAX_RETRY: Duration = Duration::from_secs(30);

/// Reads and writes flags in one ConfigMap.
///
/// Reads come from memory, and a background watch keeps that copy up to date.
/// Clones share the copy and the watch, which stops when the last one is dropped.
#[derive(Clone)]
pub struct Flagenetes {
    inner: Arc<Inner>,
}

struct Inner {
    /// `None` when there was no Kubernetes configuration to connect with.
    store: Option<ConfigMapStore>,
    cache: Arc<Cache>,
    watcher: Option<AbortHandle>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(watcher) = &self.watcher {
            watcher.abort();
        }
    }
}

impl Flagenetes {
    /// Connect using the pod's service account, or your kubeconfig outside a cluster.
    ///
    /// This never fails, so an app can always start. If the ConfigMap can't be
    /// read, reads return their defaults with an error until it can.
    ///
    /// Must be called from a Tokio runtime.
    pub async fn new(namespace: &str, name: &str) -> Self {
        match Client::try_default().await {
            Ok(client) => Self::with_client(client, namespace, name).await,
            Err(error) => {
                tracing::warn!(%error, "no usable Kubernetes configuration; flags use their defaults");
                let cache = Cache::default();
                cache.fail(format!("no usable Kubernetes configuration: {error}"));
                Self {
                    inner: Arc::new(Inner {
                        store: None,
                        cache: Arc::new(cache),
                        watcher: None,
                    }),
                }
            }
        }
    }

    /// Like [`new`](Self::new), with a client you've already configured.
    pub async fn with_client(client: Client, namespace: &str, name: &str) -> Self {
        let store = ConfigMapStore::new(client, namespace, name);
        let cache = Arc::new(Cache::default());
        let (ready, mut first_attempt) = watch::channel(false);
        let watcher = tokio::spawn(follow(store.clone(), Arc::clone(&cache), ready));
        let _ = timeout(FIRST_LOAD_WAIT, first_attempt.wait_for(|done| *done)).await;
        Self {
            inner: Arc::new(Inner {
                store: Some(store),
                cache,
                watcher: Some(watcher.abort_handle()),
            }),
        }
    }

    /// Read a bool. The ConfigMap must hold `true` or `false`, in any case.
    pub fn get_bool<'a>(&'a self, key: &'a str) -> FlagRead<'a, bool> {
        self.get(key)
    }

    /// Read an integer.
    pub fn get_int<'a>(&'a self, key: &'a str) -> FlagRead<'a, i64> {
        self.get(key)
    }

    /// Read a string.
    pub fn get_string<'a>(&'a self, key: &'a str) -> FlagRead<'a, String> {
        self.get(key)
    }

    fn get<'a, T>(&'a self, key: &'a str) -> FlagRead<'a, T> {
        FlagRead {
            cache: &self.inner.cache,
            key,
            env_var: None,
            kind: PhantomData,
        }
    }

    /// Set a bool in the ConfigMap, for everyone using it.
    pub async fn set_bool(&self, key: &str, value: bool) -> Result<(), Error> {
        self.set(key, &value.to_string()).await
    }

    /// Set an integer in the ConfigMap, for everyone using it.
    pub async fn set_int(&self, key: &str, value: i64) -> Result<(), Error> {
        self.set(key, &value.to_string()).await
    }

    /// Set a string in the ConfigMap, for everyone using it.
    pub async fn set_string(&self, key: &str, value: &str) -> Result<(), Error> {
        self.set(key, value).await
    }

    /// Remove a flag from the ConfigMap, so reads use their fallback or default.
    pub async fn unset(&self, key: &str) -> Result<(), Error> {
        if let Some(updated) = self.store()?.remove(key).await? {
            self.inner.cache.apply(updated);
        }
        Ok(())
    }

    async fn set(&self, key: &str, value: &str) -> Result<(), Error> {
        let updated = self.store()?.write(key, value).await?;
        // Don't wait for the watch, so a read right after a write sees it.
        self.inner.cache.apply(updated);
        Ok(())
    }

    fn store(&self) -> Result<&ConfigMapStore, Error> {
        self.inner.store.as_ref().ok_or_else(|| {
            let problem = self.inner.cache.read().snapshot.problem.clone();
            Error::Unavailable(problem.unwrap_or_default())
        })
    }
}

/// A read in progress. Finish it with `with_default`, which returns the [`Flag`].
#[must_use = "nothing is read until you call `with_default`"]
pub struct FlagRead<'a, T> {
    cache: &'a Cache,
    key: &'a str,
    env_var: Option<&'a str>,
    kind: PhantomData<T>,
}

impl<'a, T> FlagRead<'a, T> {
    /// If the ConfigMap doesn't have the flag, use this environment variable.
    ///
    /// Bools can also be `1`/`0`, `yes`/`no` or `on`/`off` here, in any case.
    pub fn with_env_fallback(mut self, name: &'a str) -> Self {
        self.env_var = Some(name);
        self
    }
}

impl FlagRead<'_, bool> {
    /// Read the flag, using `default` if it isn't set or can't be read.
    #[must_use]
    pub fn with_default(self, default: bool) -> Flag<bool> {
        self.read(default)
    }
}

impl FlagRead<'_, i64> {
    /// Read the flag, using `default` if it isn't set or can't be read.
    #[must_use]
    pub fn with_default(self, default: i64) -> Flag<i64> {
        self.read(default)
    }
}

impl FlagRead<'_, String> {
    /// Read the flag, using `default` if it isn't set or can't be read.
    #[must_use]
    pub fn with_default(self, default: impl Into<String>) -> Flag<String> {
        self.read(default.into())
    }
}

impl<T> FlagRead<'_, T> {
    fn read(self, default: T) -> Flag<T>
    where
        T: Value,
    {
        let env = |name: &str| std::env::var(name);
        let cached = self.cache.read();
        resolve(&cached.snapshot, env, self.key, self.env_var, default)
    }
}

#[derive(Default)]
struct Cache(RwLock<Cached>);

#[derive(Default)]
struct Cached {
    snapshot: Snapshot,
    version: u64,
}

impl Cache {
    // Nothing panics while holding the lock, so a poisoned one is still usable.
    fn read(&self) -> RwLockReadGuard<'_, Cached> {
        self.0.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> RwLockWriteGuard<'_, Cached> {
        self.0.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Take a full load as the truth, even if its version went backwards, as it
    /// does when a cluster is restored from a backup.
    fn replace(&self, data: BTreeMap<String, String>, version: &str) {
        let mut cached = self.write();
        cached.snapshot.data = Some(data);
        cached.version = version.parse().unwrap_or(0);
    }

    /// Take one change, unless something newer has already arrived. Writes and
    /// the watch both land here and can finish in either order.
    fn apply(&self, configmap: ConfigMap) {
        self.apply_data(configmap.metadata.resource_version, configmap.data);
    }

    fn apply_data(&self, version: Option<String>, data: Option<BTreeMap<String, String>>) {
        let version = version.and_then(|v| v.parse().ok()).unwrap_or(0);
        let mut cached = self.write();
        if version >= cached.version {
            cached.snapshot.data = Some(data.unwrap_or_default());
            cached.version = version;
        }
    }

    fn fail(&self, problem: String) {
        self.write().snapshot.problem = Some(problem);
    }

    fn recover(&self) {
        self.write().snapshot.problem = None;
    }
}

/// Load the ConfigMap, then follow its changes, forever. Any failure keeps the
/// last known values, records the problem and starts over with a fresh load.
async fn follow(store: ConfigMapStore, cache: Arc<Cache>, ready: watch::Sender<bool>) {
    let mut retry = MIN_RETRY;
    loop {
        let started = Instant::now();
        let problem = match load_and_watch(&store, &cache, &ready).await {
            Ok(never) => match never {},
            Err(problem) => problem,
        };
        // A watch that has outlived the server's history is routine: reload quietly.
        if let Some(problem) = problem {
            tracing::warn!(configmap = store.name, %problem, "can't follow the flags ConfigMap");
            cache.fail(problem);
            ready.send_replace(true);
        }
        if started.elapsed() > MAX_RETRY {
            retry = MIN_RETRY;
        }
        sleep(retry).await;
        retry = (retry * 2).min(MAX_RETRY);
    }
}

/// `Err(None)` asks for a fresh load without reporting a problem.
async fn load_and_watch(
    store: &ConfigMapStore,
    cache: &Cache,
    ready: &watch::Sender<bool>,
) -> Result<std::convert::Infallible, Option<String>> {
    let (data, mut version) = timeout(REQUEST_DEADLINE, store.load_versioned())
        .await
        .map_err(|_| Some("timed out loading it".to_owned()))?
        .map_err(|error| Some(error.to_string()))?;
    cache.replace(data, &version);

    let params = WatchParams::default()
        .fields(&store.field_selector())
        .timeout(WATCH_SECONDS);
    loop {
        let opened = Instant::now();
        let events = timeout(REQUEST_DEADLINE, store.api.watch(&params, &version))
            .await
            .map_err(|_| Some("timed out opening a watch".to_owned()))?
            .map_err(|error| Some(Error::from(error).to_string()))?;
        pin_mut!(events);
        // Only a working watch means the values will stay current.
        cache.recover();
        ready.send_replace(true);

        while let Some(event) = timeout(WATCH_DEADLINE, events.next())
            .await
            .map_err(|_| Some("the watch went silent".to_owned()))?
        {
            match event.map_err(|error| Some(Error::from(error).to_string()))? {
                WatchEvent::Added(cm) | WatchEvent::Modified(cm) => {
                    if let Some(seen) = &cm.metadata.resource_version {
                        version.clone_from(seen);
                    }
                    cache.apply(cm);
                }
                WatchEvent::Deleted(cm) => {
                    if let Some(seen) = &cm.metadata.resource_version {
                        version.clone_from(seen);
                    }
                    cache.apply_data(cm.metadata.resource_version, None);
                }
                WatchEvent::Bookmark(bookmark) => version = bookmark.metadata.resource_version,
                WatchEvent::Error(status) if status.code == 410 => return Err(None),
                WatchEvent::Error(status) => return Err(Some(status.message)),
            }
        }

        // Don't spin if something keeps closing the watch right away.
        if opened.elapsed() < Duration::from_secs(1) {
            sleep(Duration::from_secs(1)).await;
        }
    }
}

#[cfg(test)]
mod tests;
