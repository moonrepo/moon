use crate::projects_builder::ProjectSource;
use crate::workspace_builder::WorkspaceBuilderContext;
use miette::IntoDiagnostic;
use moon_async_utils::run_pooled_blocking_tasks;
use moon_blob::Blob;
use moon_cache::{CacheEngine, ContentHash, cache_item};
use moon_common::path::{PathExt, WorkspaceRelativePathBuf};
use moon_common::{Id, is_docker};
use moon_config::ProjectConfig;
use moon_env_var::GlobalEnvBag;
use moon_hash::{ContentHasher, Digest, fingerprint};
use moon_pdk_api::VirtualPath;
use rustc_hash::FxHashMap;
use serde::Serialize;
use serde::de::DeserializeOwned;
use starbase_utils::glob::{self, GlobWalkOptions};
use starbase_utils::json::serde_json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing::trace;

cache_item!(
    pub struct WorkspaceGraphCacheState {
        pub last_hash: ContentHash,

        /// The digest of the graph cached for `last_hash` in the actions
        /// storage, which is content-addressed by the serialized graph.
        pub graph_digest: Option<Digest>,

        /// Input files discovered by plugins while extending the graph
        /// during the last build. Since plugins only run on a cache miss,
        /// these must contribute to the next run's fingerprint.
        pub plugin_input_paths: BTreeSet<WorkspaceRelativePathBuf>,
    }
);

fingerprint!(
    #[derive(Debug)]
    pub struct WorkspaceGraphFingerprint<'graph> {
        // Environment variables required for cache invalidation.
        env: BTreeMap<String, String>,

        // Pkl can import other modules without changing the project file.
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        evaluated_configs: BTreeMap<WorkspaceRelativePathBuf, ContentHash>,

        // Versions of the extension plugins that may extend the graph.
        extensions: BTreeMap<Id, String>,

        // The graph stores absolute file paths, which breaks moon when
        // running tasks inside and outside of a container at the same time.
        // This flag helps to continuously bust the cache.
        in_docker: bool,

        // Project and workspace configs, toolchain inputs, and `inheritedBy`
        // files required for cache invalidation.
        inputs: BTreeMap<WorkspaceRelativePathBuf, String>,

        // Only these hashes can be discarded if a plugin changes its input
        // list. A project config or toolchain manifest may also be a plugin input.
        #[serde(skip)]
        plugin_only: Vec<WorkspaceRelativePathBuf>,

        // Sorted before applying ID overrides, which are covered by config
        // hashes. Multiple sources may share an inferred ID.
        projects: &'graph [ProjectSource],

        // Versions of the toolchain plugins that may extend the graph.
        toolchains: BTreeMap<Id, String>,

        // Version of the moon CLI. We need to include this so that the graph
        // cache is invalidated between each release, otherwise internal Rust
        // changes (in project or task crates) are not reflected until the cache
        // is invalidated, which puts the program in a weird state.
        version: String,

        // Absolute workspace root. The graph stores absolute project and task
        // paths, so a workspace that was moved or renamed cannot reuse a graph
        // built at its previous location.
        workspace_root: PathBuf,
    }
);

impl Default for WorkspaceGraphFingerprint<'_> {
    fn default() -> Self {
        WorkspaceGraphFingerprint {
            projects: &[],
            inputs: BTreeMap::default(),
            plugin_only: vec![],
            evaluated_configs: BTreeMap::new(),
            env: BTreeMap::default(),
            in_docker: is_docker(),
            extensions: BTreeMap::default(),
            toolchains: BTreeMap::default(),
            version: GlobalEnvBag::instance()
                .get("MOON_VERSION")
                .unwrap_or_default(),
            workspace_root: PathBuf::default(),
        }
    }
}

impl WorkspaceGraphFingerprint<'_> {
    pub(crate) fn create_hasher(&self) -> miette::Result<ContentHasher> {
        let mut hasher = ContentHasher::new("workspace-graph");
        hasher.hash_content(self)?;

        Ok(hasher)
    }

    /// After extending the graph, refresh just the plugin inputs. Keep the
    /// exact config hashes that were used to locate and build the projects.
    pub(crate) async fn refresh_plugin_inputs(
        &mut self,
        context: &WorkspaceBuilderContext,
        paths: &BTreeSet<WorkspaceRelativePathBuf>,
    ) -> miette::Result<()> {
        for path in self.plugin_only.drain(..) {
            self.inputs.remove(&path);
        }

        self.plugin_only.extend(
            paths
                .iter()
                .filter(|path| !self.inputs.contains_key(*path))
                .cloned(),
        );
        self.inputs
            .extend(hash_input_paths(context, self.plugin_only.clone()).await?);

        Ok(())
    }

    pub fn set_workspace_root(&mut self, root: &Path) {
        self.workspace_root = root.to_path_buf();
    }

    pub fn gather_env(&mut self) {
        let bag = GlobalEnvBag::instance();

        for key in [
            // Task options
            "MOON_OUTPUT_STYLE",
            "MOON_RETRY_COUNT",
        ] {
            self.env
                .insert(key.to_owned(), bag.get(key).unwrap_or_default());
        }
    }
}

/// Map plugin provided input files (absolute paths on the host machine)
/// into workspace relative paths for use within the graph fingerprint.
/// Files outside of the workspace root cannot be hashed, so are skipped.
pub fn map_plugin_input_paths(
    workspace_root: &Path,
    input_files: Vec<VirtualPath>,
    paths: &mut BTreeSet<WorkspaceRelativePathBuf>,
) {
    for file in input_files {
        if file.starts_with(workspace_root)
            && let Ok(rel_file) = file.as_path().relative_to(workspace_root)
        {
            paths.insert(rel_file);
        } else {
            trace!(
                file = ?file,
                "Skipping plugin input file outside of the workspace root",
            );
        }
    }
}

/// When hashing the graph, we must hash all project and workspace
/// config files, and possible plugin input files, that are required
/// to invalidate the cache. Missing files are simply omitted from
/// the result, so that file existence contributes to the hash.
async fn hash_input_paths(
    context: &WorkspaceBuilderContext,
    paths: Vec<WorkspaceRelativePathBuf>,
) -> miette::Result<BTreeMap<WorkspaceRelativePathBuf, String>> {
    // The loader probes for existence, while hashing only returns regular
    // files. A directory named moon.yml must still take precedence over
    // moon.toml and produce the usual config read error.
    let names = context.config_loader.get_project_file_names();
    let non_files = Arc::new(Mutex::new(Vec::new()));
    let found = Arc::clone(&non_files);
    let mut inputs = context
        .cache_engine
        .file_hasher
        .hash_files_with_filter(&context.workspace_root, paths, move |path, metadata| {
            if metadata.is_some_and(|meta| !meta.is_file())
                && path
                    .file_name()
                    .is_some_and(|name| names.iter().any(|candidate| name == candidate))
            {
                found.lock().unwrap().push(path.to_owned());
            }

            Ok(true)
        })
        .await?;

    for path in non_files.lock().unwrap().drain(..) {
        inputs.insert(path, "non-file".into());
    }

    Ok(inputs)
}

/// Tasks may only be inherited when a file exists within a project
/// (`inheritedBy.files`), so these files must be hashed, otherwise adding,
/// removing, or changing them would not invalidate the cache. Every possible
/// path is returned, as missing files are omitted when hashing.
fn get_inherited_by_paths(
    context: &WorkspaceBuilderContext,
    projects: &[ProjectSource],
) -> BTreeSet<WorkspaceRelativePathBuf> {
    let file_names = context
        .inherited_tasks
        .configs
        .iter()
        .filter_map(|entry| entry.config.inherited_by.as_ref()?.files.as_ref())
        .flat_map(|files| files.to_list())
        .map(|file| file.as_str())
        .collect::<BTreeSet<_>>();

    let mut paths = BTreeSet::default();

    for file_name in file_names {
        for (_, source) in projects {
            paths.insert(source.join(file_name));
        }
    }

    paths
}

/// All supported names contribute to invalidation, including configs
/// shadowed by a higher-priority extension.
fn get_config_paths(
    context: &WorkspaceBuilderContext,
    projects: &[ProjectSource],
) -> miette::Result<BTreeSet<WorkspaceRelativePathBuf>> {
    let loader = &context.config_loader;
    let names = loader.get_project_file_names();
    let mut paths = BTreeSet::new();

    for (_, source) in projects {
        paths.extend(names.iter().map(|name| source.join(name)));
    }

    let ext_glob = loader.get_ext_glob();

    for file in glob::walk_fast_with_options(
        &loader.dir,
        [&format!("*.{ext_glob}"), &format!("tasks/**/*.{ext_glob}")],
        GlobWalkOptions::default().cache().log_results(),
    )? {
        paths.insert(
            file.relative_to(&context.workspace_root)
                .into_diagnostic()?,
        );
    }

    Ok(paths)
}

/// Configs located by the fingerprint pass, keyed by project source.
/// Only Pkl needs to be evaluated before deciding whether the graph is a hit.
#[derive(Default)]
pub(crate) struct ProjectConfigs {
    pub files: FxHashMap<WorkspaceRelativePathBuf, PathBuf>,
    pub evaluated: FxHashMap<WorkspaceRelativePathBuf, ProjectConfig>,
}

async fn locate_project_configs(
    context: Arc<WorkspaceBuilderContext>,
    fingerprint: &mut WorkspaceGraphFingerprint<'_>,
) -> miette::Result<ProjectConfigs> {
    let mut configs = ProjectConfigs::default();
    let names = context.config_loader.get_project_file_names();
    let mut pkl = vec![];

    for (_, source) in fingerprint.projects {
        // Use the loader's precedence order, not the sorted hash keys.
        if let Some(name) = names
            .iter()
            .find(|name| fingerprint.inputs.contains_key(&source.join(name)))
        {
            let file = context.workspace_root.join(source.as_str()).join(name);

            if name == "moon.pkl" {
                pkl.push((source.clone(), file.clone()));
            }

            configs.files.insert(source.clone(), file);
        }
    }

    run_pooled_blocking_tasks(
        pkl,
        move |(source, file)| {
            let config = context
                .config_loader
                .load_project_config_from_file(&context.workspace_root, Some(file))?;

            Ok((source.clone(), config))
        },
        |(source, config)| {
            fingerprint
                .evaluated_configs
                .insert(source.clone(), Digest::from_data(&config)?.hash);
            configs.evaluated.insert(source, config);

            Ok(())
        },
    )
    .await?;

    Ok(configs)
}

/// Create a fingerprint for the current workspace, derived from project
/// sources, config and `inheritedBy` file contents, plugin input files
/// (discovered while extending the graph during the previous build),
/// plugin versions, and environment variables. Its hash is used to
/// invalidate the cached workspace graph.
pub(crate) async fn create_graph_fingerprint<'graph>(
    context: Arc<WorkspaceBuilderContext>,
    projects: &'graph [ProjectSource],
    plugin_input_paths: &BTreeSet<WorkspaceRelativePathBuf>,
) -> miette::Result<(WorkspaceGraphFingerprint<'graph>, ProjectConfigs)> {
    let extension_context = Arc::clone(&context);
    let extension_handle = tokio::spawn(async move {
        let mut versions = BTreeMap::default();

        for extension in extension_context.extension_registry.load_all().await? {
            if extension.has_func("extend_project_graph").await {
                versions.insert(
                    extension.id.clone(),
                    extension.metadata.plugin_version.clone(),
                );
            }
        }

        Ok::<_, miette::Report>(versions)
    });

    let project_sources = projects
        .iter()
        .map(|(_, source)| source.clone())
        .collect::<Vec<_>>();

    let toolchain_context = Arc::clone(&context);
    let toolchain_handle = tokio::spawn(async move {
        let mut paths = BTreeSet::default();
        let mut versions = BTreeMap::default();

        for toolchain in toolchain_context.toolchain_registry.load_all().await? {
            for file_name in &toolchain.metadata.manifest_file_names {
                // In the workspace root, which may not be a project
                paths.insert(WorkspaceRelativePathBuf::from(file_name.as_str()));

                // And in each project source directory
                for source in &project_sources {
                    paths.insert(source.join(file_name));
                }
            }

            if toolchain.has_func("extend_project_graph").await {
                versions.insert(
                    toolchain.id.clone(),
                    toolchain.metadata.plugin_version.clone(),
                );
            }
        }

        Ok::<_, miette::Report>((paths, versions))
    });

    let extension_versions = extension_handle.await.into_diagnostic()??;
    let (toolchain_paths, toolchain_versions) = toolchain_handle.await.into_diagnostic()??;

    let mut all_paths = get_config_paths(&context, projects)?;
    all_paths.extend(toolchain_paths);
    all_paths.extend(get_inherited_by_paths(&context, projects));
    let plugin_only = plugin_input_paths
        .difference(&all_paths)
        .cloned()
        .collect::<Vec<_>>();
    all_paths.extend(plugin_only.iter().cloned());

    let mut fingerprint = WorkspaceGraphFingerprint {
        projects,
        plugin_only,
        extensions: extension_versions,
        toolchains: toolchain_versions,
        inputs: hash_input_paths(&context, all_paths.into_iter().collect()).await?,
        ..Default::default()
    };
    fingerprint.gather_env();
    fingerprint.set_workspace_root(&context.workspace_root);

    let configs = locate_project_configs(context, &mut fingerprint).await?;

    Ok((fingerprint, configs))
}

/// Read the cached graph with the given digest from the actions storage, if
/// it exists. The blob is written by moon, and never contains comments, so
/// it's parsed directly from bytes, without stripping comments, or converting
/// to a string.
pub async fn read_cache_blob<T: DeserializeOwned>(
    cache_engine: &CacheEngine,
    digest: &Digest,
) -> miette::Result<Option<T>> {
    let Some(blob) = cache_engine
        .actions_storage
        .retrieve_blob(digest.to_owned())
        .await?
    else {
        return Ok(None);
    };

    // No task manifest references the graph, so mark it as used,
    // otherwise it would be cleaned once older than the lifetime,
    // even while it's still the current graph
    cache_engine
        .actions_storage
        .touch_blobs(vec![digest.to_owned()])
        .await;

    let data = blob.content.read_bytes()?;

    serde_json::from_slice(&data).map(Some).into_diagnostic()
}

/// Write the cached graph to the actions storage, serialized directly into
/// bytes instead of a string, and return its digest. Blobs are written
/// atomically, so a partially written graph is never read.
pub async fn write_cache_blob<T: Serialize>(
    cache_engine: &CacheEngine,
    data: &T,
) -> miette::Result<Digest> {
    let blob = Blob::from_bytes(serde_json::to_vec(data).into_diagnostic()?)?;
    let digest = blob.digest.clone();

    // Replace rather than store, so that a graph that couldn't be read back,
    // and was rebuilt with the same content (and digest), is repaired
    cache_engine
        .actions_storage
        .replace_blobs(vec![blob.into_input()])
        .await?;

    Ok(digest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use moon_hash::{ContentHasher, Digest};

    fn digest_for_root(root: &str) -> String {
        let mut fingerprint = WorkspaceGraphFingerprint::default();
        fingerprint.set_workspace_root(Path::new(root));

        let mut hasher = ContentHasher::new("workspace-graph");
        hasher.hash_content(&fingerprint).unwrap();

        Digest::from_hasher(&mut hasher).unwrap().hash.to_string()
    }

    #[test]
    fn changing_the_workspace_root_changes_the_graph_digest() {
        assert_eq!(
            digest_for_root("/repo/workspace"),
            digest_for_root("/repo/workspace")
        );
        assert_ne!(
            digest_for_root("/repo/workspace"),
            digest_for_root("/repo/moved-workspace")
        );
    }
}
