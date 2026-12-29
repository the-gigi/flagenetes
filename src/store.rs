use std::collections::BTreeMap;

use k8s_openapi::api::core::v1::ConfigMap;
use kube::api::{ListParams, Patch, PatchParams, PostParams};
use kube::{Api, Client};
use serde_json::{Value, json};

use crate::{Error, validate_key};

/// Direct, uncached access to the raw flag values in one ConfigMap.
///
/// Apps normally want [`Flagenetes`](crate::Flagenetes). This is for tools that
/// manage flags, like the `flagenetes` command.
#[derive(Clone)]
pub struct ConfigMapStore {
    pub(crate) api: Api<ConfigMap>,
    pub(crate) name: String,
}

impl ConfigMapStore {
    /// Use the ConfigMap `name` in `namespace`. It doesn't have to exist yet.
    #[must_use]
    pub fn new(client: Client, namespace: &str, name: &str) -> Self {
        Self {
            api: Api::namespaced(client, namespace),
            name: name.to_owned(),
        }
    }

    pub(crate) fn field_selector(&self) -> String {
        format!("metadata.name={}", self.name)
    }

    /// Read every value. A ConfigMap that doesn't exist is empty.
    pub async fn load(&self) -> Result<BTreeMap<String, String>, Error> {
        Ok(self.load_versioned().await?.0)
    }

    /// Also returns the version to start watching from. This lists rather than
    /// gets because a list has a version even when the ConfigMap doesn't exist.
    pub(crate) async fn load_versioned(&self) -> Result<(BTreeMap<String, String>, String), Error> {
        let params = ListParams::default().fields(&self.field_selector());
        let list = self.api.list(&params).await?;
        let version = list.metadata.resource_version.clone().unwrap_or_default();
        let data = list.items.into_iter().next().and_then(|cm| cm.data);
        Ok((data.unwrap_or_default(), version))
    }

    /// Set one key and leave the others alone, creating the ConfigMap if needed.
    pub async fn set(&self, key: &str, value: &str) -> Result<(), Error> {
        self.write(key, value).await.map(drop)
    }

    pub(crate) async fn write(&self, key: &str, value: &str) -> Result<ConfigMap, Error> {
        validate_key(key)?;
        if let Some(updated) = self.patch(key, json!(value)).await? {
            return Ok(updated);
        }
        let new = ConfigMap {
            metadata: kube::api::ObjectMeta {
                name: Some(self.name.clone()),
                ..Default::default()
            },
            data: Some(BTreeMap::from([(key.to_owned(), value.to_owned())])),
            ..Default::default()
        };
        match self.api.create(&PostParams::default(), &new).await {
            Ok(created) => Ok(created),
            // Someone else created it first, so there's something to patch now.
            Err(kube::Error::Api(status)) if status.code == 409 => {
                let params = PatchParams::default();
                let patch = Patch::Merge(json!({ "data": { key: value } }));
                Ok(self.api.patch(&self.name, &params, &patch).await?)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Remove one key. Removing a key that isn't there succeeds.
    pub async fn unset(&self, key: &str) -> Result<(), Error> {
        self.remove(key).await.map(drop)
    }

    pub(crate) async fn remove(&self, key: &str) -> Result<Option<ConfigMap>, Error> {
        validate_key(key)?;
        self.patch(key, Value::Null).await
    }

    /// `None` means the ConfigMap doesn't exist.
    async fn patch(&self, key: &str, value: Value) -> Result<Option<ConfigMap>, Error> {
        let patch = Patch::Merge(json!({ "data": { key: value } }));
        match self
            .api
            .patch(&self.name, &PatchParams::default(), &patch)
            .await
        {
            Ok(updated) => Ok(Some(updated)),
            Err(kube::Error::Api(status)) if status.code == 404 => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}
