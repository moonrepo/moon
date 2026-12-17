use crate::run_state::TaskRunState;
use crate::task_runner_error::TaskRunnerError;
use miette::IntoDiagnostic;
use moon_app_context::AppContext;
use moon_cache::{StorageOptions, TaskManifest};
use moon_common::{format_error_chain, path::to_relative_virtual_string};
use moon_daemon_client::DaemonClient;
use moon_hash::ContentHash;
use moon_manifest::TaskManifestPacker;
use moon_task::Task;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::task::spawn_blocking;
use tracing::{debug, instrument, warn};

pub struct ArchiveOutcome {
    pub queued: bool,
    pub output_globs_hash: Option<String>,
}

/// Cache outputs to the `.moon/cache` folder and to cloud storage,
/// so that subsequent builds are faster, and any local outputs
/// can be hydrated easily.
pub struct OutputArchiver<'task> {
    app_context: &'task Arc<AppContext>,
    task: &'task Arc<Task>,
    daemon_client: Option<DaemonClient>,
}

impl OutputArchiver<'_> {
    pub fn new<'task>(
        app_context: &'task Arc<AppContext>,
        task: &'task Arc<Task>,
        daemon_client: Option<DaemonClient>,
    ) -> miette::Result<OutputArchiver<'task>> {
        Ok(OutputArchiver {
            task,
            app_context,
            daemon_client,
        })
    }

    #[instrument(skip(self, state))]
    pub async fn archive(
        &self,
        hash: &str,
        state: &TaskRunState,
    ) -> miette::Result<ArchiveOutcome> {
        // This listing belongs to this execution only. A hydration or
        // subsequent command may replace the entire output tree.
        let Some(matches) = self.validated_output_matches()? else {
            return Err(TaskRunnerError::MissingOutputs {
                target: self.task.target.clone(),
            }
            .into());
        };
        let output_globs_hash = self.hash_output_matches(&matches)?;

        let task_target = self.task.target.as_str();

        if state.local_cache_writable && state.remote_cache_writable {
            debug!(
                task_target,
                hash, "Storing task outputs in local and remote caches"
            );
        } else if state.local_cache_writable {
            debug!(task_target, hash, "Storing task outputs in local cache");
        } else if state.remote_cache_writable {
            debug!(task_target, hash, "Storing task outputs in remote cache");
        } else {
            debug!(
                task_target,
                hash, "Cache is not writable, skipping task output archiving"
            );

            return Ok(ArchiveOutcome {
                queued: false,
                output_globs_hash,
            });
        }

        let use_local = state.local_cache_writable;
        let use_remote = state.remote_cache_writable;

        // Store the manifest in the local/remote caches
        if use_local || use_remote {
            let manifest = self.create_cache_manifest(state, matches).await?;
            let mut handled_by_daemon = false;

            if let Some(mut daemon) = self.daemon_client.clone() {
                // The daemon is an optimization, so if the RPC fails (the
                // daemon went away, or the message was too large), archive
                // in-process instead of failing a task that passed
                match daemon
                    .archive_task_outputs(
                        self.task.target.to_string(),
                        state.digest.clone(),
                        manifest.clone(),
                        use_local,
                        use_remote,
                    )
                    .await
                {
                    Ok(_) => {
                        handled_by_daemon = true;
                    }
                    Err(error) => {
                        warn!(
                            task_target,
                            hash,
                            error = format_error_chain(&error),
                            "Failed to archive task outputs in the daemon, archiving in-process instead"
                        );
                    }
                }
            }

            if !handled_by_daemon {
                self.app_context
                    .cache_engine
                    .actions_storage
                    .with_options(StorageOptions {
                        include_local: use_local,
                        include_remote: use_remote,
                        ..Default::default()
                    })
                    .archive_task_manifest(&state.digest, manifest)
                    .await?;
            }
        }

        Ok(ArchiveOutcome {
            queued: true,
            output_globs_hash,
        })
    }

    #[instrument(skip(self))]
    pub fn has_outputs_been_created(&self) -> miette::Result<bool> {
        Ok(self.validated_output_matches()?.is_some())
    }

    /// Missing required outputs are distinct from a valid empty match set.
    fn validated_output_matches(&self) -> miette::Result<Option<Vec<PathBuf>>> {
        if !self.has_output_files_been_created() {
            return Ok(None);
        }

        if !self.has_output_globs() {
            return Ok(Some(vec![]));
        }

        // Literal files must not satisfy a required glob.
        let matches = self
            .task
            .get_output_files(&self.app_context.workspace_root, false)?;

        if matches.is_empty()
            && !self
                .task
                .outputs
                .iter()
                .all(|output| output.is_glob() && output.is_optional())
        {
            return Ok(None);
        }

        Ok(Some(matches))
    }

    #[instrument(skip(self))]
    pub fn has_previous_outputs_been_created(
        &self,
        previous_globs_hash: &str,
    ) -> miette::Result<bool> {
        if !self.has_output_files_been_created() {
            return Ok(false);
        }

        if let Some(globs_hash) = self.hash_output_globs()?
            && globs_hash != previous_globs_hash
        {
            debug!(
                task_target = self.task.target.as_str(),
                "Files matched by output globs, or optional output files, differ from the previous run, will hydrate"
            );

            return Ok(false);
        }

        Ok(true)
    }

    /// Create a hash from the workspace relative paths of all files currently
    /// matched by output globs, and of optional output files that currently
    /// exist, so that a subsequent run can verify that the exact same set of
    /// files still exists. Returns `None` if the task has no globs that can
    /// match files (negated globs are ignored), and no optional files.
    #[instrument(skip(self))]
    pub fn hash_output_globs(&self) -> miette::Result<Option<String>> {
        let matches = if self.has_output_globs() {
            self.task
                .get_output_files(&self.app_context.workspace_root, false)?
        } else {
            vec![]
        };

        self.hash_output_matches(&matches)
    }

    fn hash_output_matches(&self, matches: &[PathBuf]) -> miette::Result<Option<String>> {
        if !self.has_output_globs()
            && !self
                .task
                .output_files
                .values()
                .any(|params| params.optional)
        {
            return Ok(None);
        }

        let workspace_root = &self.app_context.workspace_root;
        let mut paths = Vec::with_capacity(matches.len());

        for file in matches {
            paths.push(to_relative_virtual_string(file, workspace_root)?);
        }

        // Optional files are not required to exist, so their existence
        // checks are skipped, but if one existed in the previous run and
        // has since been removed, we must hydrate to restore it
        for (output, params) in &self.task.output_files {
            if params.optional && output.to_path(workspace_root).exists() {
                paths.push(output.to_string());
            }
        }

        // Walk and map order are not guaranteed
        paths.sort();

        Ok(Some(ContentHash::hash_bytes(paths.join("\0"))?.to_string()))
    }

    fn has_output_files_been_created(&self) -> bool {
        self.task.output_files.iter().all(|(output, params)| {
            params.optional || output.to_path(&self.app_context.workspace_root).exists()
        })
    }

    /// Return true if the task has output globs that can match files,
    /// as negated globs cannot match anything on their own.
    fn has_output_globs(&self) -> bool {
        self.task
            .output_globs
            .keys()
            .any(|glob| !glob.as_str().starts_with('!'))
    }

    #[instrument(skip_all)]
    async fn create_cache_manifest(
        &self,
        state: &TaskRunState,
        matches: Vec<PathBuf>,
    ) -> miette::Result<TaskManifest> {
        let task = Arc::clone(self.task);
        let workspace_root = self.app_context.workspace_root.clone();

        // Building the manifest incurs a lot of file system calls,
        // so we run it in a blocking thread to avoid blocking the async runtime
        let mut packer = spawn_blocking(move || {
            let outputs = task.merge_output_files(&workspace_root, matches);
            let mut packer = TaskManifestPacker::new(workspace_root);

            for output in outputs {
                packer.inherit_output(output)?;
            }

            Ok::<_, miette::Report>(packer)
        })
        .await
        .into_diagnostic()??;

        // Then inherit the execution operation metadata
        packer.inherit_operation(&state.operation)?;

        // Then inherit the source fingerprint, which lives in the objects
        // storage. Without an objects backend there's nothing to attach, and
        // the manifest is archived without it.
        if let Some(blob) = self
            .app_context
            .cache_engine
            .objects_storage
            .load_hash_fingerprint(&state.digest)
            .await?
        {
            packer.inherit_source(&state.digest, blob)?;
        }

        Ok(packer.pack())
    }
}
