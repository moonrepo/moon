use crate::checks_runner::ChecksRunner;
use crate::command_builder::CommandBuilder;
use crate::output_archiver::OutputArchiver;
use crate::output_hydrater::{HydrateFrom, HydrateOutcome, OutputHydrater};
use crate::run_state::*;
use crate::task_executor::TaskExecutor;
use crate::task_runner_error::TaskRunnerError;
use moon_action::{ActionNode, ActionStatus, Operation, OperationList, OperationMeta};
use moon_action_context::{ActionContext, TargetState};
use moon_app_context::AppContext;
use moon_cache::{CacheItem, StorageOptions};
use moon_common::format_error_chain;
use moon_config::TaskDependencyType;
use moon_console::TaskReportItem;
use moon_daemon_client::DaemonClient;
use moon_hash::{ContentHash, ContentHasher};
use moon_layout_graph::LayoutGraph;
use moon_process::ProcessError;
use moon_project::Project;
use moon_task::{Task, TaskCheck, TaskCheckFingerprint, TaskCheckType, TaskExpectedFailure};
use moon_task_hasher::*;
use moon_time::{is_stale, now_millis};
use starbase_utils::fs;
use std::path::PathBuf;
use std::sync::Arc;
use tracing::{debug, instrument, warn};

#[derive(Debug)]
pub struct TaskRunResult {
    pub hash: Option<ContentHash>,
    pub error: Option<miette::Report>,
    pub operations: OperationList,
}

pub struct TaskRunner<'task> {
    app_context: &'task Arc<AppContext>,
    layout_graph: &'task LayoutGraph,
    project: &'task Arc<Project>,
    pub task: &'task Arc<Task>,

    archiver: OutputArchiver<'task>,
    hydrater: OutputHydrater<'task>,

    // Public for testing
    pub cache: CacheItem<TaskRunCacheState>,
    pub operations: OperationList,
    pub report: TaskReportItem,
    pub state: TaskRunState,
}

/// Whether every dependency of the task is in a state that allows the task to
/// run. Returns false when a dependency has failed or has been skipped, in
/// which case the task must be skipped as well.
pub fn is_task_dependencies_complete(task: &Task, context: &ActionContext) -> miette::Result<bool> {
    if task.deps.is_empty() {
        return Ok(true);
    }

    for dep in &task.deps {
        // Cleanup dependencies run *after* this task, so have not ran yet
        if matches!(dep.type_of, TaskDependencyType::Cleanup)
            || context.is_dependency_ignored(&task.target, &dep.target)
        {
            continue;
        }

        if let Some(is_complete) = context
            .target_states
            .read_sync(&dep.target, |_, state| state.is_complete())
        {
            if is_complete {
                continue;
            }

            debug!(
                task_target = task.target.as_str(),
                dependency_target = dep.target.as_str(),
                "Task dependency has failed or has been skipped, skipping this task",
            );

            return Ok(false);
        }
        // Wait dependencies only need to have started, so may still be running
        else if matches!(dep.type_of, TaskDependencyType::Wait) {
            continue;
        } else {
            return Err(TaskRunnerError::MissingDependencyHash {
                dep_target: dep.target.clone(),
                target: task.target.clone(),
            }
            .into());
        }
    }

    Ok(true)
}

impl<'task> TaskRunner<'task> {
    pub fn new(
        app_context: &'task Arc<AppContext>,
        layout_graph: &'task LayoutGraph,
        project: &'task Arc<Project>,
        task: &'task Arc<Task>,
        daemon_client: Option<DaemonClient>,
    ) -> miette::Result<Self> {
        debug!(
            task_target = task.target.as_str(),
            "Creating a task runner for target"
        );

        let mut cache = app_context
            .cache_engine
            .state
            .load_target_last_run::<TaskRunCacheState>(&task.target)?;

        if cache.data.target.is_empty() {
            cache.data.target = task.target.to_string();
        }

        Ok(Self {
            state: TaskRunState::new(app_context, task),
            cache,
            archiver: OutputArchiver::new(app_context, task, daemon_client.clone())?,
            hydrater: OutputHydrater::new(app_context, task, daemon_client)?,
            project,
            report: TaskReportItem {
                output_style: task.options.output_style,
                ..Default::default()
            },
            task,
            app_context,
            layout_graph,
            operations: OperationList::default(),
        })
    }

    async fn internal_run(
        &mut self,
        context: &ActionContext,
        node: &ActionNode,
    ) -> miette::Result<Option<ContentHash>> {
        // If a dependency has failed or been skipped, we should skip this task
        if !self.is_dependencies_complete(context)? {
            self.skip()?;

            return Ok(None);
        }

        // If the task is for another operating system, it has nothing to run,
        // so skip it before hashing, so that it's never cached or hydrated
        if self.task.is_excluded_from_current_os() {
            self.skip_os()?;

            return Ok(None);
        }

        // Otherwise always generate a hash
        let hash = self.hash(context, node).await?;

        if self.is_cache_enabled() {
            debug!(
                task_target = self.task.target.as_str(),
                "Caching is enabled for task, will attempt to hydrate and archive outputs"
            );

            // Another task depends on this task running after it (cleanup), or
            // alongside it (wait), so it must run its command, and not be hydrated
            if context.should_always_run(&self.task.target) {
                debug!(
                    task_target = self.task.target.as_str(),
                    "Not hydrating task, as another task depends on it running its command"
                );
            }
            // Exit early if this build has already been cached/hashed
            else if self.hydrate(&hash).await? {
                return Ok(Some(hash));
            }

            // Otherwise build and execute the command as a child process
            self.execute(context, node).await?;

            // If we created outputs, archive them into the cache
            self.archive(&hash).await?;
        } else {
            debug!(
                task_target = self.task.target.as_str(),
                "Caching is disabled for task, will attempt to run the command as normal"
            );

            // Build and execute without managing cache
            self.execute(context, node).await?;
        }

        Ok(Some(hash))
    }

    #[instrument(skip(self, context))]
    pub async fn run(
        &mut self,
        context: &ActionContext,
        node: &ActionNode,
    ) -> miette::Result<TaskRunResult> {
        let is_primary = context.is_primary_target(&self.task.target);

        self.report.output_prefix = Some(context.get_target_prefix(&self.task.target));
        self.report.output_style = context.output_style.or(self.task.options.output_style);
        self.report.primary = is_primary;

        // Only this run determines whether the state is saved, not a previous one
        self.state.reused_previous_outputs = false;

        let result = self.internal_run(context, node).await;

        // Reusing the previous run's outputs changes nothing but the run time,
        // and the cache lifetime starts when the outputs were created
        if !self.state.reused_previous_outputs {
            self.cache.data.last_run_time = now_millis();
            self.cache.save()?;
        }

        match result {
            Ok(maybe_hash) => {
                context.set_target_state(
                    &self.task.target,
                    self.state.target.take().unwrap_or(TargetState::Passthrough),
                );

                self.report.hash = maybe_hash.as_ref().map(|h| h.to_string());

                self.app_context.console.on_task_completed(
                    &self.task.target,
                    &self.operations,
                    &self.report,
                    None,
                )?;

                Ok(TaskRunResult {
                    error: None,
                    hash: maybe_hash,
                    operations: self.operations.take(),
                })
            }
            Err(error) => {
                context.set_target_state(
                    &self.task.target,
                    self.state.target.take().unwrap_or(TargetState::Failed),
                );

                self.inject_failed_task_execution(Some(&error))?;

                self.app_context.console.on_task_completed(
                    &self.task.target,
                    &self.operations,
                    &self.report,
                    Some(&error),
                )?;

                Ok(TaskRunResult {
                    error: Some(error),
                    hash: None,
                    operations: self.operations.take(),
                })
            }
        }
    }

    #[cfg(debug_assertions)]
    pub async fn run_with_panic(
        &mut self,
        context: &ActionContext,
        node: &ActionNode,
    ) -> miette::Result<TaskRunResult> {
        let result = self.run(context, node).await?;

        if let Some(error) = result.error {
            panic!("{}", error.to_string());
        }

        Ok(result)
    }

    #[instrument(skip(self))]
    pub async fn is_cached(&mut self, hash: &str) -> miette::Result<Option<HydrateFrom>> {
        let cache_engine = &self.app_context.cache_engine;

        debug!(
            task_target = self.task.target.as_str(),
            hash, "Checking if task has been cached using hash"
        );

        // If a lifetime has been configured, we need to check the last run and the archive
        // for staleness, and return a cache miss/skip
        let cache_lifetime = match &self.task.options.cache_lifetime {
            Some(lifetime) => Some(self.app_context.cache_engine.parse_lifetime(lifetime)?),
            None => None,
        };

        let is_cache_stale = || {
            if let Some(duration) = cache_lifetime
                && self.cache.data.last_run_time > 0
                && is_stale(self.cache.data.last_run_time, duration)
            {
                debug!(
                    task_target = self.task.target.as_str(),
                    hash,
                    "Cache skip, a lifetime has been configured and the last run is stale, continuing run"
                );

                return true;
            }

            false
        };

        // If hash is the same as the previous build, we can simply abort!
        // However, ensure the outputs also exist, otherwise we should hydrate
        if self.cache.data.exit_code == 0
            && self.cache.data.hash == hash
            && self
                .archiver
                .has_previous_outputs_been_created(&self.cache.data.output_globs_hash)?
        {
            if is_cache_stale() {
                return Ok(None);
            }

            debug!(
                task_target = self.task.target.as_str(),
                hash, "Hash matches previous run, reusing existing outputs"
            );

            return Ok(Some(HydrateFrom::PreviousOutput));
        }

        if !cache_engine.is_readable() {
            debug!(
                task_target = self.task.target.as_str(),
                hash, "Cache is not readable, continuing run"
            );

            return Ok(None);
        }

        // A previous run that failed doesn't prevent hydration, as failed runs
        // are never archived, so a manifest for this hash is always from a run
        // that passed. The previous run may have also been for a different hash!

        // Check if last run is stale
        if is_cache_stale() {
            return Ok(None);
        }

        // Then check the storage backends, but don't bubble up errors,
        // just treat them as cache misses
        if self.state.digest.is_valid() {
            match self
                .app_context
                .cache_engine
                .actions_storage
                .with_options(StorageOptions {
                    include_local: self.state.local_cache_readable,
                    include_remote: self.state.remote_cache_readable,
                    ..Default::default()
                })
                .load_task_manifest(&self.state.digest)
                .await
            {
                Ok(Some(source)) => {
                    // Like the last run, a stored manifest is checked against
                    // the lifetime by its own age, as the last run may be for
                    // another hash, or may have failed. Without a timestamp, or
                    // with one in the future, the age is unknown, so it's fresh
                    if let Some(duration) = cache_lifetime
                        && let Some(stored_at) = source.manifest.upload_completed_at
                        && stored_at.elapsed().is_ok_and(|elapsed| elapsed >= duration)
                    {
                        debug!(
                            task_target = self.task.target.as_str(),
                            hash,
                            "Cache skip, a lifetime has been configured and the cached manifest is stale, continuing run"
                        );

                        return Ok(None);
                    }

                    return Ok(Some(HydrateFrom::Storage(Box::new(source))));
                }
                Ok(None) => {}
                Err(error) => {
                    warn!(
                        task_target = self.task.target.as_str(),
                        hash,
                        error = format_error_chain(&error),
                        "Failed to check storage backends for a cached manifest, treating as a cache miss"
                    );
                }
            }
        }

        debug!(
            task_target = self.task.target.as_str(),
            hash, "Cache miss, continuing run"
        );

        Ok(None)
    }

    pub fn is_cache_enabled(&self) -> bool {
        // If the VCS root does not exist (like in a Docker container),
        // we should avoid failing and simply disable caching
        self.task.options.cache.is_enabled() && self.app_context.vcs.is_enabled()
    }

    #[instrument(skip_all)]
    pub fn is_dependencies_complete(&self, context: &ActionContext) -> miette::Result<bool> {
        is_task_dependencies_complete(self.task, context)
    }

    #[instrument(skip_all)]
    pub async fn hash(
        &mut self,
        context: &ActionContext,
        node: &ActionNode,
    ) -> miette::Result<ContentHash> {
        debug!(
            task_target = self.task.target.as_str(),
            "Generating a unique hash for this task"
        );

        let cache_engine = &self.app_context.cache_engine;
        let mut hasher = ContentHasher::new(&node.label());
        let mut operation = Operation::hash_generation();

        // Hash common fields
        self.state.env_files = hash_common_task_contents(
            self.app_context,
            context,
            self.project,
            self.task,
            node,
            &mut hasher,
        )
        .await?;

        // Hash toolchain fields
        hash_toolchain_task_contents(
            self.app_context,
            self.layout_graph,
            self.project,
            self.task,
            &mut hasher,
        )
        .await?;

        // Hash task checks
        self.hash_checks(&mut hasher).await?;

        // Generate the digest and store values
        let digest = cache_engine
            .objects_storage
            .store_hash_fingerprint_with_hasher(hasher)
            .await?;

        operation.meta.set_hash(&digest.hash);
        operation.finish(ActionStatus::Passed);

        self.operations.push(operation);
        self.report.hash = Some(digest.hash.to_string());
        self.state.digest = digest.clone();

        debug!(
            task_target = self.task.target.as_str(),
            hash = digest.hash.as_str(),
            "Generated a unique hash"
        );

        Ok(digest.hash)
    }

    #[instrument(skip(self, hasher))]
    pub async fn hash_checks(&mut self, hasher: &mut ContentHasher) -> miette::Result<()> {
        let checks = ChecksRunner::new(self.app_context, self.project, self.task)?
            .execute(vec![TaskCheckType::Fingerprint])
            .await?;

        if checks.is_empty() {
            return Ok(());
        }

        let mut fingerprint = TaskChecksFingerprint::default();

        for check_result in checks {
            // If a hard failure, we should abort the runner
            if let Some(error) = check_result.error {
                return Err(error);
            }

            let timed_out = check_result.attempt.status == ActionStatus::TimedOut;

            self.operations.push(check_result.attempt);

            let Some(output) = check_result.output else {
                if timed_out {
                    return Err(TaskRunnerError::FingerprintCheckTimedOut {
                        target: self.task.target.clone(),
                        script: check_result.check.get_script().into(),
                    }
                    .into());
                }

                continue;
            };

            // If the check failed, we should fail with a descriptive error
            if !output.success() {
                return Err(TaskRunnerError::FingerprintCheckFailed {
                    target: self.task.target.clone(),
                    script: check_result.check.get_script().into(),
                    error: Box::new(output.to_error("<fingerprint>", true)),
                }
                .into());
            }

            // Otherwise extract and filter the output
            let mut info = output.to_info();

            if let TaskCheck::Fingerprint(check) = &check_result.check {
                match check.hash {
                    TaskCheckFingerprint::Enabled(state) => {
                        // Don't hash anything if disabled!
                        if !state {
                            continue;
                        }
                    }
                    TaskCheckFingerprint::ExitCode => {
                        info.stderr = None;
                        info.stdout = None;
                    }
                    TaskCheckFingerprint::Stderr => {
                        info.exit_code = None;
                        info.stdout = None;
                    }
                    TaskCheckFingerprint::Stdout => {
                        info.exit_code = None;
                        info.stderr = None;
                    }
                };
            } else {
                unreachable!();
            }

            fingerprint
                .checks
                .insert(check_result.check.get_script().into(), info);
        }

        if !fingerprint.checks.is_empty() {
            hasher.hash_content(fingerprint)?;
        }

        Ok(())
    }

    #[instrument(skip(self, context, node))]
    pub async fn execute(
        &mut self,
        context: &ActionContext,
        node: &ActionNode,
    ) -> miette::Result<()> {
        // If the task is a no-operation, we should exit early
        if self.task.is_no_op() {
            self.skip_no_op()?;

            return Ok(());
        }

        // The pipeline may have been aborted or interrupted while this task was
        // preparing to run (generating its hash, checking the cache, etc), in
        // which case its checks and command must not run, as nothing would
        // terminate their processes
        if context.should_stop(&self.task.target) {
            self.skip_stopped()?;

            return Ok(());
        }

        // Execute the task checks first, if any, and exit early if they fail
        if self.execute_checks().await? {
            self.skip_conditional()?;

            return Ok(());
        }

        debug!(
            task_target = self.task.target.as_str(),
            "Building and executing the task command"
        );

        // Build the command from the current task
        let mut builder = CommandBuilder::new(self.app_context, self.project, self.task);
        builder.set_dependencies_roots(self.layout_graph.dependencies_roots(&self.project.id));
        if let Some(env_files) = &self.state.env_files {
            builder.set_env_files(env_files);
        }

        let command = builder
            .build(
                context,
                node,
                self.report.hash.as_deref().unwrap_or_default(),
            )
            .await?;

        // Execute the command and gather all attempts made
        let executor = TaskExecutor::new(self.app_context, self.project, self.task, node, command);

        let result = if let Some(lock) = &self.task.options.lock {
            let mut operation = Operation::lock_acquisition();

            debug!(
                task_target = self.task.target.as_str(),
                lock = lock.get_name(),
                type = lock.get_type(),
                "Waiting to acquire task lock"
            );

            let locked = context.get_or_create_lock(lock).await;
            let _guard = locked.lock(&self.app_context.cache_engine).await?;

            debug!(
                task_target = self.task.target.as_str(),
                lock = lock.get_name(),
                type = lock.get_type(),
                "Acquired task lock"
            );

            operation.finish(ActionStatus::Passed);

            self.operations.push(operation);

            // Or while it was waiting on the lock
            if context.should_stop(&self.task.target) {
                self.skip_stopped()?;

                return Ok(());
            }

            // This execution is required within this block so that the
            // guard above isn't immediately dropped!
            executor.execute(context, &mut self.report).await?
        } else {
            executor.execute(context, &mut self.report).await?
        };

        // Persist the state locally and for the remote service
        if let Some(last_attempt) = result.attempts.get_last_execution() {
            self.persist_state(last_attempt)?;
        }

        // Extract the attempts from the result
        self.operations.merge(result.attempts);

        // Update the action state based on the result
        self.state.target = Some(result.run_state);

        // If the execution as a whole failed, return the error.
        // We do this here instead of in `execute` so that we can
        // capture the attempts and report them.
        if let Some(result_error) = result.error {
            return Err(result_error);
        }

        // If our last task execution was a failure, return a hard error
        if let Some(last_attempt) = self.operations.get_last_execution()
            && last_attempt.has_failed()
        {
            let code = last_attempt
                .get_exec_output()
                .and_then(|output| output.exit_code);

            // Explain why the failure was not the expected one, unless it
            // was, but processes were being terminated
            if self.task.options.is_failure_expected()
                && let Some(outcome) = code.map(TaskExpectedFailure::from_exit_code)
                && !outcome.is_expected()
            {
                let target = self.task.target.clone();

                return Err(if outcome == TaskExpectedFailure::Passed {
                    TaskRunnerError::UnexpectedPass { target }
                } else {
                    TaskRunnerError::UnexpectedFailure { target, outcome }
                }
                .into());
            }

            return Err(TaskRunnerError::RunFailed {
                target: self.task.target.clone(),
                error: Box::new(ProcessError::ExitNonZero {
                    bin: self.task.command.value.clone(),
                    status: last_attempt.get_exec_output_status(),
                    code,
                }),
            }
            .into());
        }

        Ok(())
    }

    #[instrument(skip(self))]
    pub async fn execute_checks(&mut self) -> miette::Result<bool> {
        let checks = ChecksRunner::new(self.app_context, self.project, self.task)?
            .execute(vec![TaskCheckType::Condition, TaskCheckType::Requirement])
            .await?;

        if checks.is_empty() {
            return Ok(false);
        }

        let mut has_conditions = false;
        let mut all_conditions_met = true;

        for check_result in checks {
            // If a hard failure, we should abort the runner
            if let Some(error) = check_result.error {
                return Err(error);
            }

            let timed_out = check_result.attempt.status == ActionStatus::TimedOut;

            self.operations.push(check_result.attempt);

            match check_result.check {
                // Success: Track the skipped state. If all conditions pass, skip running the task.
                // Failure: Do not return an error, as the task itself will run instead.
                TaskCheck::Condition(condition) => {
                    let passed = check_result
                        .output
                        .as_ref()
                        .is_some_and(|output| output.success());

                    debug!(
                        task_target = self.task.target.as_str(),
                        check = condition.script,
                        passed,
                        exit_code = check_result
                            .output
                            .as_ref()
                            .and_then(|output| output.code()),
                        "Checking condition"
                    );

                    has_conditions = true;

                    if !passed {
                        all_conditions_met = false;
                    }
                }
                // Success: Continue on to the next check.
                // Failure: Return an error, as the task itself should not run.
                TaskCheck::Requirement(requirement) => {
                    debug!(
                        task_target = self.task.target.as_str(),
                        check = requirement.script,
                        exit_code = check_result
                            .output
                            .as_ref()
                            .and_then(|output| output.code()),
                        "Checking requirement"
                    );

                    match check_result.output {
                        Some(output) if !output.success() => {
                            return Err(TaskRunnerError::RequirementCheckFailed {
                                target: self.task.target.clone(),
                                script: requirement.script,
                                error: Box::new(output.to_error("<requirement>", true)),
                            }
                            .into());
                        }
                        None if timed_out => {
                            return Err(TaskRunnerError::RequirementCheckTimedOut {
                                target: self.task.target.clone(),
                                script: requirement.script,
                            }
                            .into());
                        }
                        _ => {}
                    }
                }
                TaskCheck::Fingerprint(_) => {
                    unreachable!();
                }
            };
        }

        // Only skip if all conditions pass, otherwise we should run the task as normal
        if has_conditions {
            if all_conditions_met {
                return Ok(true);
            }

            debug!(
                task_target = self.task.target.as_str(),
                "Will continue to run the task as not all conditional checks have passed"
            );
        }

        Ok(false)
    }

    #[instrument(skip(self))]
    pub fn skip(&mut self) -> miette::Result<()> {
        debug!(task_target = self.task.target.as_str(), "Skipping task");

        self.operations.push(Operation::new_finished(
            OperationMeta::TaskExecution(Default::default()),
            ActionStatus::Skipped,
        ));

        self.state.target = Some(TargetState::Skipped);

        Ok(())
    }

    /// Skip the task because the pipeline was aborted or interrupted
    /// before its command could be ran.
    #[instrument(skip(self))]
    pub fn skip_stopped(&mut self) -> miette::Result<()> {
        debug!(
            task_target = self.task.target.as_str(),
            "Skipping task as the pipeline has been aborted or interrupted"
        );

        self.operations.push(Operation::new_finished(
            OperationMeta::TaskExecution(Default::default()),
            ActionStatus::Skipped,
        ));

        self.state.target = Some(TargetState::Skipped);

        Ok(())
    }

    #[instrument(skip(self))]
    pub fn skip_conditional(&mut self) -> miette::Result<()> {
        debug!(
            task_target = self.task.target.as_str(),
            "Skipping task as all conditional checks have passed"
        );

        self.operations.push(Operation::new_finished(
            OperationMeta::TaskExecution(Default::default()),
            ActionStatus::Skipped,
        ));

        self.state.target = Some(TargetState::SkippedConditional(
            self.report.hash.as_deref().unwrap_or("passthrough").into(),
        ));

        Ok(())
    }

    /// Skip the task because it has been restricted to other operating systems.
    /// Unlike a skip from a dependency, tasks that depend on it still run.
    #[instrument(skip(self))]
    pub fn skip_os(&mut self) -> miette::Result<()> {
        debug!(
            task_target = self.task.target.as_str(),
            os_list = ?self.task.options.os.iter().flatten().map(|os| os.to_string()).collect::<Vec<_>>(),
            "Skipping task as it's for another operating system"
        );

        self.operations.push(Operation::new_finished(
            OperationMeta::TaskExecution(Default::default()),
            ActionStatus::Skipped,
        ));

        self.state.target = Some(TargetState::SkippedOs);

        Ok(())
    }

    #[instrument(skip(self))]
    pub fn skip_no_op(&mut self) -> miette::Result<()> {
        debug!(
            task_target = self.task.target.as_str(),
            "Skipping task as its a no-operation"
        );

        self.operations.push(Operation::new_finished(
            OperationMeta::NoOperation,
            ActionStatus::Passed,
        ));

        self.state.target = Some(TargetState::from_hash(self.report.hash.as_deref()));

        Ok(())
    }

    #[instrument(skip(self))]
    pub async fn archive(&mut self, hash: &str) -> miette::Result<bool> {
        if self
            .state
            .target
            .as_ref()
            .is_some_and(|state| state.is_skipped())
        {
            return Ok(false);
        }

        let mut operation = Operation::archive_creation();
        let task_target = self.task.target.as_str();

        debug!(task_target, "Running cache archiving operation");

        let outcome = self.archiver.archive(hash, &self.state).await?;

        if outcome.queued {
            debug!(task_target, "Enqueued cache archiving operation");

            operation.finish(ActionStatus::Passed);
        } else {
            debug!(task_target, "Nothing to archive");

            operation.finish(ActionStatus::Skipped);
        }

        self.cache.data.output_globs_hash = outcome.output_globs_hash.unwrap_or_default();
        self.operations.push(operation);

        Ok(outcome.queued)
    }

    #[instrument(skip(self))]
    pub async fn hydrate(&mut self, hash: &str) -> miette::Result<bool> {
        let mut operation = Operation::output_hydration();
        let task_target = self.task.target.as_str();

        // Not cached
        let Some(from) = self.is_cached(hash).await? else {
            debug!(task_target, "Nothing to hydrate");

            operation.finish(ActionStatus::Skipped);

            self.operations.push(operation);

            return Ok(false);
        };

        // Cached, attempt to hydrate
        debug!(
            task_target,
            hydrate_from = ?from,
            "Running cache hydration operation"
        );

        let from_previous_outputs = matches!(from, HydrateFrom::PreviousOutput);

        // Hydrating deletes and replaces the outputs on disk, and may fail part
        // way through, so they are no longer from the previous hash, and must
        // not be reused for it. The new hash is recorded once hydrated.
        if !from_previous_outputs {
            self.cache.data.hash.clear();
        }

        let hydrated = match self.hydrater.hydrate(from, hash, &self.state).await? {
            HydrateOutcome::Skipped => {
                debug!(task_target, "Skipping hydration");

                operation.finish(ActionStatus::Skipped);

                false
            }
            HydrateOutcome::Missed => {
                debug!(task_target, "Did not hydrate");

                operation.finish(ActionStatus::Invalid);

                false
            }
            HydrateOutcome::Hit => {
                debug!(task_target, "Ran cache hydration operation");

                // Reusing the previous run's outputs, so read the stdout/stderr logs
                // persisted by that run, since the command executor does not run!
                if let Some(output) = operation.get_exec_output_mut() {
                    output.command = Some(self.task.get_command_line());
                    output.exit_code = Some(self.cache.data.exit_code);

                    let state_dir = self
                        .app_context
                        .cache_engine
                        .state
                        .get_target_dir(&self.task.target);

                    if let Some(log) = read_log(state_dir.join("stderr.log"))? {
                        output.set_stderr(log);
                    }

                    if let Some(log) = read_log(state_dir.join("stdout.log"))? {
                        output.set_stdout(log);
                    }
                }

                operation.finish(ActionStatus::Cached);

                true
            }
            HydrateOutcome::HitFromStorage(manifest, is_remote) => {
                debug!(
                    task_target = self.task.target.as_str(),
                    "Ran cache hydration operation"
                );

                // If we received a cache manifest from storage, extract the logs
                // from it since the command executor does not run!
                if let Some(output) = operation.get_exec_output_mut() {
                    output.command = Some(self.task.get_command_line());
                    output.exit_code = Some(manifest.exit_code);

                    if let Some(bytes) = &manifest.stderr_bytes {
                        output.set_stderr(String::from_utf8_lossy(bytes).into());
                    }

                    if let Some(bytes) = &manifest.stdout_bytes {
                        output.set_stdout(String::from_utf8_lossy(bytes).into());
                    }
                }

                operation.finish(if is_remote {
                    ActionStatus::CachedFromRemote
                } else {
                    ActionStatus::Cached
                });

                self.persist_state(&operation)?;

                true
            }
        };

        self.operations.push(operation);

        if hydrated {
            // Outputs were just restored from a cache, so record them
            if !from_previous_outputs {
                self.record_output_globs()?;
            }

            self.cache.data.hash = hash.to_owned();
            self.state.reused_previous_outputs = from_previous_outputs;
            self.state.target = Some(TargetState::Passed(hash.to_owned()));
        }

        Ok(hydrated)
    }

    /// Record a hash of the files currently matched by output globs, and of
    /// optional output files that exist, so that a subsequent run with the same
    /// hash can verify the outputs still exist, and reuse them instead of
    /// hydrating (which deletes and recreates them).
    fn record_output_globs(&mut self) -> miette::Result<()> {
        self.cache.data.output_globs_hash = self.archiver.hash_output_globs()?.unwrap_or_default();

        Ok(())
    }

    // If a task fails *before* the command is actually executed, say during the command
    // build process, or the toolchain plugin layer, that error is not bubbled up as a
    // failure, and the last operation is used instead (which is typically skipped).
    // To handle this weird scenario, we inject a failed task execution at the end.
    fn inject_failed_task_execution(
        &mut self,
        report: Option<&miette::Report>,
    ) -> miette::Result<()> {
        let has_exec = self
            .operations
            .iter()
            .any(|operation| operation.meta.is_task_execution());

        if has_exec {
            return Ok(());
        }

        let mut operation = Operation::task_execution(&self.task.command);

        if let Some(output) = operation.get_exec_output_mut() {
            output.exit_code = Some(-1);
        }

        operation.finish(ActionStatus::Aborted);

        self.app_context.console.on_task_finished(
            &self.task.target,
            &operation,
            &self.report,
            report,
        )?;

        self.operations.push(operation);

        Ok(())
    }

    fn persist_state(&mut self, operation: &Operation) -> miette::Result<()> {
        self.state.operation = operation.to_owned();

        let state_dir = self
            .app_context
            .cache_engine
            .state
            .get_target_dir(&self.task.target);
        let err_path = state_dir.join("stderr.log");
        let out_path = state_dir.join("stdout.log");

        if let Some(output) = operation.get_exec_output() {
            // Only record the hash once the task has a result for it, as the
            // outputs on disk are then from this hash, and not a previous one.
            // If the task stopped before running, they are still from the
            // previous hash, and must not be reused for this one!
            self.cache.data.exit_code = output.get_exit_code();
            self.cache.data.hash = if self.is_cache_enabled() {
                self.state.digest.hash.to_string()
            } else {
                String::new()
            };

            fs::write_file(
                err_path,
                output
                    .stderr
                    .as_ref()
                    .map(|log| log.as_bytes())
                    .unwrap_or_default(),
            )?;

            fs::write_file(
                out_path,
                output
                    .stdout
                    .as_ref()
                    .map(|log| log.as_bytes())
                    .unwrap_or_default(),
            )?;
        } else {
            // Ensure logs from a previous run are removed
            fs::remove_file(err_path)?;
            fs::remove_file(out_path)?;
        }

        Ok(())
    }
}

fn read_log(path: PathBuf) -> miette::Result<Option<String>> {
    match std::fs::read_to_string(&path) {
        Ok(log) => Ok(Some(log)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(fs::FsError::Read {
            path,
            error: Box::new(error),
        }
        .into()),
    }
}
