mod utils;

use moon_action::{ActionNode, ActionStatus, RunTaskNode};
use moon_action_context::*;
use moon_cache::{CacheMode, TaskManifest, TaskManifestFile, TaskManifestSymlink};
use moon_config::{
    TaskCheck, TaskCheckConditionConfig, TaskCheckFingerprint, TaskCheckFingerprintConfig,
    TaskCheckRequirementConfig, TaskOptionLock,
};
use moon_env_var::GlobalEnvBag;
use moon_hash::{ContentHash, ContentHasher, Digest};
use moon_task::Target;
use moon_task_runner::TaskRunner;
use moon_task_runner::output_hydrater::HydrateFrom;
use moon_time::now_millis;
use rustc_hash::FxHashSet;
use utils::*;

mod task_runner {
    use super::*;

    mod run {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn skips_if_noop() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut runner = container.create_runner();
            let node = container.create_action_node();
            let context = ActionContext::default();

            runner.run_with_panic(&context, &node).await.unwrap();

            assert_ne!(
                context
                    .target_states
                    .get_sync(&runner.task.target)
                    .unwrap()
                    .get(),
                &TargetState::Failed
            );
        }

        mod has_deps {
            use super::*;

            #[tokio::test(flavor = "multi_thread")]
            #[should_panic(expected = "Encountered a missing hash for task project:dep")]
            async fn errors_if_dep_hasnt_ran() {
                let container = TaskRunnerContainer::new("runner", "has-deps").await;
                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                runner.run_with_panic(&context, &node).await.unwrap();
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_dep_skipped() {
                let container = TaskRunnerContainer::new("runner", "has-deps").await;
                let mut runner = container.create_runner();
                let node = container.create_action_node();

                let context = ActionContext::default();
                context
                    .target_states
                    .insert_sync(Target::new("project", "dep").unwrap(), TargetState::Skipped)
                    .unwrap();

                runner.run_with_panic(&context, &node).await.unwrap();

                assert_eq!(
                    context
                        .target_states
                        .get_sync(&runner.task.target)
                        .unwrap()
                        .get(),
                    &TargetState::Skipped
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_dep_failed() {
                let container = TaskRunnerContainer::new("runner", "has-deps").await;
                let mut runner = container.create_runner();
                let node = container.create_action_node();

                let context = ActionContext::default();
                context
                    .target_states
                    .insert_sync(Target::new("project", "dep").unwrap(), TargetState::Failed)
                    .unwrap();

                runner.run_with_panic(&context, &node).await.unwrap();

                assert_eq!(
                    context
                        .target_states
                        .get_sync(&runner.task.target)
                        .unwrap()
                        .get(),
                    &TargetState::Skipped
                );
            }
        }

        mod for_another_os {
            use super::*;

            fn task_for_another_os() -> &'static str {
                if moon_config::TaskOperatingSystem::Linux.is_current_system() {
                    "os-macos"
                } else {
                    "os-linux"
                }
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_without_hashing_or_caching() {
                let container = TaskRunnerContainer::new("runner", task_for_another_os()).await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                let result = runner.run_with_panic(&context, &node).await.unwrap();

                assert!(result.hash.is_none());
                assert_eq!(result.operations.len(), 1);
                assert!(result.operations[0].meta.is_task_execution());
                assert_eq!(result.operations.get_final_status(), ActionStatus::Skipped);
                assert!(!result.operations.has_executed_task());
                assert!(runner.cache.data.hash.is_empty());
                assert_eq!(
                    context
                        .target_states
                        .get_sync(&runner.task.target)
                        .unwrap()
                        .get(),
                    &TargetState::SkippedOs
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn never_hydrates_from_a_previous_run() {
                let container = TaskRunnerContainer::new("runner", task_for_another_os()).await;
                container.sandbox.enable_git();

                let node = container.create_action_node();

                for _ in 0..2 {
                    let mut runner = container.create_runner();
                    let context = ActionContext::default();

                    let result = runner.run_with_panic(&context, &node).await.unwrap();

                    assert_eq!(result.operations.get_final_status(), ActionStatus::Skipped);
                    assert!(!result.operations.iter().any(|op| op.is_cached()));
                }

                container.flush_storage().await;

                // Nothing was archived into the local storage
                for dir in ["manifests", "blobs"] {
                    let dir = container.sandbox.path().join(".moon/cache").join(dir);

                    assert!(
                        !dir.exists() || starbase_utils::fs::read_dir_all(dir).unwrap().is_empty()
                    );
                }
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_dep_failed() {
                let container = TaskRunnerContainer::new("runner", task_for_another_os()).await;
                let mut task = container.task.as_ref().to_owned();
                task.deps.push(moon_config::TaskDependencyConfig::new(
                    Target::new("project", "dep").unwrap(),
                ));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();
                let node = container.create_action_node();

                let context = ActionContext::default();
                context
                    .target_states
                    .insert_sync(Target::new("project", "dep").unwrap(), TargetState::Failed)
                    .unwrap();

                runner.run_with_panic(&context, &node).await.unwrap();

                // A failure must still propagate to dependents
                assert_eq!(
                    context.target_states.get_sync(&task.target).unwrap().get(),
                    &TargetState::Skipped
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn allows_downstream_to_run() {
                let container = TaskRunnerContainer::new("runner", "has-deps").await;
                let mut runner = container.create_runner();
                let node = container.create_action_node();

                let context = ActionContext::default();
                context
                    .target_states
                    .insert_sync(
                        Target::new("project", "dep").unwrap(),
                        TargetState::SkippedOs,
                    )
                    .unwrap();

                let result = runner.run_with_panic(&context, &node).await.unwrap();

                assert!(result.hash.is_some());
                assert!(matches!(
                    context
                        .target_states
                        .get_sync(&runner.task.target)
                        .unwrap()
                        .get(),
                    TargetState::Passed(_)
                ));
            }
        }

        mod has_checks {
            use super::*;

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_with_conditional_state_when_condition_passes() {
                let container = TaskRunnerContainer::new_os("runner", "success").await;
                container.sandbox.enable_git();
                let mut task = container.task.as_ref().to_owned();
                task.checks
                    .push(TaskCheck::Condition(TaskCheckConditionConfig {
                        script: "exit 0".into(),
                    }));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();
                let node = container.create_action_node();
                let context = ActionContext::default();

                runner.run(&context, &node).await.unwrap();

                let state = context
                    .target_states
                    .get_sync(&task.target)
                    .unwrap()
                    .get()
                    .clone();

                assert!(
                    matches!(state, TargetState::SkippedConditional(_)),
                    "expected SkippedConditional, got: {state:?}"
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn runs_normally_when_condition_fails() {
                let container = TaskRunnerContainer::new_os("runner", "success").await;
                container.sandbox.enable_git();
                let mut task = container.task.as_ref().to_owned();
                task.checks
                    .push(TaskCheck::Condition(TaskCheckConditionConfig {
                        script: "exit 1".into(),
                    }));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();
                let node = container.create_action_node();
                let context = ActionContext::default();

                runner.run(&context, &node).await.unwrap();

                let state = context
                    .target_states
                    .get_sync(&task.target)
                    .unwrap()
                    .get()
                    .clone();

                assert!(
                    !matches!(state, TargetState::SkippedConditional(_)),
                    "expected non-conditional state, got: {state:?}"
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn errors_on_failed_requirement() {
                let container = TaskRunnerContainer::new_os("runner", "success").await;
                container.sandbox.enable_git();
                let mut task = container.task.as_ref().to_owned();
                task.checks
                    .push(TaskCheck::Requirement(TaskCheckRequirementConfig {
                        script: "exit 1".into(),
                    }));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();
                let node = container.create_action_node();
                let context = ActionContext::default();

                let result = runner.run(&context, &node).await.unwrap();

                assert!(result.error.is_some());
                let err = result.error.unwrap().to_string();
                assert!(
                    err.contains("requirement check"),
                    "expected requirement error, got: {err}"
                );
            }

            // https://github.com/moonrepo/moon/issues/2818
            #[tokio::test(flavor = "multi_thread")]
            async fn errors_on_timed_out_requirement() {
                let container = TaskRunnerContainer::new_os("runner", "success").await;
                container.sandbox.enable_git();
                let mut task = container.task.as_ref().to_owned();
                task.options.timeout = Some(1);
                task.checks
                    .push(TaskCheck::Requirement(TaskCheckRequirementConfig {
                        script: if cfg!(windows) {
                            "Start-Sleep -Seconds 5"
                        } else {
                            "sleep 5"
                        }
                        .into(),
                    }));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();
                let node = container.create_action_node();
                let context = ActionContext::default();

                let result = runner.run(&context, &node).await.unwrap();

                assert!(
                    result
                        .operations
                        .iter()
                        .any(|op| op.status == ActionStatus::TimedOut),
                    "expected TimedOut operation, got: {:?}",
                    result.operations
                );
                assert!(
                    result.error.is_some(),
                    "expected requirement timeout error, got Ok"
                );
                let err = result.error.unwrap().to_string();
                assert!(
                    err.contains("requirement check") && err.contains("timed out"),
                    "expected requirement timeout error, got: {err}"
                );
            }

            // https://github.com/moonrepo/moon/issues/2818
            #[tokio::test(flavor = "multi_thread")]
            async fn errors_on_timed_out_fingerprint() {
                let container = TaskRunnerContainer::new_os("runner", "success").await;
                container.sandbox.enable_git();
                let mut task = container.task.as_ref().to_owned();
                task.options.timeout = Some(1);
                task.checks
                    .push(TaskCheck::Fingerprint(TaskCheckFingerprintConfig {
                        script: if cfg!(windows) {
                            "Start-Sleep -Seconds 5"
                        } else {
                            "sleep 5"
                        }
                        .into(),
                        hash: TaskCheckFingerprint::default(),
                    }));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();
                let node = container.create_action_node();
                let context = ActionContext::default();

                let result = runner.run(&context, &node).await.unwrap();

                assert!(
                    result
                        .operations
                        .iter()
                        .any(|op| op.status == ActionStatus::TimedOut),
                    "expected TimedOut operation, got: {:?}",
                    result.operations
                );
                assert!(
                    result.hash.is_none(),
                    "expected no hash on timed-out fingerprint check"
                );
                assert!(
                    result.error.is_some(),
                    "expected fingerprint timeout error, got Ok"
                );
                let err = result.error.unwrap().to_string();
                assert!(
                    err.contains("fingerprint check") && err.contains("timed out"),
                    "expected fingerprint timeout error, got: {err}"
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn dep_with_conditional_skip_allows_downstream() {
                let container = TaskRunnerContainer::new("runner", "has-deps").await;
                let mut runner = container.create_runner();
                let node = container.create_action_node();

                let context = ActionContext::default();
                context
                    .target_states
                    .insert_sync(
                        Target::new("project", "dep").unwrap(),
                        TargetState::SkippedConditional("abc123".into()),
                    )
                    .unwrap();

                runner.run_with_panic(&context, &node).await.unwrap();

                let state = context
                    .target_states
                    .get_sync(&runner.task.target)
                    .unwrap()
                    .get()
                    .clone();

                assert_ne!(state, TargetState::Skipped);
                assert_ne!(state, TargetState::Failed);
            }
        }

        mod with_cache {
            use super::*;

            #[tokio::test(flavor = "multi_thread")]
            async fn creates_cache_state_file() {
                let container = TaskRunnerContainer::new_os("runner", "create-file").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                runner.run_with_panic(&context, &node).await.unwrap();

                assert!(
                    container
                        .sandbox
                        .path()
                        .join(".moon/cache/states")
                        .join(container.project_id)
                        .join("create-file/lastRun.json")
                        .exists()
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn generates_a_hash() {
                let container = TaskRunnerContainer::new_os("runner", "create-file").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                let result = runner.run_with_panic(&context, &node).await.unwrap();

                assert!(result.hash.is_some());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn generates_a_hash_for_noop() {
                let container = TaskRunnerContainer::new_os("runner", "noop").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                let result = runner.run_with_panic(&context, &node).await.unwrap();

                assert!(result.hash.is_some());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn generates_same_hashes_based_on_input() {
                let container = TaskRunnerContainer::new_os("runner", "hash-inputs").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                container
                    .sandbox
                    .create_file(format!("{}/file.txt", container.project_id), "same");

                let a = runner.run_with_panic(&context, &node).await.unwrap();
                let b = runner.run_with_panic(&context, &node).await.unwrap();

                assert_eq!(a.hash, b.hash);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn generates_different_hashes_based_on_input() {
                let container = TaskRunnerContainer::new_os("runner", "hash-inputs").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                container
                    .sandbox
                    .create_file(format!("{}/file.txt", container.project_id), "before");

                let a = runner.run_with_panic(&context, &node).await.unwrap();

                container
                    .sandbox
                    .create_file(format!("{}/file.txt", container.project_id), "after");

                let b = runner.run_with_panic(&context, &node).await.unwrap();

                assert_ne!(a.hash, b.hash);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn creates_operations_for_each_step() {
                let container = TaskRunnerContainer::new_os("runner", "create-file").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                let result = runner.run_with_panic(&context, &node).await.unwrap();

                assert_eq!(result.operations.len(), 4);
                assert!(result.operations[0].meta.is_hash_generation());
                assert!(result.operations[1].meta.is_output_hydration());
                assert!(result.operations[2].meta.is_task_execution());
                assert!(result.operations[3].meta.is_archive_creation());
                assert_eq!(result.operations[0].status, ActionStatus::Passed);
                assert_eq!(result.operations[1].status, ActionStatus::Skipped);
                assert_eq!(result.operations[2].status, ActionStatus::Passed);
                assert_eq!(result.operations[3].status, ActionStatus::Passed);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn running_again_hits_the_output_cache() {
                let container = TaskRunnerContainer::new_os("runner", "create-file").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                let before = runner.run_with_panic(&context, &node).await.unwrap();

                assert_eq!(before.operations.len(), 4);

                let result = runner.run_with_panic(&context, &node).await.unwrap();

                assert_eq!(before.hash, result.hash);
                assert_eq!(result.operations.len(), 2);
                assert!(result.operations[0].meta.is_hash_generation());
                assert!(result.operations[1].meta.is_output_hydration());
                assert_eq!(result.operations[0].status, ActionStatus::Passed);
                assert_eq!(result.operations[1].status, ActionStatus::Cached);
            }

            // Another task depends on it running after it (cleanup), or alongside
            // it (wait), so it must run its command, instead of being hydrated
            #[tokio::test(flavor = "multi_thread")]
            async fn running_again_reexecutes_task_if_it_must_always_run() {
                for is_cleanup in [true, false] {
                    let container = TaskRunnerContainer::new_os("runner", "create-file").await;
                    container.sandbox.enable_git();

                    let mut runner = container.create_runner();
                    let node = container.create_action_node();
                    let mut context = ActionContext::default();

                    if is_cleanup {
                        context
                            .cleanup_targets
                            .insert(container.task.target.clone());
                    } else {
                        context.wait_targets.insert(container.task.target.clone());
                    }

                    let before = runner.run_with_panic(&context, &node).await.unwrap();

                    // The command fails on Windows when the file already exists
                    std::fs::remove_file(container.project.root.join("file.txt")).unwrap();

                    let result = runner.run_with_panic(&context, &node).await.unwrap();

                    assert_eq!(before.hash, result.hash);

                    for run in [&before, &result] {
                        assert!(
                            run.operations.iter().any(|op| op.meta.is_task_execution()
                                && op.status == ActionStatus::Passed)
                        );
                        assert!(
                            !run.operations
                                .iter()
                                .any(|op| op.meta.is_output_hydration())
                        );
                    }
                }
            }

            mod glob_outputs {
                use super::*;

                /// A unique identifier for the file on disk, to verify that an
                /// output was reused as-is instead of being deleted and recreated.
                pub(super) fn get_file_id(path: &std::path::Path) -> u64 {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::MetadataExt;

                        std::fs::metadata(path).unwrap().ino()
                    }

                    #[cfg(windows)]
                    {
                        let _ = path;
                        0
                    }
                }

                pub(super) fn assert_hydrated(result: &moon_task_runner::TaskRunResult) {
                    assert_eq!(result.operations.len(), 2);
                    assert!(result.operations[0].meta.is_hash_generation());
                    assert!(result.operations[1].meta.is_output_hydration());
                    assert_eq!(result.operations[0].status, ActionStatus::Passed);
                    assert_eq!(result.operations[1].status, ActionStatus::Cached);
                }

                pub(super) async fn run_reuses_existing_outputs(task_id: &str) {
                    let container = TaskRunnerContainer::new_os("runner", task_id).await;
                    container.sandbox.enable_git();

                    let mut runner = container.create_runner();

                    let node = container.create_action_node();
                    let context = ActionContext::default();
                    let file = container
                        .sandbox
                        .path()
                        .join(&container.project_id)
                        .join("file.txt");

                    let before = runner.run_with_panic(&context, &node).await.unwrap();

                    assert_eq!(before.operations.len(), 4);
                    assert!(file.exists());
                    assert!(!runner.cache.data.output_globs_hash.is_empty());

                    container.flush_storage().await;

                    let file_id = get_file_id(&file);
                    let last_run = std::fs::read_to_string(&runner.cache.path).unwrap();
                    let last_run_time = runner.cache.data.last_run_time;

                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;

                    // Hash matches and all files still exist, so nothing is hydrated
                    let result = runner.run_with_panic(&context, &node).await.unwrap();

                    assert_eq!(before.hash, result.hash);
                    assert_hydrated(&result);
                    assert_eq!(get_file_id(&file), file_id);

                    // Nothing changed, so the last run isn't written again, and
                    // the cache lifetime still starts from when it was created
                    assert_eq!(runner.cache.data.last_run_time, last_run_time);
                    assert_eq!(
                        std::fs::read_to_string(&runner.cache.path).unwrap(),
                        last_run
                    );

                    let result = runner.run_with_panic(&context, &node).await.unwrap();

                    assert_eq!(before.hash, result.hash);
                    assert_hydrated(&result);
                    assert_eq!(get_file_id(&file), file_id);
                }

                pub(super) async fn run_restores_missing_outputs(task_id: &str) {
                    let container = TaskRunnerContainer::new_os("runner", task_id).await;
                    container.sandbox.enable_git();

                    let mut runner = container.create_runner();

                    let node = container.create_action_node();
                    let context = ActionContext::default();
                    let file = container
                        .sandbox
                        .path()
                        .join(&container.project_id)
                        .join("file.txt");

                    let before = runner.run_with_panic(&context, &node).await.unwrap();

                    assert_eq!(before.operations.len(), 4);

                    container.flush_storage().await;

                    // Hash matches but a file is missing, so it must be hydrated
                    std::fs::remove_file(&file).unwrap();

                    let result = runner.run_with_panic(&context, &node).await.unwrap();

                    assert_eq!(before.hash, result.hash);
                    assert_hydrated(&result);
                    assert!(file.exists());

                    let file_id = get_file_id(&file);

                    // Then reused as-is on the next run
                    let result = runner.run_with_panic(&context, &node).await.unwrap();

                    assert_eq!(before.hash, result.hash);
                    assert_hydrated(&result);
                    assert_eq!(get_file_id(&file), file_id);
                }

                #[tokio::test(flavor = "multi_thread")]
                async fn running_again_reuses_existing_outputs() {
                    run_reuses_existing_outputs("create-file-glob").await;
                }

                #[tokio::test(flavor = "multi_thread")]
                async fn running_again_restores_missing_outputs() {
                    run_restores_missing_outputs("create-file-glob").await;
                }
            }

            // Optional files are not required to exist, but one that existed in the
            // previous run and has since been removed must still be restored
            mod optional_file_outputs {
                use super::glob_outputs::*;

                #[tokio::test(flavor = "multi_thread")]
                async fn running_again_reuses_existing_outputs() {
                    run_reuses_existing_outputs("create-file-optional").await;
                }

                #[tokio::test(flavor = "multi_thread")]
                async fn running_again_restores_missing_outputs() {
                    run_restores_missing_outputs("create-file-optional").await;
                }
            }

            // The task never ran for the new inputs, so the outputs on disk are
            // from the previous inputs, and must not be reused for the new hash
            mod not_ran_for_hash {
                use super::*;

                fn create_container_input(container: &TaskRunnerContainer, content: &str) {
                    container
                        .sandbox
                        .create_file(format!("{}/input.txt", container.project_id), content);
                }

                fn assert_executed(result: &moon_task_runner::TaskRunResult) {
                    assert_eq!(
                        result
                            .operations
                            .get_last_execution()
                            .map(|operation| operation.status),
                        Some(ActionStatus::Passed),
                        "expected the command to run, not be hydrated"
                    );
                }

                fn read_container_output(container: &TaskRunnerContainer) -> String {
                    std::fs::read_to_string(
                        container
                            .sandbox
                            .path()
                            .join(&container.project_id)
                            .join("output.txt"),
                    )
                    .unwrap()
                }

                #[tokio::test(flavor = "multi_thread")]
                async fn saves_state_when_the_same_runner_executes_after_reusing_outputs() {
                    let container = TaskRunnerContainer::new_os("runner", "copy-input").await;
                    container.sandbox.enable_git();

                    let node = container.create_action_node();
                    let context = ActionContext::default();
                    let mut runner = container.create_runner();

                    create_container_input(&container, "before");

                    runner.run_with_panic(&context, &node).await.unwrap();
                    container.flush_storage().await;

                    // Reuses the outputs, so the state isn't written
                    runner.run_with_panic(&context, &node).await.unwrap();
                    assert!(runner.state.reused_previous_outputs);

                    create_container_input(&container, "after");

                    let result = runner.run_with_panic(&context, &node).await.unwrap();

                    assert_executed(&result);
                    assert_eq!(read_container_output(&container), "after");

                    // A new runner loads the state from the file
                    assert_eq!(
                        container.create_runner().cache.data.hash,
                        result.hash.unwrap().to_string()
                    );
                }

                #[tokio::test(flavor = "multi_thread")]
                async fn recovers_from_a_truncated_state_file() {
                    let container = TaskRunnerContainer::new_os("runner", "copy-input").await;
                    container.sandbox.enable_git();

                    let node = container.create_action_node();

                    create_container_input(&container, "before");

                    container
                        .create_runner()
                        .run_with_panic(&ActionContext::default(), &node)
                        .await
                        .unwrap();

                    let state_path = container
                        .sandbox
                        .path()
                        .join(".moon/cache/states")
                        .join(container.project_id.clone())
                        .join("copy-input/lastRun.json");

                    assert!(state_path.exists());

                    // moon was killed while writing the file
                    std::fs::write(&state_path, "").unwrap();

                    container
                        .create_runner()
                        .run_with_panic(&ActionContext::default(), &node)
                        .await
                        .unwrap();

                    assert_eq!(read_container_output(&container), "before");
                    assert!(!std::fs::read_to_string(&state_path).unwrap().is_empty());
                }

                #[tokio::test(flavor = "multi_thread")]
                async fn doesnt_reuse_previous_outputs_after_being_stopped() {
                    let container = TaskRunnerContainer::new_os("runner", "copy-input").await;
                    container.sandbox.enable_git();

                    let node = container.create_action_node();

                    create_container_input(&container, "before");

                    container
                        .create_runner()
                        .run_with_panic(&ActionContext::default(), &node)
                        .await
                        .unwrap();

                    assert_eq!(read_container_output(&container), "before");

                    // Another task failed while this task was checking the cache
                    create_container_input(&container, "after");

                    let context = ActionContext::default();
                    context.abort_token.cancel();

                    let mut runner = container.create_runner();
                    let result = runner.run_with_panic(&context, &node).await.unwrap();

                    assert_eq!(
                        result.operations.get_last_execution().unwrap().status,
                        ActionStatus::Skipped
                    );

                    // Then ran again on its own
                    let result = container
                        .create_runner()
                        .run_with_panic(&ActionContext::default(), &node)
                        .await
                        .unwrap();

                    assert_eq!(
                        runner.report.hash,
                        result.hash.as_ref().map(|h| h.to_string())
                    );
                    assert_executed(&result);
                    assert_eq!(read_container_output(&container), "after");
                }

                #[tokio::test(flavor = "multi_thread")]
                async fn doesnt_reuse_previous_outputs_after_a_requirement_fails() {
                    let container = TaskRunnerContainer::new_os("runner", "copy-input").await;
                    container.sandbox.enable_git();

                    let node = container.create_action_node();

                    create_container_input(&container, "before");

                    container
                        .create_runner()
                        .run_with_panic(&ActionContext::default(), &node)
                        .await
                        .unwrap();

                    assert_eq!(read_container_output(&container), "before");

                    // Requirements are not hashed, so the hash is the same with or without
                    create_container_input(&container, "after");

                    let mut task = container.task.as_ref().to_owned();
                    task.checks
                        .push(TaskCheck::Requirement(TaskCheckRequirementConfig {
                            script: "exit 1".into(),
                        }));
                    let task = std::sync::Arc::new(task);

                    let mut runner = TaskRunner::new(
                        &container.app_context,
                        &container.layout_graph,
                        &container.project,
                        &task,
                        None,
                    )
                    .unwrap();
                    let result = runner.run(&ActionContext::default(), &node).await.unwrap();

                    assert!(result.error.is_some());

                    // Then ran again once the requirement is met
                    let result = container
                        .create_runner()
                        .run_with_panic(&ActionContext::default(), &node)
                        .await
                        .unwrap();

                    assert_eq!(
                        runner.report.hash,
                        result.hash.as_ref().map(|h| h.to_string())
                    );
                    assert_executed(&result);
                    assert_eq!(read_container_output(&container), "after");
                }

                #[tokio::test(flavor = "multi_thread")]
                async fn doesnt_reuse_forced_outputs_for_the_previous_hash() {
                    let container = TaskRunnerContainer::new_os("runner", "copy-input").await;
                    container.sandbox.enable_git();

                    let node = container.create_action_node();

                    create_container_input(&container, "before");

                    container
                        .create_runner()
                        .run_with_panic(&ActionContext::default(), &node)
                        .await
                        .unwrap();

                    // Forced with new inputs, so the outputs are for the new hash
                    create_container_input(&container, "after");

                    container
                        .app_context
                        .cache_engine
                        .force_mode(CacheMode::Write);

                    container
                        .create_runner()
                        .run_with_panic(&ActionContext::default(), &node)
                        .await
                        .unwrap();

                    GlobalEnvBag::instance().remove("MOON_CACHE");

                    assert_eq!(read_container_output(&container), "after");

                    // Then reverted to the previous inputs
                    create_container_input(&container, "before");

                    container
                        .create_runner()
                        .run_with_panic(&ActionContext::default(), &node)
                        .await
                        .unwrap();

                    assert_eq!(read_container_output(&container), "before");
                }
            }

            #[tokio::test(flavor = "multi_thread")]
            #[should_panic(expected = "defines outputs but after being ran")]
            async fn errors_if_outputs_missing() {
                let container = TaskRunnerContainer::new_os("runner", "missing-output").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                runner.run_with_panic(&context, &node).await.unwrap();
            }

            #[tokio::test(flavor = "multi_thread")]
            #[should_panic(expected = "defines outputs but after being ran")]
            async fn errors_if_outputs_missing_via_glob() {
                let container = TaskRunnerContainer::new_os("runner", "missing-output-glob").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                runner.run_with_panic(&context, &node).await.unwrap();
            }
        }

        mod expect_failure {
            use super::*;

            async fn run(task_id: &str) -> (TaskRunnerContainer, moon_task_runner::TaskRunResult) {
                let container = TaskRunnerContainer::new_os("runner", task_id).await;
                container.sandbox.enable_git();

                let result = container
                    .create_runner()
                    .run(&ActionContext::default(), &container.create_action_node())
                    .await
                    .unwrap();

                (container, result)
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn passes_when_failed() {
                let (_container, result) = run("expect-failure").await;

                assert!(result.error.is_none());
                assert!(result.hash.is_some());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn errors_when_passed() {
                let (_container, result) = run("expect-failure-passes").await;

                let error = result.error.unwrap().to_string();

                assert!(
                    error.contains("was expected to fail, but it passed"),
                    "unexpected error: {error}"
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn errors_with_reason_when_command_not_found() {
                let (_container, result) = run("expect-failure-not-found").await;

                let error = result.error.unwrap().to_string();

                assert!(
                    error.contains("exited with code 127 (command not found)"),
                    "unexpected error: {error}"
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn running_again_reexecutes_task() {
                let container = TaskRunnerContainer::new_os("runner", "expect-failure").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                for _ in 0..2 {
                    let result = runner.run_with_panic(&context, &node).await.unwrap();

                    // hash + exec
                    assert_eq!(result.operations.len(), 2);
                    assert!(result.operations[1].meta.is_task_execution());
                    assert_eq!(result.operations[1].status, ActionStatus::Passed);
                }
            }
        }

        mod without_cache {
            use super::*;

            #[tokio::test(flavor = "multi_thread")]
            async fn creates_cache_state_file() {
                let container = TaskRunnerContainer::new_os("runner", "without-cache").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                runner.run_with_panic(&context, &node).await.unwrap();

                assert!(
                    container
                        .sandbox
                        .path()
                        .join(".moon/cache/states")
                        .join(container.project_id)
                        .join("without-cache/lastRun.json")
                        .exists()
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn does_generate_a_hash() {
                let container = TaskRunnerContainer::new_os("runner", "without-cache").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                let result = runner.run_with_panic(&context, &node).await.unwrap();

                assert!(result.hash.is_some());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn running_again_reexecutes_task() {
                let container = TaskRunnerContainer::new_os("runner", "without-cache").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                let result = runner.run_with_panic(&context, &node).await.unwrap();

                // hash + exec
                assert_eq!(result.operations.len(), 2);
                assert!(result.operations[1].meta.is_task_execution());
                assert_eq!(result.operations[1].status, ActionStatus::Passed);

                let result = runner.run_with_panic(&context, &node).await.unwrap();

                // hash + exec
                assert_eq!(result.operations.len(), 2);
                assert!(result.operations[1].meta.is_task_execution());
                assert_eq!(result.operations[1].status, ActionStatus::Passed);
            }
        }
    }

    mod is_cached {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_none_by_default() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut runner = container.create_runner();

            assert!(runner.is_cached("hash123").await.unwrap().is_none());
        }

        // The hash is set once the task has ran or been hydrated
        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_set_the_hash_to_cache() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut runner = container.create_runner();

            runner.is_cached("hash123").await.unwrap();

            assert_eq!(runner.cache.data.hash, "");
        }

        mod previous_output {
            use super::*;

            #[tokio::test(flavor = "multi_thread")]
            async fn returns_if_hashes_match() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut runner = container.create_runner();

                runner.cache.data.exit_code = 0;
                runner.cache.data.hash = "hash123".into();

                assert!(matches!(
                    runner.is_cached("hash123").await.unwrap(),
                    Some(HydrateFrom::PreviousOutput)
                ));
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_hashes_dont_match() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut runner = container.create_runner();

                runner.cache.data.exit_code = 0;
                runner.cache.data.hash = "otherhash456".into();

                assert!(runner.is_cached("hash123").await.unwrap().is_none());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_codes_dont_match() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut runner = container.create_runner();

                runner.cache.data.exit_code = 2;
                runner.cache.data.hash = "hash123".into();

                assert!(runner.is_cached("hash123").await.unwrap().is_none());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_outputs_dont_exist() {
                let container = TaskRunnerContainer::new("runner", "outputs").await;
                let mut runner = container.create_runner();

                runner.cache.data.exit_code = 0;
                runner.cache.data.hash = "hash123".into();

                assert!(runner.is_cached("hash123").await.unwrap().is_none());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn returns_if_outputs_do_exist() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut runner = container.create_runner();

                runner.cache.data.exit_code = 0;
                runner.cache.data.hash = "hash123".into();
                container.sandbox.create_file("project/file.txt", "");

                assert!(matches!(
                    runner.is_cached("hash123").await.unwrap(),
                    Some(HydrateFrom::PreviousOutput)
                ));
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_glob_outputs_have_no_previous_hash() {
                let container = TaskRunnerContainer::new("runner", "glob-outputs").await;
                let mut runner = container.create_runner();

                runner.cache.data.exit_code = 0;
                runner.cache.data.hash = "hash123".into();
                container.sandbox.create_file("project/file.txt", "");

                assert!(runner.is_cached("hash123").await.unwrap().is_none());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn returns_if_glob_outputs_match_previous_hash() {
                let container = TaskRunnerContainer::new("runner", "glob-outputs").await;
                let mut runner = container.create_runner();

                container.sandbox.create_file("project/file.txt", "");

                runner.cache.data.exit_code = 0;
                runner.cache.data.hash = "hash123".into();
                runner.cache.data.output_globs_hash = container
                    .create_archiver()
                    .hash_output_globs()
                    .unwrap()
                    .unwrap();

                assert!(matches!(
                    runner.is_cached("hash123").await.unwrap(),
                    Some(HydrateFrom::PreviousOutput)
                ));
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_glob_outputs_dont_match_previous_hash() {
                let container = TaskRunnerContainer::new("runner", "glob-outputs").await;
                let mut runner = container.create_runner();

                container.sandbox.create_file("project/file.txt", "");

                runner.cache.data.exit_code = 0;
                runner.cache.data.hash = "hash123".into();
                runner.cache.data.output_globs_hash = container
                    .create_archiver()
                    .hash_output_globs()
                    .unwrap()
                    .unwrap();

                std::fs::remove_file(container.sandbox.path().join("project/file.txt")).unwrap();

                assert!(runner.is_cached("hash123").await.unwrap().is_none());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_optional_outputs_have_no_previous_hash() {
                let container = TaskRunnerContainer::new("runner", "optional-outputs").await;
                let mut runner = container.create_runner();

                runner.cache.data.exit_code = 0;
                runner.cache.data.hash = "hash123".into();
                container.sandbox.create_file("project/file.txt", "");

                assert!(runner.is_cached("hash123").await.unwrap().is_none());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn returns_if_optional_outputs_match_previous_hash() {
                let container = TaskRunnerContainer::new("runner", "optional-outputs").await;
                let mut runner = container.create_runner();

                container.sandbox.create_file("project/file.txt", "");

                runner.cache.data.exit_code = 0;
                runner.cache.data.hash = "hash123".into();
                runner.cache.data.output_globs_hash = container
                    .create_archiver()
                    .hash_output_globs()
                    .unwrap()
                    .unwrap();

                assert!(matches!(
                    runner.is_cached("hash123").await.unwrap(),
                    Some(HydrateFrom::PreviousOutput)
                ));
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn returns_if_optional_outputs_were_never_created() {
                let container = TaskRunnerContainer::new("runner", "optional-outputs").await;
                let mut runner = container.create_runner();

                runner.cache.data.exit_code = 0;
                runner.cache.data.hash = "hash123".into();
                runner.cache.data.output_globs_hash = container
                    .create_archiver()
                    .hash_output_globs()
                    .unwrap()
                    .unwrap();

                assert!(matches!(
                    runner.is_cached("hash123").await.unwrap(),
                    Some(HydrateFrom::PreviousOutput)
                ));
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_optional_outputs_were_removed() {
                let container = TaskRunnerContainer::new("runner", "optional-outputs").await;
                let mut runner = container.create_runner();

                container.sandbox.create_file("project/file.txt", "");

                runner.cache.data.exit_code = 0;
                runner.cache.data.hash = "hash123".into();
                runner.cache.data.output_globs_hash = container
                    .create_archiver()
                    .hash_output_globs()
                    .unwrap()
                    .unwrap();

                std::fs::remove_file(container.sandbox.path().join("project/file.txt")).unwrap();

                assert!(runner.is_cached("hash123").await.unwrap().is_none());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_a_failed_hydration_replaced_outputs() {
                let container = TaskRunnerContainer::new("runner", "dir-outputs").await;
                let mut runner = container.create_runner();

                // Outputs from the previous run
                container
                    .sandbox
                    .create_file("project/dist/file.txt", "previous");

                runner.cache.data.exit_code = 0;
                runner.cache.data.hash = "previous".into();

                // Outputs for the next run, that fail to unpack after one is written
                runner.state.digest = Digest::from_bytes(b"hash123").unwrap();

                let digest = container.seed_blob(b"next").await;

                container
                    .seed_manifest(
                        &runner.state.digest,
                        TaskManifest {
                            files: vec![TaskManifestFile {
                                digest: Some(digest),
                                path: "project/dist/file.txt".into(),
                                ..Default::default()
                            }],
                            symlinks: vec![TaskManifestSymlink {
                                path: "project/dist/link".into(),
                                target: "../outside".into(),
                                ..Default::default()
                            }],
                            ..Default::default()
                        },
                    )
                    .await;

                assert!(runner.hydrate("hash123").await.is_err());
                assert_eq!(
                    std::fs::read_to_string(container.sandbox.path().join("project/dist/file.txt"))
                        .unwrap(),
                    "next"
                );

                // The outputs are no longer from the previous run, so must not be reused
                runner.state.digest = Digest::from_bytes(b"previous").unwrap();

                assert!(runner.is_cached("previous").await.unwrap().is_none());
            }
        }

        mod local_cache {
            use super::*;

            #[tokio::test(flavor = "multi_thread")]
            async fn returns_if_action_result_in_ac() {
                let container = TaskRunnerContainer::new("runner", "outputs").await;
                let mut runner = container.create_runner();

                runner.state.digest = Digest::from_bytes(b"hash123").unwrap();

                container
                    .seed_manifest(&runner.state.digest, TaskManifest::default())
                    .await;

                assert!(matches!(
                    runner.is_cached("hash123").await.unwrap(),
                    Some(HydrateFrom::Storage(_))
                ));
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_manifest_doesnt_exist() {
                let container = TaskRunnerContainer::new("runner", "outputs").await;
                let mut runner = container.create_runner();

                runner.state.digest = Digest::from_bytes(b"hash123").unwrap();

                assert!(runner.is_cached("hash123").await.unwrap().is_none());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_cache_disabled() {
                let container = TaskRunnerContainer::new("runner", "outputs").await;
                let mut runner = container.create_runner();

                runner.state.digest = Digest::from_bytes(b"hash123").unwrap();

                container
                    .seed_manifest(&runner.state.digest, TaskManifest::default())
                    .await;

                container
                    .app_context
                    .cache_engine
                    .force_mode(CacheMode::Off);

                assert!(runner.is_cached("hash123").await.unwrap().is_none());

                GlobalEnvBag::instance().remove("MOON_CACHE");
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_cache_is_writeonly() {
                let container = TaskRunnerContainer::new("runner", "outputs").await;
                let mut runner = container.create_runner();

                runner.state.digest = Digest::from_bytes(b"hash123").unwrap();

                container
                    .seed_manifest(&runner.state.digest, TaskManifest::default())
                    .await;

                container
                    .app_context
                    .cache_engine
                    .force_mode(CacheMode::Write);

                assert!(runner.is_cached("hash123").await.unwrap().is_none());

                GlobalEnvBag::instance().remove("MOON_CACHE");
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_cache_isnt_readable() {
                let container = TaskRunnerContainer::new("runner", "outputs").await;
                let mut runner = container.create_runner();

                runner.state.local_cache_readable = false;
                runner.state.digest = Digest::from_bytes(b"hash123").unwrap();

                container
                    .seed_manifest(&runner.state.digest, TaskManifest::default())
                    .await;

                assert!(runner.is_cached("hash123").await.unwrap().is_none());
            }
        }

        // Failed runs are never archived, so a failure of the previous run must
        // not prevent hydrating an archive of a run that passed
        // https://github.com/titon/moon/issues/2818 (dbr6wr)
        mod previous_run_failed {
            use super::*;

            #[tokio::test(flavor = "multi_thread")]
            async fn hydrates_action_result_of_the_same_hash() {
                let container = TaskRunnerContainer::new("runner", "outputs").await;
                let mut runner = container.create_runner();

                runner.cache.data.exit_code = 1;
                runner.cache.data.hash = "hash123".into();
                runner.state.digest = Digest::from_bytes(b"hash123").unwrap();

                container
                    .seed_manifest(&runner.state.digest, TaskManifest::default())
                    .await;

                assert!(matches!(
                    runner.is_cached("hash123").await.unwrap(),
                    Some(HydrateFrom::Storage(_))
                ));
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn hydrates_action_result_of_another_hash() {
                let container = TaskRunnerContainer::new("runner", "outputs").await;
                let mut runner = container.create_runner();

                runner.cache.data.exit_code = 1;
                runner.cache.data.hash = "otherhash456".into();
                runner.state.digest = Digest::from_bytes(b"hash123").unwrap();

                container
                    .seed_manifest(&runner.state.digest, TaskManifest::default())
                    .await;

                assert!(matches!(
                    runner.is_cached("hash123").await.unwrap(),
                    Some(HydrateFrom::Storage(_))
                ));
            }

            // A read-only cache never saves the last run, so it would never recover
            #[tokio::test(flavor = "multi_thread")]
            async fn hydrates_action_result_when_cache_is_readonly() {
                let container = TaskRunnerContainer::new("runner", "outputs").await;
                let mut runner = container.create_runner();

                runner.cache.data.exit_code = 1;
                runner.cache.data.hash = "hash123".into();
                runner.state.digest = Digest::from_bytes(b"hash123").unwrap();

                container
                    .seed_manifest(&runner.state.digest, TaskManifest::default())
                    .await;

                container
                    .app_context
                    .cache_engine
                    .force_mode(CacheMode::Read);

                assert!(matches!(
                    runner.is_cached("hash123").await.unwrap(),
                    Some(HydrateFrom::Storage(_))
                ));

                GlobalEnvBag::instance().remove("MOON_CACHE");
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn doesnt_reuse_previous_outputs() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut runner = container.create_runner();

                runner.cache.data.exit_code = 1;
                runner.cache.data.hash = "hash123".into();
                container.sandbox.create_file("project/file.txt", "");

                assert!(runner.is_cached("hash123").await.unwrap().is_none());
            }
        }

        mod lifetime {
            use super::*;
            use std::time::{Duration, SystemTime};

            #[tokio::test(flavor = "multi_thread")]
            async fn returns_if_no_previous_run_time() {
                let container = TaskRunnerContainer::new("runner", "cache-lifetime").await;
                let mut runner = container.create_runner();

                runner.cache.data.exit_code = 0;
                runner.cache.data.hash = "hash123".into();
                runner.cache.data.last_run_time = 0;

                assert!(matches!(
                    runner.is_cached("hash123").await.unwrap(),
                    Some(HydrateFrom::PreviousOutput)
                ));
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn returns_if_within_the_ttl() {
                let container = TaskRunnerContainer::new("runner", "cache-lifetime").await;
                let mut runner = container.create_runner();

                runner.cache.data.exit_code = 0;
                runner.cache.data.hash = "hash123".into();
                runner.cache.data.last_run_time = now_millis();

                assert!(matches!(
                    runner.is_cached("hash123").await.unwrap(),
                    Some(HydrateFrom::PreviousOutput)
                ));
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn misses_if_passed_the_ttl() {
                let container = TaskRunnerContainer::new("runner", "cache-lifetime").await;
                let mut runner = container.create_runner();

                runner.cache.data.exit_code = 0;
                runner.cache.data.hash = "hash123".into();
                runner.cache.data.last_run_time = now_millis();

                assert!(matches!(
                    runner.is_cached("hash123").await.unwrap(),
                    Some(HydrateFrom::PreviousOutput)
                ));

                tokio::time::sleep(Duration::from_secs(1)).await;

                assert!(matches!(
                    runner.is_cached("hash123").await.unwrap(),
                    Some(HydrateFrom::PreviousOutput)
                ));

                tokio::time::sleep(Duration::from_secs(1)).await;

                // lifetime is 2 seconds
                assert!(runner.is_cached("hash123").await.unwrap().is_none());
            }

            // The last run is recent, but for another hash, or it failed, so only
            // the age of the stored manifest itself says whether it's stale
            async fn is_stored_manifest_cached(stored_at: Option<SystemTime>) -> bool {
                let container = TaskRunnerContainer::new("runner", "cache-lifetime").await;
                let mut runner = container.create_runner();

                runner.cache.data.exit_code = 1;
                runner.cache.data.hash = "hash123".into();
                runner.cache.data.last_run_time = now_millis();
                runner.state.digest = Digest::from_bytes(b"hash123").unwrap();

                container
                    .seed_manifest(
                        &runner.state.digest,
                        TaskManifest {
                            upload_completed_at: stored_at,
                            ..TaskManifest::default()
                        },
                    )
                    .await;

                matches!(
                    runner.is_cached("hash123").await.unwrap(),
                    Some(HydrateFrom::Storage(_))
                )
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn returns_a_stored_manifest_within_the_ttl() {
                assert!(is_stored_manifest_cached(Some(SystemTime::now())).await);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn misses_a_stored_manifest_passed_the_ttl() {
                // lifetime is 2 seconds
                assert!(
                    !is_stored_manifest_cached(Some(SystemTime::now() - Duration::from_secs(10)))
                        .await
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn returns_a_stored_manifest_without_a_time() {
                assert!(is_stored_manifest_cached(None).await);
            }
        }
    }

    mod is_dependencies_complete {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_true_if_no_deps() {
            let container = TaskRunnerContainer::new("runner", "no-deps").await;
            let runner = container.create_runner();
            let context = ActionContext::default();

            assert!(runner.is_dependencies_complete(&context).unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_false_if_dep_failed() {
            let container = TaskRunnerContainer::new("runner", "has-deps").await;
            let runner = container.create_runner();
            let context = ActionContext::default();

            context
                .target_states
                .insert_sync(Target::new("project", "dep").unwrap(), TargetState::Failed)
                .unwrap();

            assert!(!runner.is_dependencies_complete(&context).unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_false_if_dep_skipped() {
            let container = TaskRunnerContainer::new("runner", "has-deps").await;
            let runner = container.create_runner();
            let context = ActionContext::default();

            context
                .target_states
                .insert_sync(Target::new("project", "dep").unwrap(), TargetState::Skipped)
                .unwrap();

            assert!(!runner.is_dependencies_complete(&context).unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_true_if_dep_passed() {
            let container = TaskRunnerContainer::new("runner", "no-deps").await;
            let runner = container.create_runner();
            let context = ActionContext::default();

            context
                .target_states
                .insert_sync(
                    Target::new("project", "dep").unwrap(),
                    TargetState::Passed("hash123".into()),
                )
                .unwrap();

            assert!(runner.is_dependencies_complete(&context).unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_true_if_dep_skipped_conditional() {
            let container = TaskRunnerContainer::new("runner", "has-deps").await;
            let runner = container.create_runner();
            let context = ActionContext::default();

            context
                .target_states
                .insert_sync(
                    Target::new("project", "dep").unwrap(),
                    TargetState::SkippedConditional("hash123".into()),
                )
                .unwrap();

            assert!(runner.is_dependencies_complete(&context).unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        #[should_panic(expected = "Encountered a missing hash for task project:dep")]
        async fn errors_if_dep_not_ran() {
            let container = TaskRunnerContainer::new("runner", "has-deps").await;
            let runner = container.create_runner();
            let context = ActionContext::default();

            runner.is_dependencies_complete(&context).unwrap();
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_true_if_dep_is_ignored_for_target() {
            let container = TaskRunnerContainer::new("runner", "has-deps").await;
            let runner = container.create_runner();
            let mut context = ActionContext::default();

            context.ignored_dependencies.insert(
                runner.task.target.clone(),
                FxHashSet::from_iter([Target::new("project", "dep").unwrap()]),
            );

            assert!(runner.is_dependencies_complete(&context).unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        #[should_panic(expected = "Encountered a missing hash for task project:dep")]
        async fn errors_if_dep_is_ignored_for_another_target() {
            let container = TaskRunnerContainer::new("runner", "has-deps").await;
            let runner = container.create_runner();
            let mut context = ActionContext::default();

            context.ignored_dependencies.insert(
                Target::new("project", "other").unwrap(),
                FxHashSet::from_iter([Target::new("project", "dep").unwrap()]),
            );

            runner.is_dependencies_complete(&context).unwrap();
        }

        mod cleanup_deps {
            use super::*;

            // Cleanup dependencies run after the task, so they haven't ran yet
            #[tokio::test(flavor = "multi_thread")]
            async fn returns_true_if_dep_not_ran() {
                let container = TaskRunnerContainer::new("runner", "has-cleanup-dep").await;
                let runner = container.create_runner();
                let context = ActionContext::default();

                assert!(runner.is_dependencies_complete(&context).unwrap());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn returns_true_if_dep_failed() {
                let container = TaskRunnerContainer::new("runner", "has-cleanup-dep").await;
                let runner = container.create_runner();
                let context = ActionContext::default();

                context
                    .target_states
                    .insert_sync(Target::new("project", "dep").unwrap(), TargetState::Failed)
                    .unwrap();

                assert!(runner.is_dependencies_complete(&context).unwrap());
            }
        }

        mod wait_deps {
            use super::*;

            // Wait dependencies only need to have started, so may still be running
            #[tokio::test(flavor = "multi_thread")]
            async fn returns_true_if_dep_still_running() {
                let container = TaskRunnerContainer::new("runner", "has-wait-dep").await;
                let runner = container.create_runner();
                let context = ActionContext::default();

                assert!(runner.is_dependencies_complete(&context).unwrap());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn returns_true_if_dep_passed() {
                let container = TaskRunnerContainer::new("runner", "has-wait-dep").await;
                let runner = container.create_runner();
                let context = ActionContext::default();

                context
                    .target_states
                    .insert_sync(
                        Target::new("project", "dep").unwrap(),
                        TargetState::Passed("hash123".into()),
                    )
                    .unwrap();

                assert!(runner.is_dependencies_complete(&context).unwrap());
            }

            // Persistent dependencies are passthrough once they're dispatched
            #[tokio::test(flavor = "multi_thread")]
            async fn returns_true_if_dep_passthrough() {
                let container = TaskRunnerContainer::new("runner", "has-wait-dep").await;
                let runner = container.create_runner();
                let context = ActionContext::default();

                context
                    .target_states
                    .insert_sync(
                        Target::new("project", "dep").unwrap(),
                        TargetState::Passthrough,
                    )
                    .unwrap();

                assert!(runner.is_dependencies_complete(&context).unwrap());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn returns_false_if_dep_failed() {
                let container = TaskRunnerContainer::new("runner", "has-wait-dep").await;
                let runner = container.create_runner();
                let context = ActionContext::default();

                context
                    .target_states
                    .insert_sync(Target::new("project", "dep").unwrap(), TargetState::Failed)
                    .unwrap();

                assert!(!runner.is_dependencies_complete(&context).unwrap());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn returns_false_if_dep_skipped() {
                let container = TaskRunnerContainer::new("runner", "has-wait-dep").await;
                let runner = container.create_runner();
                let context = ActionContext::default();

                context
                    .target_states
                    .insert_sync(Target::new("project", "dep").unwrap(), TargetState::Skipped)
                    .unwrap();

                assert!(!runner.is_dependencies_complete(&context).unwrap());
            }
        }
    }

    mod generate_hash {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn generates_a_hash() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            container.sandbox.enable_git();

            let mut runner = container.create_runner();
            let context = ActionContext::default();
            let node = container.create_action_node();

            let hash = runner.hash(&context, &node).await.unwrap();

            // 64 bytes
            assert_eq!(hash.len(), 64);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn generates_a_different_hash_via_passthrough_args() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            container.sandbox.enable_git();

            let mut runner = container.create_runner();
            let mut context = ActionContext::default();
            let node = container.create_action_node();

            let before_hash = runner.hash(&context, &node).await.unwrap();

            context
                .primary_targets
                .insert(Target::new("project", "base").unwrap());
            context.passthrough_args.push("--extra".into());

            let after_hash = runner.hash(&context, &node).await.unwrap();

            assert_ne!(before_hash, after_hash);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn generates_a_different_hash_when_passthrough_args_are_reordered() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            container.sandbox.enable_git();

            let mut runner = container.create_runner();
            let mut context = ActionContext::default();
            let node = container.create_action_node();

            context
                .primary_targets
                .insert(Target::new("project", "base").unwrap());
            context.passthrough_args = vec!["a".into(), "b".into()];

            let before_hash = runner.hash(&context, &node).await.unwrap();

            context.passthrough_args.reverse();

            let after_hash = runner.hash(&context, &node).await.unwrap();

            assert_ne!(before_hash, after_hash);
        }

        // The command receives the args of a dependency config before the
        // passthrough args, so `a` + `b` runs `a b`, while `b a` runs `b a`
        #[tokio::test(flavor = "multi_thread")]
        async fn hashes_dep_args_before_passthrough_args() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            container.sandbox.enable_git();

            let mut runner = container.create_runner();
            let mut context = ActionContext::default();
            let target = Target::new("project", "base").unwrap();

            let create_node = |args: &[&str]| {
                let mut node = RunTaskNode::new(target.clone());
                node.args = args.iter().map(|arg| arg.to_string()).collect();
                ActionNode::run_task(node)
            };

            context.primary_targets.insert(target.clone());
            context.passthrough_args = vec!["b".into()];

            let a_then_b = runner.hash(&context, &create_node(&["a"])).await.unwrap();

            context.passthrough_args.clear();

            let b_then_a = runner
                .hash(&context, &create_node(&["b", "a"]))
                .await
                .unwrap();
            let a_then_b_from_dep = runner
                .hash(&context, &create_node(&["a", "b"]))
                .await
                .unwrap();

            assert_ne!(a_then_b, b_then_a);
            assert_eq!(a_then_b, a_then_b_from_dep);
        }

        // Dependencies that don't complete before the task (cleanup and wait)
        // may or may not have a state when hashing, so they're not hashed,
        // otherwise the hash (and cache hits) would be nondeterministic
        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_hash_cleanup_dep_state() {
            let container = TaskRunnerContainer::new("runner", "has-cleanup-dep").await;
            container.sandbox.enable_git();

            let mut runner = container.create_runner();
            let context = ActionContext::default();
            let node = container.create_action_node();

            let before_hash = runner.hash(&context, &node).await.unwrap();

            context
                .target_states
                .insert_sync(
                    Target::new("project", "dep").unwrap(),
                    TargetState::Passed("hash123".into()),
                )
                .unwrap();

            let after_hash = runner.hash(&context, &node).await.unwrap();

            assert_eq!(before_hash, after_hash);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_hash_wait_dep_state() {
            let container = TaskRunnerContainer::new("runner", "has-wait-dep").await;
            container.sandbox.enable_git();

            let mut runner = container.create_runner();
            let context = ActionContext::default();
            let node = container.create_action_node();

            let before_hash = runner.hash(&context, &node).await.unwrap();

            context
                .target_states
                .insert_sync(
                    Target::new("project", "dep").unwrap(),
                    TargetState::Passed("hash123".into()),
                )
                .unwrap();

            let after_hash = runner.hash(&context, &node).await.unwrap();

            assert_eq!(before_hash, after_hash);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn creates_an_operation() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            container.sandbox.enable_git();

            let mut runner = container.create_runner();
            let context = ActionContext::default();
            let node = container.create_action_node();

            runner.hash(&context, &node).await.unwrap();

            let operation = runner.operations.last().unwrap();

            assert!(operation.meta.is_hash_generation());
            assert_eq!(operation.status, ActionStatus::Passed);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn creates_a_fingerprint_file() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            container.sandbox.enable_git();

            let mut runner = container.create_runner();
            let context = ActionContext::default();
            let node = container.create_action_node();

            let hash = runner.hash(&context, &node).await.unwrap();

            // The fingerprint is stored in the local objects store, which
            // shards objects by the first 2 chars of their hash.
            assert!(
                container
                    .sandbox
                    .path()
                    .join(".moon/cache/objects")
                    .join(&hash[0..2])
                    .join(&hash[2..])
                    .exists()
            );
        }
    }

    mod execute {
        use super::*;

        fn setup_exec_state(runner: &mut TaskRunner) {
            runner.report.hash = Some("hash123".into());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn executes_and_sets_success_state() {
            let container = TaskRunnerContainer::new_os("runner", "success").await;
            container.sandbox.enable_git();

            let mut runner = container.create_runner();
            let node = container.create_action_node();
            let context = ActionContext::default();

            setup_exec_state(&mut runner);

            runner.execute(&context, &node).await.unwrap();

            assert_eq!(
                runner.state.target.as_ref().unwrap(),
                &TargetState::Passed("hash123".into())
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn executes_and_sets_success_state_without_hash() {
            let container = TaskRunnerContainer::new_os("runner", "success").await;
            container.sandbox.enable_git();

            let mut runner = container.create_runner();
            let node = container.create_action_node();
            let context = ActionContext::default();

            runner.execute(&context, &node).await.unwrap();

            assert_eq!(
                runner.state.target.as_ref().unwrap(),
                &TargetState::Passthrough
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn executes_and_sets_failed_state() {
            let container = TaskRunnerContainer::new_os("runner", "failure").await;
            container.sandbox.enable_git();

            let mut runner = container.create_runner();
            let node = container.create_action_node();
            let context = ActionContext::default();

            setup_exec_state(&mut runner);

            // Swallow panic so we can check operations
            let _ = runner.execute(&context, &node).await;

            assert_eq!(runner.state.target.as_ref().unwrap(), &TargetState::Failed);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn executes_and_creates_operation_on_success() {
            let container = TaskRunnerContainer::new_os("runner", "success").await;
            container.sandbox.enable_git();

            let mut runner = container.create_runner();
            let node = container.create_action_node();
            let context = ActionContext::default();

            setup_exec_state(&mut runner);

            runner.execute(&context, &node).await.unwrap();

            let operation = runner.operations.last().unwrap();

            assert!(operation.meta.is_task_execution());
            assert_eq!(operation.status, ActionStatus::Passed);

            let output = operation.get_exec_output().unwrap();

            assert_eq!(output.exit_code, Some(0));
            assert_eq!(output.stdout.as_ref().unwrap().trim(), "test");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn executes_and_creates_operation_on_failure() {
            let container = TaskRunnerContainer::new_os("runner", "failure").await;
            container.sandbox.enable_git();

            let mut runner = container.create_runner();
            let node = container.create_action_node();
            let context = ActionContext::default();

            setup_exec_state(&mut runner);

            // Swallow panic so we can check operations
            let _ = runner.execute(&context, &node).await;

            let operation = runner.operations.last().unwrap();

            assert!(operation.meta.is_task_execution());
            assert_eq!(operation.status, ActionStatus::Failed);

            let output = operation.get_exec_output().unwrap();

            assert_eq!(output.exit_code, Some(1));
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn saves_stdlog_file_to_cache() {
            let container = TaskRunnerContainer::new_os("runner", "success").await;
            container.sandbox.enable_git();

            let mut runner = container.create_runner();
            let node = container.create_action_node();
            let context = ActionContext::default();

            setup_exec_state(&mut runner);

            runner.execute(&context, &node).await.unwrap();

            assert!(
                container
                    .sandbox
                    .path()
                    .join(".moon/cache/states")
                    .join(container.project_id)
                    .join("success/stdout.log")
                    .exists()
            );
        }

        mod lock {
            use super::*;

            fn semaphore(permits: u8) -> TaskOptionLock {
                TaskOptionLock::Semaphore {
                    name: "lock".into(),
                    permits,
                }
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn creates_operation_for_lock_acquire() {
                for (task_id, config) in [
                    (
                        "with-lock-file",
                        TaskOptionLock::File {
                            name: "lock".into(),
                        },
                    ),
                    (
                        "with-lock-global-file",
                        TaskOptionLock::GlobalFile {
                            name: "lock".into(),
                        },
                    ),
                    (
                        "with-lock-mutex",
                        TaskOptionLock::Mutex {
                            name: "lock".into(),
                        },
                    ),
                    ("with-lock-semaphore", semaphore(2)),
                ] {
                    let container = TaskRunnerContainer::new_os("runner", task_id).await;
                    container.sandbox.enable_git();

                    let mut runner = container.create_runner();
                    let node = container.create_action_node();
                    let context = ActionContext::default();

                    setup_exec_state(&mut runner);

                    runner.execute(&context, &node).await.unwrap();

                    let operation = runner
                        .operations
                        .iter()
                        .find(|op| op.meta.is_lock_acquisition())
                        .unwrap();

                    assert_eq!(operation.status, ActionStatus::Passed);

                    // Registered once, and shared by tasks with the same config
                    assert_eq!(context.named_locks.len(), 1, "{task_id}");

                    context.get_or_create_lock(&config).await;

                    assert_eq!(context.named_locks.len(), 1, "{task_id}");
                }
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn removes_the_file_once_released() {
                let container = TaskRunnerContainer::new_os("runner", "with-lock-file").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                setup_exec_state(&mut runner);

                runner.execute(&context, &node).await.unwrap();

                // Prefixed so that it can't collide with moon's own locks
                let path = container
                    .app_context
                    .cache_engine
                    .get_lock_path("task-lock");

                assert!(path.parent().unwrap().exists());
                assert!(!path.exists());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn removes_the_global_file_once_released() {
                let container =
                    TaskRunnerContainer::new_os("runner", "with-lock-global-file").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                setup_exec_state(&mut runner);

                runner.execute(&context, &node).await.unwrap();

                let cache_engine = &container.app_context.cache_engine;
                let path = cache_engine.get_global_lock_path("task-lock").unwrap();

                assert_ne!(path, cache_engine.get_lock_path("task-lock"));
                assert!(path.parent().unwrap().exists());
                assert!(!path.exists());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn runs_while_a_semaphore_has_permits() {
                let container = TaskRunnerContainer::new_os("runner", "with-lock-semaphore").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                setup_exec_state(&mut runner);

                // 1 of the 2 permits is held by another task
                let _guard = context
                    .get_or_create_lock(&semaphore(2))
                    .await
                    .lock(&container.app_context.cache_engine)
                    .await
                    .unwrap();

                tokio::time::timeout(
                    std::time::Duration::from_secs(60),
                    runner.execute(&context, &node),
                )
                .await
                .expect("waited for a permit, while 1 was available")
                .unwrap();

                assert_eq!(
                    runner.operations.get_last_execution().unwrap().status,
                    ActionStatus::Passed
                );
            }

            // Locks are unique per type, name, and permits, so a lock that's
            // fully held doesn't block a task whose lock differs in any of them
            async fn runs_while_another_lock_is_held(task_id: &str, other: TaskOptionLock) {
                let container = TaskRunnerContainer::new_os("runner", task_id).await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                setup_exec_state(&mut runner);

                // All of its permits are held by other tasks
                let lock = context.get_or_create_lock(&other).await;
                let mut guards = vec![];

                for _ in 0..5 {
                    match tokio::time::timeout(
                        std::time::Duration::from_millis(100),
                        lock.lock(&container.app_context.cache_engine),
                    )
                    .await
                    {
                        Ok(guard) => guards.push(guard.unwrap()),
                        Err(_) => break,
                    };
                }

                assert!(!guards.is_empty());

                tokio::time::timeout(
                    std::time::Duration::from_secs(60),
                    runner.execute(&context, &node),
                )
                .await
                .expect("waited on a lock with a different config")
                .unwrap();

                assert_eq!(context.named_locks.len(), 2);
                assert_eq!(
                    runner.operations.get_last_execution().unwrap().status,
                    ActionStatus::Passed
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn doesnt_share_with_another_type() {
                runs_while_another_lock_is_held(
                    "with-lock-semaphore",
                    TaskOptionLock::Mutex {
                        name: "lock".into(),
                    },
                )
                .await;
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn doesnt_share_with_other_permits() {
                runs_while_another_lock_is_held("with-lock-semaphore", semaphore(5)).await;
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn doesnt_share_with_another_name() {
                runs_while_another_lock_is_held(
                    "with-lock-semaphore",
                    TaskOptionLock::Semaphore {
                        name: "other".into(),
                        permits: 2,
                    },
                )
                .await;
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn doesnt_share_a_file_with_a_global_file() {
                runs_while_another_lock_is_held(
                    "with-lock-file",
                    TaskOptionLock::GlobalFile {
                        name: "lock".into(),
                    },
                )
                .await;
            }
        }

        // The pipeline was aborted or interrupted before the command could be
        // ran, so it must not run, as nothing would terminate its process
        mod when_stopped {
            use super::*;

            fn assert_skipped(runner: &TaskRunner) {
                assert_eq!(runner.state.target.as_ref().unwrap(), &TargetState::Skipped);
                assert_eq!(
                    runner.operations.get_last_execution().unwrap().status,
                    ActionStatus::Skipped
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_aborted() {
                let container = TaskRunnerContainer::new_os("runner", "success").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                context.abort_token.cancel();

                runner.execute(&context, &node).await.unwrap();

                assert_skipped(&runner);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_interrupted() {
                let container = TaskRunnerContainer::new_os("runner", "success").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                context.cancel_token.cancel();

                runner.execute(&context, &node).await.unwrap();

                assert_skipped(&runner);
            }

            // Cleanups still run once aborted, for the tasks that have ran
            #[tokio::test(flavor = "multi_thread")]
            async fn runs_a_cleanup_if_aborted() {
                let container = TaskRunnerContainer::new_os("runner", "success").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let mut context = ActionContext::default();

                context
                    .cleanup_targets
                    .insert(container.task.target.clone());
                context.abort_token.cancel();

                runner.execute(&context, &node).await.unwrap();

                assert_eq!(
                    runner.state.target.as_ref().unwrap(),
                    &TargetState::Passthrough
                );
                assert_eq!(
                    runner.operations.get_last_execution().unwrap().status,
                    ActionStatus::Passed
                );
            }

            // But not once interrupted
            #[tokio::test(flavor = "multi_thread")]
            async fn skips_a_cleanup_if_interrupted() {
                let container = TaskRunnerContainer::new_os("runner", "success").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let mut context = ActionContext::default();

                context
                    .cleanup_targets
                    .insert(container.task.target.clone());
                context.cancel_token.cancel();

                runner.execute(&context, &node).await.unwrap();

                assert_skipped(&runner);
            }

            async fn abort_while_waiting_on_lock<G>(
                runner: &mut TaskRunner<'_>,
                context: &ActionContext,
                node: &ActionNode,
                guard: G,
            ) {
                let (result, _) = tokio::join!(runner.execute(context, node), async {
                    // Give the runner a moment to start waiting
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;

                    context.abort_token.cancel();

                    drop(guard);
                });

                result.unwrap();

                assert_skipped(runner);
                assert!(
                    runner
                        .operations
                        .iter()
                        .any(|op| op.meta.is_lock_acquisition())
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_aborted_while_waiting_on_a_mutex() {
                let container = TaskRunnerContainer::new_os("runner", "with-lock-mutex").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                // Held by another task
                let guard = context
                    .get_or_create_lock(&TaskOptionLock::Mutex {
                        name: "lock".into(),
                    })
                    .await
                    .lock(&container.app_context.cache_engine)
                    .await
                    .unwrap();

                abort_while_waiting_on_lock(&mut runner, &context, &node, guard).await;
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_aborted_while_waiting_on_a_semaphore() {
                let container = TaskRunnerContainer::new_os("runner", "with-lock-semaphore").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                // Both permits are held by other tasks
                let lock = context
                    .get_or_create_lock(&TaskOptionLock::Semaphore {
                        name: "lock".into(),
                        permits: 2,
                    })
                    .await;
                let cache_engine = &container.app_context.cache_engine;
                let guards = (
                    lock.lock(cache_engine).await.unwrap(),
                    lock.lock(cache_engine).await.unwrap(),
                );

                abort_while_waiting_on_lock(&mut runner, &context, &node, guards).await;
            }

            // Also proves that the file system lock is waited on without
            // blocking the async runtime, as the abort would never happen
            #[tokio::test(flavor = "multi_thread")]
            async fn skips_if_aborted_while_waiting_on_a_file_lock() {
                let container = TaskRunnerContainer::new_os("runner", "with-lock-file").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                let node = container.create_action_node();
                let context = ActionContext::default();

                // Held by another process
                let guard = container
                    .app_context
                    .cache_engine
                    .create_lock("task-lock")
                    .unwrap();

                abort_while_waiting_on_lock(&mut runner, &context, &node, guard).await;
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        #[should_panic(expected = "failed to run")]
        async fn errors_when_task_exec_fails() {
            let container = TaskRunnerContainer::new_os("runner", "failure").await;
            container.sandbox.enable_git();

            let mut runner = container.create_runner();
            let node = container.create_action_node();
            let context = ActionContext::default();

            runner.report.hash = Some("hash123".into());
            runner.execute(&context, &node).await.unwrap();
        }
    }

    mod skip {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn creates_an_operation() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut runner = container.create_runner();

            runner.skip().unwrap();

            let operation = runner.operations.last().unwrap();

            assert!(operation.meta.is_task_execution());
            assert_eq!(operation.status, ActionStatus::Skipped);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn sets_skipped_state() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut runner = container.create_runner();

            runner.skip().unwrap();

            assert_eq!(runner.state.target.as_ref().unwrap(), &TargetState::Skipped);
        }
    }

    mod skip_os {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn creates_an_operation() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut runner = container.create_runner();

            runner.skip_os().unwrap();

            let operation = runner.operations.last().unwrap();

            assert!(operation.meta.is_task_execution());
            assert_eq!(operation.status, ActionStatus::Skipped);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn sets_skipped_os_state() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut runner = container.create_runner();

            runner.skip_os().unwrap();

            assert_eq!(
                runner.state.target.as_ref().unwrap(),
                &TargetState::SkippedOs
            );
            assert!(runner.state.target.as_ref().unwrap().is_complete());
        }
    }

    mod skip_noop {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn creates_an_operation() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut runner = container.create_runner();

            runner.skip_no_op().unwrap();

            let operation = runner.operations.last().unwrap();

            assert!(operation.meta.is_no_operation());
            assert_eq!(operation.status, ActionStatus::Passed);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn sets_passthrough_state() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut runner = container.create_runner();

            runner.skip_no_op().unwrap();

            assert_eq!(
                runner.state.target.as_ref().unwrap(),
                &TargetState::Passthrough
            );
        }
        #[tokio::test(flavor = "multi_thread")]
        async fn sets_completed_state() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut runner = container.create_runner();

            runner.report.hash = Some("hash123".into());
            runner.skip_no_op().unwrap();

            assert_eq!(
                runner.state.target.as_ref().unwrap(),
                &TargetState::Passed("hash123".into())
            );
        }
    }

    mod skip_conditional {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn creates_an_operation() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut runner = container.create_runner();

            runner.skip_conditional().unwrap();

            let operation = runner.operations.last().unwrap();

            assert!(operation.meta.is_task_execution());
            assert_eq!(operation.status, ActionStatus::Skipped);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn sets_skipped_conditional_state_with_hash() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut runner = container.create_runner();

            runner.report.hash = Some("hash123".into());
            runner.skip_conditional().unwrap();

            assert_eq!(
                runner.state.target.as_ref().unwrap(),
                &TargetState::SkippedConditional("hash123".into())
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn falls_back_to_passthrough_when_no_hash() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut runner = container.create_runner();

            runner.skip_conditional().unwrap();

            assert_eq!(
                runner.state.target.as_ref().unwrap(),
                &TargetState::SkippedConditional("passthrough".into())
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn is_considered_complete() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut runner = container.create_runner();

            runner.report.hash = Some("abc".into());
            runner.skip_conditional().unwrap();

            assert!(runner.state.target.as_ref().unwrap().is_complete());
        }
    }

    mod archive {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn records_fresh_output_paths_even_when_cache_writes_are_skipped() {
            let container = TaskRunnerContainer::new("archive", "overlapping-outputs").await;
            container.sandbox.create_file("project/required.bin", "");
            container.sandbox.create_file("project/a.txt", "");
            container.sandbox.create_file("project/b.txt", "");

            let mut runner = container.create_runner();
            runner.state.digest = Digest::from_bytes(b"hash123").unwrap();
            assert!(runner.archive("hash123").await.unwrap());

            // The path hash tracks optional files independently of glob matches.
            assert_eq!(
                runner.cache.data.output_globs_hash,
                ContentHash::hash_bytes("project/a.txt\0project/a.txt\0project/b.txt")
                    .unwrap()
                    .to_string()
            );

            std::fs::remove_file(container.sandbox.path().join("project/a.txt")).unwrap();
            runner.state.local_cache_writable = false;
            runner.state.remote_cache_writable = false;
            assert!(!runner.archive("hash123").await.unwrap());
            assert_eq!(
                runner.cache.data.output_globs_hash,
                ContentHash::hash_bytes("project/b.txt")
                    .unwrap()
                    .to_string()
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn creates_a_passed_operation_if_archived() {
            let container = TaskRunnerContainer::new("runner", "outputs").await;
            container.sandbox.enable_git();
            container.sandbox.create_file("project/file.txt", "");

            let mut runner = container.create_runner();
            runner.state.digest = Digest::from_bytes(b"hash123").unwrap();

            let result = runner.archive("hash123").await.unwrap();

            assert!(result);

            let operation = runner.operations.last().unwrap();

            assert!(operation.meta.is_archive_creation());
            assert_eq!(operation.status, ActionStatus::Passed);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_archive_tasks_without_outputs() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            container.sandbox.enable_git();

            let mut runner = container.create_runner();
            runner.state.digest = Digest::from_bytes(b"hash123").unwrap();

            // Task has no outputs; the manifest still captures the
            // stdout/stderr logs and returns true.
            assert!(runner.archive("hash123").await.unwrap());
        }
    }

    mod hydrate {
        use super::*;

        mod not_cached {
            use super::*;

            #[tokio::test(flavor = "multi_thread")]
            async fn creates_a_skipped_operation_if_no_cache() {
                let container = TaskRunnerContainer::new("runner", "outputs").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();

                let result = runner.hydrate("hash123").await.unwrap();

                assert!(!result);

                let operation = runner.operations.last().unwrap();

                assert!(operation.meta.is_output_hydration());
                assert_eq!(operation.status, ActionStatus::Skipped);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn doesnt_set_the_hash_to_cache() {
                let container = TaskRunnerContainer::new("runner", "outputs").await;
                container.sandbox.enable_git();

                let mut runner = container.create_runner();
                runner.cache.data.hash = "otherhash456".into();

                runner.hydrate("hash123").await.unwrap();

                assert_eq!(runner.cache.data.hash, "otherhash456");
            }
        }

        mod previous_output {
            use super::*;

            fn setup_previous_state(container: &TaskRunnerContainer, runner: &mut TaskRunner) {
                container.sandbox.enable_git();
                container.sandbox.create_file("project/file.txt", "");

                runner.cache.data.exit_code = 0;
                runner.cache.data.hash = "hash123".into();
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn creates_a_cached_operation() {
                let container = TaskRunnerContainer::new("runner", "outputs").await;
                let mut runner = container.create_runner();

                setup_previous_state(&container, &mut runner);

                let result = runner.hydrate("hash123").await.unwrap();

                assert!(result);

                let operation = runner.operations.last().unwrap();

                assert!(operation.meta.is_output_hydration());
                assert_eq!(operation.status, ActionStatus::Cached);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn sets_passed_state() {
                let container = TaskRunnerContainer::new("runner", "outputs").await;
                let mut runner = container.create_runner();

                setup_previous_state(&container, &mut runner);

                runner.hydrate("hash123").await.unwrap();

                assert_eq!(
                    runner.state.target.as_ref().unwrap(),
                    &TargetState::Passed("hash123".into())
                );
            }
        }

        mod local_cache {
            use super::*;
            use moon_cache::TaskManifestFile;
            use std::fs;

            async fn setup_local_state(
                container: &TaskRunnerContainer,
                runner: &mut TaskRunner<'_>,
            ) {
                container.sandbox.enable_git();

                runner.state.digest = Digest::from_bytes(b"hash123").unwrap();

                let manifest = TaskManifest {
                    files: vec![TaskManifestFile {
                        path: "project/file.txt".into(),
                        digest: Some(container.seed_blob(b"content").await),
                        ..Default::default()
                    }],
                    stderr_digest: Some(container.seed_blob(b"stderr").await),
                    stdout_digest: Some(container.seed_blob(b"stdout").await),
                    ..Default::default()
                };

                container
                    .seed_manifest(&runner.state.digest, manifest)
                    .await;
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn creates_a_cached_operation() {
                let container = TaskRunnerContainer::new("runner", "outputs").await;
                let mut runner = container.create_runner();

                setup_local_state(&container, &mut runner).await;

                let result = runner.hydrate("hash123").await.unwrap();

                assert!(result);

                let operation = runner.operations.last().unwrap();

                assert!(operation.meta.is_output_hydration());
                assert_eq!(operation.status, ActionStatus::Cached);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn sets_passed_state() {
                let container = TaskRunnerContainer::new("runner", "outputs").await;
                let mut runner = container.create_runner();

                setup_local_state(&container, &mut runner).await;

                runner.hydrate("hash123").await.unwrap();

                assert_eq!(
                    runner.state.target.as_ref().unwrap(),
                    &TargetState::Passed("hash123".into())
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn unpacks_outputs_into_project() {
                let container = TaskRunnerContainer::new("runner", "outputs").await;
                let mut runner = container.create_runner();

                setup_local_state(&container, &mut runner).await;

                runner.hydrate("hash123").await.unwrap();

                let output_file = container.sandbox.path().join("project/file.txt");

                assert!(output_file.exists());
                assert_eq!(fs::read_to_string(output_file).unwrap(), "content");
            }

            // A manifest is only stored by a run that passed, so the exit code of
            // a previous run that failed must not be kept, otherwise the previous
            // outputs are never reused, and the manifest is hydrated on every run
            #[tokio::test(flavor = "multi_thread")]
            async fn resets_the_exit_code_of_a_failed_run() {
                let container = TaskRunnerContainer::new("runner", "outputs").await;
                let mut runner = container.create_runner();

                setup_local_state(&container, &mut runner).await;
                runner.cache.data.exit_code = 1;

                runner.hydrate("hash123").await.unwrap();

                assert_eq!(runner.cache.data.exit_code, 0);
                assert_eq!(
                    runner
                        .operations
                        .last()
                        .unwrap()
                        .get_exec_output()
                        .unwrap()
                        .exit_code,
                    Some(0)
                );
                assert!(matches!(
                    runner.is_cached("hash123").await.unwrap(),
                    Some(HydrateFrom::PreviousOutput)
                ));
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn loads_stdlogs_in_manifest_into_operation() {
                let container = TaskRunnerContainer::new("runner", "outputs").await;
                let mut runner = container.create_runner();

                setup_local_state(&container, &mut runner).await;

                let result = runner.hydrate("hash123").await.unwrap();

                assert!(result);

                let operation = runner.operations.last().unwrap();
                let output = operation.get_exec_output().unwrap();

                assert_eq!(output.exit_code.unwrap(), 0);
                assert_eq!(output.stderr.as_deref().unwrap(), "stderr");
                assert_eq!(output.stdout.as_deref().unwrap(), "stdout");
            }
        }
    }

    mod hash_checks {
        use super::*;

        fn make_fingerprint_check(script: &str, hash: TaskCheckFingerprint) -> TaskCheck {
            TaskCheck::Fingerprint(TaskCheckFingerprintConfig {
                script: script.into(),
                hash,
            })
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn no_checks_does_not_hash() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let task = container.task.clone();
            let mut runner = TaskRunner::new(
                &container.app_context,
                &container.layout_graph,
                &container.project,
                &task,
                None,
            )
            .unwrap();

            let mut hasher = ContentHasher::new("test");
            runner.hash_checks(&mut hasher).await.unwrap();

            let serialized = hasher.serialize().unwrap();
            assert_eq!(serialized, "[]");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn non_fingerprint_checks_are_ignored() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut task = container.task.as_ref().to_owned();
            task.checks.push(TaskCheck::Requirement(
                moon_config::TaskCheckRequirementConfig {
                    script: "echo req".into(),
                },
            ));
            task.checks.push(TaskCheck::Condition(
                moon_config::TaskCheckConditionConfig {
                    script: "echo cond".into(),
                },
            ));
            let task = std::sync::Arc::new(task);
            let mut runner = TaskRunner::new(
                &container.app_context,
                &container.layout_graph,
                &container.project,
                &task,
                None,
            )
            .unwrap();

            let mut hasher = ContentHasher::new("test");
            runner.hash_checks(&mut hasher).await.unwrap();

            let serialized = hasher.serialize().unwrap();
            assert_eq!(serialized, "[]");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn fingerprint_hashes_all_output_by_default() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut task = container.task.as_ref().to_owned();
            task.checks.push(make_fingerprint_check(
                "echo hello",
                TaskCheckFingerprint::default(),
            ));
            let task = std::sync::Arc::new(task);
            let mut runner = TaskRunner::new(
                &container.app_context,
                &container.layout_graph,
                &container.project,
                &task,
                None,
            )
            .unwrap();

            let mut hasher = ContentHasher::new("test");
            runner.hash_checks(&mut hasher).await.unwrap();

            let serialized = hasher.serialize().unwrap();
            assert_ne!(serialized, "[]");
            assert!(serialized.contains("\"stdout\":\"hello\""));
            assert!(serialized.contains("\"exit_code\":0"));
        }

        #[cfg(unix)]
        #[tokio::test(flavor = "multi_thread")]
        async fn fingerprint_hash_stdout_only() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut task = container.task.as_ref().to_owned();
            task.checks.push(make_fingerprint_check(
                "echo out && echo err >&2",
                TaskCheckFingerprint::Stdout,
            ));
            let task = std::sync::Arc::new(task);
            let mut runner = TaskRunner::new(
                &container.app_context,
                &container.layout_graph,
                &container.project,
                &task,
                None,
            )
            .unwrap();

            let mut hasher = ContentHasher::new("test");
            runner.hash_checks(&mut hasher).await.unwrap();

            let serialized = hasher.serialize().unwrap();
            assert!(serialized.contains("\"stdout\":\"out\""));
            assert!(!serialized.contains("\"stderr\""));
            assert!(!serialized.contains("\"exit_code\""));
        }

        #[cfg(unix)]
        #[tokio::test(flavor = "multi_thread")]
        async fn fingerprint_hash_stderr_only() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut task = container.task.as_ref().to_owned();
            task.checks.push(make_fingerprint_check(
                "echo err >&2",
                TaskCheckFingerprint::Stderr,
            ));
            let task = std::sync::Arc::new(task);
            let mut runner = TaskRunner::new(
                &container.app_context,
                &container.layout_graph,
                &container.project,
                &task,
                None,
            )
            .unwrap();

            let mut hasher = ContentHasher::new("test");
            runner.hash_checks(&mut hasher).await.unwrap();

            let serialized = hasher.serialize().unwrap();
            assert!(serialized.contains("\"stderr\":\"err\""));
            assert!(!serialized.contains("\"stdout\""));
            assert!(!serialized.contains("\"exit_code\""));
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn fingerprint_hash_exit_code_only() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut task = container.task.as_ref().to_owned();
            task.checks.push(make_fingerprint_check(
                "echo hello",
                TaskCheckFingerprint::ExitCode,
            ));
            let task = std::sync::Arc::new(task);
            let mut runner = TaskRunner::new(
                &container.app_context,
                &container.layout_graph,
                &container.project,
                &task,
                None,
            )
            .unwrap();

            let mut hasher = ContentHasher::new("test");
            runner.hash_checks(&mut hasher).await.unwrap();

            let serialized = hasher.serialize().unwrap();
            assert!(serialized.contains("\"exit_code\":0"));
            assert!(!serialized.contains("\"stdout\""));
            assert!(!serialized.contains("\"stderr\""));
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn fingerprint_hash_disabled_skips_hashing() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut task = container.task.as_ref().to_owned();
            task.checks.push(make_fingerprint_check(
                "echo hello",
                TaskCheckFingerprint::Enabled(false),
            ));
            let task = std::sync::Arc::new(task);
            let mut runner = TaskRunner::new(
                &container.app_context,
                &container.layout_graph,
                &container.project,
                &task,
                None,
            )
            .unwrap();

            let mut hasher = ContentHasher::new("test");
            runner.hash_checks(&mut hasher).await.unwrap();

            let serialized = hasher.serialize().unwrap();
            assert_eq!(serialized, "[]");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn fingerprint_check_failure_returns_error() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut task = container.task.as_ref().to_owned();
            task.checks.push(make_fingerprint_check(
                "exit 1",
                TaskCheckFingerprint::default(),
            ));
            let task = std::sync::Arc::new(task);
            let mut runner = TaskRunner::new(
                &container.app_context,
                &container.layout_graph,
                &container.project,
                &task,
                None,
            )
            .unwrap();

            let mut hasher = ContentHasher::new("test");
            let result = runner.hash_checks(&mut hasher).await;

            assert!(result.is_err());
            let err = result.unwrap_err().to_string();
            assert!(err.contains("failed to run fingerprint check"), "{err}");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn fingerprint_operations_are_recorded() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut task = container.task.as_ref().to_owned();
            task.checks.push(make_fingerprint_check(
                "echo hello",
                TaskCheckFingerprint::default(),
            ));
            let task = std::sync::Arc::new(task);
            let mut runner = TaskRunner::new(
                &container.app_context,
                &container.layout_graph,
                &container.project,
                &task,
                None,
            )
            .unwrap();

            let mut hasher = ContentHasher::new("test");
            runner.hash_checks(&mut hasher).await.unwrap();

            assert!(!runner.operations.is_empty());
            assert!(runner.operations[0].meta.is_process_execution());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn different_script_output_produces_different_hash() {
            let container = TaskRunnerContainer::new("runner", "base").await;

            // First: echo "aaa"
            let mut task_a = container.task.as_ref().to_owned();
            task_a.checks.push(make_fingerprint_check(
                "echo aaa",
                TaskCheckFingerprint::default(),
            ));
            let task_a = std::sync::Arc::new(task_a);
            let mut runner_a = TaskRunner::new(
                &container.app_context,
                &container.layout_graph,
                &container.project,
                &task_a,
                None,
            )
            .unwrap();

            let mut hasher_a = ContentHasher::new("test");
            runner_a.hash_checks(&mut hasher_a).await.unwrap();
            let hash_a = hasher_a.generate_hash().unwrap();

            // Second: echo "bbb"
            let mut task_b = container.task.as_ref().to_owned();
            task_b.checks.push(make_fingerprint_check(
                "echo bbb",
                TaskCheckFingerprint::default(),
            ));
            let task_b = std::sync::Arc::new(task_b);
            let mut runner_b = TaskRunner::new(
                &container.app_context,
                &container.layout_graph,
                &container.project,
                &task_b,
                None,
            )
            .unwrap();

            let mut hasher_b = ContentHasher::new("test");
            runner_b.hash_checks(&mut hasher_b).await.unwrap();
            let hash_b = hasher_b.generate_hash().unwrap();

            assert_ne!(hash_a, hash_b);
        }
    }

    mod hash_checks_multi {
        use super::*;

        fn make_fingerprint_check(script: &str, hash: TaskCheckFingerprint) -> TaskCheck {
            TaskCheck::Fingerprint(TaskCheckFingerprintConfig {
                script: script.into(),
                hash,
            })
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn multiple_fingerprint_checks_all_contribute_to_hash() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut task = container.task.as_ref().to_owned();
            task.checks.push(make_fingerprint_check(
                "echo aaa",
                TaskCheckFingerprint::default(),
            ));
            task.checks.push(make_fingerprint_check(
                "echo bbb",
                TaskCheckFingerprint::default(),
            ));
            let task = std::sync::Arc::new(task);
            let mut runner = TaskRunner::new(
                &container.app_context,
                &container.layout_graph,
                &container.project,
                &task,
                None,
            )
            .unwrap();

            let mut hasher = ContentHasher::new("test");
            runner.hash_checks(&mut hasher).await.unwrap();

            let serialized = hasher.serialize().unwrap();
            assert!(serialized.contains("aaa"));
            assert!(serialized.contains("bbb"));
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn multiple_fingerprint_checks_produce_deterministic_hash() {
            let container = TaskRunnerContainer::new("runner", "base").await;

            let run = |scripts: &[&str]| {
                let container = &container;
                let mut task = container.task.as_ref().to_owned();
                for s in scripts {
                    task.checks
                        .push(make_fingerprint_check(s, TaskCheckFingerprint::default()));
                }
                let task = std::sync::Arc::new(task);
                async move {
                    let mut runner = TaskRunner::new(
                        &container.app_context,
                        &container.layout_graph,
                        &container.project,
                        &task,
                        None,
                    )
                    .unwrap();
                    let mut hasher = ContentHasher::new("test");
                    runner.hash_checks(&mut hasher).await.unwrap();
                    hasher.generate_hash().unwrap()
                }
            };

            let hash1 = run(&["echo aaa", "echo bbb"]).await;
            let hash2 = run(&["echo aaa", "echo bbb"]).await;

            assert_eq!(hash1, hash2);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn records_operations_for_each_check() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut task = container.task.as_ref().to_owned();
            task.checks.push(make_fingerprint_check(
                "echo aaa",
                TaskCheckFingerprint::default(),
            ));
            task.checks.push(make_fingerprint_check(
                "echo bbb",
                TaskCheckFingerprint::default(),
            ));
            let task = std::sync::Arc::new(task);
            let mut runner = TaskRunner::new(
                &container.app_context,
                &container.layout_graph,
                &container.project,
                &task,
                None,
            )
            .unwrap();

            let mut hasher = ContentHasher::new("test");
            runner.hash_checks(&mut hasher).await.unwrap();

            assert_eq!(runner.operations.len(), 2);
            assert!(runner.operations[0].meta.is_process_execution());
            assert!(runner.operations[1].meta.is_process_execution());
        }
    }

    mod execute_checks {
        use super::*;

        fn make_requirement(script: &str) -> TaskCheck {
            TaskCheck::Requirement(TaskCheckRequirementConfig {
                script: script.into(),
            })
        }

        fn make_condition(script: &str) -> TaskCheck {
            TaskCheck::Condition(TaskCheckConditionConfig {
                script: script.into(),
            })
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn no_checks_returns_false() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let task = container.task.clone();
            let mut runner = TaskRunner::new(
                &container.app_context,
                &container.layout_graph,
                &container.project,
                &task,
                None,
            )
            .unwrap();

            let result = runner.execute_checks().await.unwrap();
            assert!(!result);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn fingerprint_checks_are_ignored() {
            let container = TaskRunnerContainer::new("runner", "base").await;
            let mut task = container.task.as_ref().to_owned();
            task.checks
                .push(TaskCheck::Fingerprint(TaskCheckFingerprintConfig {
                    script: "echo fingerprint".into(),
                    hash: TaskCheckFingerprint::default(),
                }));
            let task = std::sync::Arc::new(task);
            let mut runner = TaskRunner::new(
                &container.app_context,
                &container.layout_graph,
                &container.project,
                &task,
                None,
            )
            .unwrap();

            let result = runner.execute_checks().await.unwrap();
            assert!(!result);
        }

        mod requirements {
            use super::*;

            #[tokio::test(flavor = "multi_thread")]
            async fn passes_on_zero_exit() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut task = container.task.as_ref().to_owned();
                task.checks.push(make_requirement("exit 0"));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();

                let result = runner.execute_checks().await.unwrap();
                assert!(!result);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn fails_on_nonzero_exit() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut task = container.task.as_ref().to_owned();
                task.checks.push(make_requirement("exit 1"));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();

                let result = runner.execute_checks().await;
                assert!(result.is_err());
                let err = result.unwrap_err().to_string();
                assert!(
                    err.contains("requirement check"),
                    "expected requirement error, got: {err}"
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn multiple_passing_requirements() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut task = container.task.as_ref().to_owned();
                task.checks.push(make_requirement("exit 0"));
                task.checks.push(make_requirement("echo ok"));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();

                let result = runner.execute_checks().await.unwrap();
                assert!(!result);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn records_operations() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut task = container.task.as_ref().to_owned();
                task.checks.push(make_requirement("exit 0"));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();

                runner.execute_checks().await.unwrap();
                assert!(!runner.operations.is_empty());
                assert!(runner.operations[0].meta.is_process_execution());
            }
        }

        mod conditions {
            use super::*;

            #[tokio::test(flavor = "multi_thread")]
            async fn skips_task_when_condition_passes() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut task = container.task.as_ref().to_owned();
                task.checks.push(make_condition("exit 0"));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();

                let result = runner.execute_checks().await.unwrap();
                assert!(result);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn runs_task_when_condition_fails() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut task = container.task.as_ref().to_owned();
                task.checks.push(make_condition("exit 1"));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();

                let result = runner.execute_checks().await.unwrap();
                assert!(!result);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn all_conditions_must_pass_to_skip() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut task = container.task.as_ref().to_owned();
                task.checks.push(make_condition("exit 0"));
                task.checks.push(make_condition("exit 1"));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();

                let result = runner.execute_checks().await.unwrap();
                assert!(!result);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn multiple_passing_conditions_skip() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut task = container.task.as_ref().to_owned();
                task.checks.push(make_condition("exit 0"));
                task.checks.push(make_condition("echo ok"));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();

                let result = runner.execute_checks().await.unwrap();
                assert!(result);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn condition_failure_does_not_error() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut task = container.task.as_ref().to_owned();
                task.checks.push(make_condition("exit 1"));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();

                let result = runner.execute_checks().await;
                assert!(result.is_ok());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn records_operations() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut task = container.task.as_ref().to_owned();
                task.checks.push(make_condition("exit 0"));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();

                runner.execute_checks().await.unwrap();
                assert!(!runner.operations.is_empty());
                assert!(runner.operations[0].meta.is_process_execution());
            }
        }

        mod mixed {
            use super::*;

            #[tokio::test(flavor = "multi_thread")]
            async fn condition_pass_with_requirement_pass_skips() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut task = container.task.as_ref().to_owned();
                task.checks.push(make_condition("exit 0"));
                task.checks.push(make_requirement("exit 0"));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();

                let result = runner.execute_checks().await.unwrap();
                assert!(result);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn condition_fail_with_requirement_pass_runs() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut task = container.task.as_ref().to_owned();
                task.checks.push(make_condition("exit 1"));
                task.checks.push(make_requirement("exit 0"));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();

                let result = runner.execute_checks().await.unwrap();
                assert!(!result);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn records_operations_for_all_checks() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut task = container.task.as_ref().to_owned();
                task.checks.push(make_condition("exit 0"));
                task.checks.push(make_requirement("exit 0"));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();

                runner.execute_checks().await.unwrap();
                assert_eq!(runner.operations.len(), 2);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn only_requirements_does_not_skip() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut task = container.task.as_ref().to_owned();
                task.checks.push(make_requirement("exit 0"));
                task.checks.push(make_requirement("echo ok"));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();

                let result = runner.execute_checks().await.unwrap();
                assert!(!result);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn requirement_failure_errors_regardless_of_conditions() {
                let container = TaskRunnerContainer::new("runner", "base").await;
                let mut task = container.task.as_ref().to_owned();
                task.checks.push(make_condition("exit 0"));
                task.checks.push(make_requirement("exit 1"));
                let task = std::sync::Arc::new(task);
                let mut runner = TaskRunner::new(
                    &container.app_context,
                    &container.layout_graph,
                    &container.project,
                    &task,
                    None,
                )
                .unwrap();

                let result = runner.execute_checks().await;
                assert!(result.is_err());
            }
        }
    }
}
