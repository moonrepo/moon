use crate::host::*;
use crate::plugin::{Plugin, PluginRegistration};
use crate::plugin_error::PluginError;
use crate::plugin_registry::*;
use futures::StreamExt;
use futures::future;
use futures::stream::FuturesOrdered;
use miette::IntoDiagnostic;
use moon_common::{Id, IdExt};
use scc::hash_map::Entry;
use std::fmt::Debug;
use std::sync::Arc;
use tokio::sync::OnceCell;
use tracing::{debug, instrument};
use warpgate::{PluginContainer, PluginLocator, host::HostData};

impl<Cfg: PluginsConfig, Inst: Plugin> PluginRegistry<Cfg, Inst> {
    pub async fn load<I>(&self, id: I) -> miette::Result<Arc<Inst>>
    where
        I: AsRef<str>,
    {
        let id = Id::raw(id.as_ref());

        if !self.is_registered(&id).await {
            if self.config_data.get_locator(&id).is_none() {
                return Err(PluginError::UnknownId {
                    id: id.to_string(),
                    ty: self.type_of,
                }
                .into());
            }

            return Ok(self.load_many([&id]).await?.remove(0));
        }

        self.get_instance(&id).await
    }

    pub async fn load_all(&self) -> miette::Result<Vec<Arc<Inst>>> {
        let ids = self.config_data.get_ids();

        if ids.is_empty() {
            return Ok(vec![]);
        }

        debug!(
            plugin_type = self.type_of.get_label(),
            "Loading all plugins"
        );

        self.load_many(ids).await
    }

    pub async fn load_many<It, I>(&self, ids: It) -> miette::Result<Vec<Arc<Inst>>>
    where
        It: IntoIterator<Item = I>,
        I: AsRef<str>,
    {
        let ids = ids
            .into_iter()
            .map(|id| Id::raw(id.as_ref()))
            .collect::<Vec<_>>();
        let mut registered = Vec::with_capacity(ids.len());

        // First check if all of the requested plugins are already registered,
        // and if so, return them immediately. This is the hot path for every
        // plugin call, so read with a shared lock, and only once per plugin
        for id in &ids {
            registered.push(
                self.plugins
                    .read_async(id, |_, plugin| Arc::clone(plugin))
                    .await,
            );
        }

        if registered.iter().all(Option::is_some) {
            return Ok(registered.into_iter().flatten().collect());
        }

        // Otherwise load the rest of the plugins in parallel. Use ordered futures
        // (over spawned tasks) so that results are returned in the order
        // they were requested, which downstream operations rely on for
        // determinism, like hashing
        let mut futures = FuturesOrdered::new();

        for (id, plugin) in ids.into_iter().zip(registered) {
            // Already registered, which built-in plugins always are,
            // as they have no locator to load from
            if let Some(plugin) = plugin {
                futures.push_back(future::Either::Left(future::ready(Ok(Ok(plugin)))));

                continue;
            }

            let Some(locator) = self.config_data.get_locator(&id) else {
                continue;
            };

            let registry = self.to_owned();
            let locator = locator.to_owned();

            futures.push_back(future::Either::Right(tokio::spawn(Box::pin(async move {
                registry.do_load(&id, locator).await
            }))));
        }

        let mut list = vec![];

        while let Some(result) = futures.next().await {
            list.push(result.into_diagnostic()??);
        }

        Ok(list)
    }

    #[instrument(skip(self))]
    pub async fn do_load<I, L>(&self, id: I, locator: L) -> miette::Result<Arc<Inst>>
    where
        I: AsRef<str> + Debug,
        L: AsRef<PluginLocator> + Debug,
    {
        let id = Id::raw(id.as_ref());
        let locator = locator.as_ref();

        // Return early if already registered. We must NOT hold a map lock (an
        // scc entry guard) across the expensive, multi-second WASM load below:
        // doing so serializes loads that collide on a bucket and can deadlock
        // under concurrent loads (e.g. `load_many`), since a guard held across
        // an `.await` blocks other tasks (and map resizes) from making progress.
        if let Some(existing) = self
            .plugins
            .read_async(&id, |_, plugin| Arc::clone(plugin))
            .await
        {
            return Ok(existing);
        }

        // Loading compiles the WASM module, which may take multiple seconds,
        // so concurrent loads of the same plugin wait on a single load, instead
        // of each loading their own instance and discarding all but one. Like
        // above, the bucket lock is only held for the synchronous lookup.
        let once = match self.loading.entry_async(id.clone()).await {
            Entry::Occupied(entry) => Arc::clone(entry.get()),
            Entry::Vacant(entry) => {
                let once = Arc::new(OnceCell::new());
                entry.insert_entry(Arc::clone(&once));
                once
            }
        };

        once.get_or_try_init(|| self.load_and_register(&id, locator))
            .await
            .map(Arc::clone)
    }

    async fn load_and_register(
        &self,
        id: &Id,
        locator: &PluginLocator,
    ) -> miette::Result<Arc<Inst>> {
        // A concurrent load may have finished, and stopped tracking its load,
        // between the registered check above and acquiring a new load
        if let Some(existing) = self
            .plugins
            .read_async(id, |_, plugin| Arc::clone(plugin))
            .await
        {
            return Ok(existing);
        }

        debug!(
            plugin_type = self.type_of.get_label(),
            id = id.as_str(),
            "Attempting to load and register plugin",
        );

        // Load the WASM file (this must happen first because of async)
        let plugin_file = self.loader.load_plugin(id, locator).await?;

        // Create host functions (provided by warpgate)
        let functions = create_host_functions(
            self.host_data.clone(),
            HostData {
                cache_dir: self.host_data.moon_env.cache_dir.clone(),
                foreign_platform: None,
                http_client: self.loader.get_http_client()?.clone(),
                virtual_paths: self.virtual_paths.clone(),
                working_dir: self.host_data.moon_env.working_dir.clone(),
            },
        );

        // Create the manifest and let the consumer configure it
        let mut manifest = self.create_manifest(id, plugin_file.clone())?;

        self.config_data
            .configure_manifest(id, &self.host_data, &mut manifest)?;

        debug!(
            plugin_type = self.type_of.get_label(),
            id = id.as_str(),
            "Updated plugin manifest, attempting to register plugin",
        );

        // Create a new ID for the WASM manifest if it's prefixed with
        // "unstable_". The reason for this is that proto's built-in tools
        // expect a specific ID, for example "rust", and if we provide
        // "unstable_rust", it breaks in weird ways.
        let stable_id = Id::stable(id.as_str());

        // Combine everything into the container and register
        let plugin = Inst::new(PluginRegistration {
            config: self.config_data.get_json_config(id).unwrap_or_default(),
            container: PluginContainer::new(stable_id.clone(), manifest, functions)?,
            locator: locator.to_owned(),
            id: id.clone(),
            id_stable: stable_id,
            moon_env: Arc::clone(&self.host_data.moon_env),
            proto_env: Arc::clone(&self.host_data.proto_env),
            wasm_file: plugin_file,
        })
        .await?;

        debug!(
            plugin_type = self.type_of.get_label(),
            id = id.as_str(),
            "Registered plugin",
        );

        let instance = Arc::new(plugin);

        // Insert into the registry, holding the bucket lock only around the
        // synchronous insert (never across an `.await`). If an instance was
        // registered manually in the meantime, discard ours and use that one.
        let instance = match self.plugins.entry_async(id.clone()).await {
            Entry::Occupied(entry) => Arc::clone(entry.get()),
            Entry::Vacant(entry) => {
                entry.insert_entry(Arc::clone(&instance));
                instance
            }
        };

        // Stop tracking the load, as it's now read from the registry. Callers
        // waiting on the load hold their own reference to it
        let _ = self.loading.remove_async(id).await;

        Ok(instance)
    }
}
