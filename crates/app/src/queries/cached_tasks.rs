use moon_action::{ActionNode, RunTaskNode};
use moon_action_context::{ActionContext, TargetState};
use moon_app_context::AppContext;
use moon_async_utils::run_pooled_tasks_with_concurrency;
use moon_common::is_ci;
use moon_config::TaskDependencyCacheStrategy;
use moon_hash::Digest;
use moon_layout_graph::LayoutGraph;
use moon_task::{Target, Task, TaskCheckType};
use moon_task_hasher::create_task_content_hasher;
use moon_task_runner::output_archiver::OutputArchiver;
use moon_task_runner::output_hydrater::HydrateFrom;
use moon_task_runner::{TaskRunCacheState, TaskRunState, is_task_cache_enabled, lookup_task_cache};
use moon_toolchain::get_toolchain_spec;
use moon_workspace_graph::WorkspaceGraph;
use rustc_hash::FxHashSet;
use std::collections::VecDeque;
use std::sync::Arc;
use tracing::debug;

/// Drop tasks whose cache entry can be confirmed without running anything.
/// Tasks whose hash cannot be computed yet, because a dependency's outputs are
/// not the ones a run would reuse, stay in the result so a later run still
/// schedules them.
pub async fn exclude_cached_tasks(
    app_context: &Arc<AppContext>,
    layout_graph: Arc<LayoutGraph>,
    workspace_graph: Arc<WorkspaceGraph>,
    tasks: Vec<Arc<Task>>,
    concurrency: usize,
) -> miette::Result<Vec<Arc<Task>>> {
    if tasks.is_empty() {
        return Ok(tasks);
    }

    let ordered = dependency_closure(&workspace_graph, &tasks)?;
    resolve_toolchain_versions(app_context, &workspace_graph, &ordered).await;

    let context = Arc::new(ActionContext::default());
    let mut state = ProbeState::default();
    let mut finished = FxHashSet::default();
    let mut remaining = ordered;

    while !remaining.is_empty() {
        let mut ready = VecDeque::new();
        let mut blocked = vec![];

        for task in remaining {
            if required_deps_finished(&task, &finished) {
                ready.push_back(task);
            } else {
                blocked.push(task);
            }
        }

        if ready.is_empty() {
            // A cycle leaves these tasks unhashed, so the query stays conservative.
            break;
        }

        // Each wave sees only the outputs confirmed by earlier waves.
        let reusable = Arc::new(state.outputs_reusable.clone());

        run_pooled_tasks_with_concurrency(
            ready,
            concurrency,
            |task| {
                let app_context = Arc::clone(app_context);
                let layout_graph = Arc::clone(&layout_graph);
                let workspace_graph = Arc::clone(&workspace_graph);
                let context = Arc::clone(&context);
                let reusable = Arc::clone(&reusable);

                Ok(async move {
                    let probe = probe_task(
                        &app_context,
                        &layout_graph,
                        &workspace_graph,
                        &context,
                        &task,
                        &reusable,
                    )
                    .await;

                    Ok((task.target.clone(), probe))
                })
            },
            |(target, probe)| {
                match probe {
                    Probe::Known {
                        state: target_state,
                        is_cached,
                        outputs_reusable,
                    } => {
                        if is_cached {
                            state.cached.insert(target.clone());
                        }
                        if outputs_reusable {
                            state.outputs_reusable.insert(target.clone());
                        }
                        context.set_target_state(&target, target_state);
                    }
                    Probe::Unknown => {
                        debug!(
                            task_target = target.as_str(),
                            "Keeping task, its cache status cannot be determined before execution"
                        );
                    }
                }

                finished.insert(target);

                Ok(())
            },
        )
        .await?;

        remaining = blocked;
    }

    Ok(tasks
        .into_iter()
        .filter(|task| !state.cached.contains(&task.target))
        .collect())
}

#[derive(Default)]
struct ProbeState {
    cached: FxHashSet<Target>,
    outputs_reusable: FxHashSet<Target>,
}

enum Probe {
    Known {
        state: TargetState,
        is_cached: bool,
        outputs_reusable: bool,
    },
    Unknown,
}

async fn probe_task(
    app_context: &Arc<AppContext>,
    layout_graph: &LayoutGraph,
    workspace_graph: &WorkspaceGraph,
    context: &ActionContext,
    task: &Arc<Task>,
    outputs_reusable: &FxHashSet<Target>,
) -> Probe {
    if task.is_excluded_from_current_os() {
        return Probe::Known {
            state: TargetState::SkippedOs,
            is_cached: false,
            outputs_reusable: false,
        };
    }

    // A run leaves these tasks out of the graph and records Passthrough, so
    // dependents hash that marker instead of a task hash.
    if !task.should_run(is_ci()) {
        return Probe::Known {
            state: TargetState::Passthrough,
            is_cached: false,
            outputs_reusable: false,
        };
    }

    if !dependencies_are_determined(workspace_graph, context, task, outputs_reusable) {
        return Probe::Unknown;
    }

    let Some(project_id) = task.target.find_project_id() else {
        return Probe::Unknown;
    };

    let Ok(project) = workspace_graph.get_project(project_id) else {
        return Probe::Unknown;
    };

    // A fingerprint check runs a script whose result is part of the run hash.
    if task
        .checks
        .iter()
        .any(|check| check.get_type() == TaskCheckType::Fingerprint)
    {
        return Probe::Unknown;
    }

    let node = ActionNode::run_task(RunTaskNode {
        interactive: task.is_interactive(),
        persistent: task.is_persistent(),
        target: task.target.clone(),
        ..RunTaskNode::new(task.target.clone())
    });

    // A run hashes even when caching is disabled, and dependents that use the
    // hash strategy mix that hash in. The task itself is never a cache hit.
    let digest =
        match create_task_content_hasher(app_context, layout_graph, context, &project, task, &node)
            .await
            .and_then(|(mut hasher, _)| Digest::from_hasher(&mut hasher))
        {
            Ok(digest) => digest,
            Err(error) => {
                debug!(
                    task_target = task.target.as_str(),
                    error = error.to_string(),
                    "Keeping task, hashing failed while checking the cache"
                );

                return Probe::Unknown;
            }
        };

    let hash = digest.hash.to_string();

    if !is_task_cache_enabled(app_context, task) {
        return Probe::Known {
            state: TargetState::Passed(hash),
            is_cached: false,
            outputs_reusable: false,
        };
    }

    match lookup_cache(app_context, task, digest, &hash).await {
        Ok(Some(from)) => Probe::Known {
            state: TargetState::Passed(hash),
            is_cached: true,
            // A run reuses files already on disk only for PreviousOutput.
            // A storage hit restores outputs later, so dependents that hash
            // those outputs cannot trust the files currently on disk.
            outputs_reusable: matches!(from, HydrateFrom::PreviousOutput),
        },
        Ok(None) => Probe::Known {
            state: TargetState::Passed(hash),
            is_cached: false,
            outputs_reusable: false,
        },
        Err(error) => {
            debug!(
                task_target = task.target.as_str(),
                error = error.to_string(),
                "Keeping task, cache lookup failed"
            );

            Probe::Known {
                state: TargetState::Passed(hash),
                is_cached: false,
                outputs_reusable: false,
            }
        }
    }
}

async fn lookup_cache(
    app_context: &Arc<AppContext>,
    task: &Arc<Task>,
    digest: Digest,
    hash: &str,
) -> miette::Result<Option<HydrateFrom>> {
    let last_run = app_context
        .cache_engine
        .state
        .load_target_last_run::<TaskRunCacheState>(&task.target)?;
    let archiver = OutputArchiver::new(app_context, task, None)?;
    let mut state = TaskRunState::new(app_context, task);
    state.digest = digest;

    lookup_task_cache(app_context, task, &state, &last_run.data, &archiver, hash).await
}

fn dependencies_are_determined(
    workspace_graph: &WorkspaceGraph,
    context: &ActionContext,
    task: &Task,
    outputs_reusable: &FxHashSet<Target>,
) -> bool {
    for dep in &task.deps {
        if !dep.type_of.is_required_type() {
            continue;
        }

        let Some(state) = context
            .target_states
            .read_sync(&dep.target, |_, state| state.clone())
        else {
            return false;
        };

        // Outputs are hashed as inputs of this task. A run rewrites those files
        // unless it reuses the dependency's previous outputs, so a dependent
        // can be checked only after that previous-output hit. Tasks a run
        // leaves out, because of `runInCI` or another operating system, do not
        // rewrite their files, so the files already on disk are what a run hashes.
        if matches!(
            dep.cache_strategy,
            Some(TaskDependencyCacheStrategy::Outputs)
        ) {
            let skipped = matches!(state, TargetState::Passthrough | TargetState::SkippedOs);

            if !skipped && !outputs_reusable.contains(&dep.target) {
                return false;
            }

            let Ok(dep_task) = workspace_graph.get_task(&dep.target) else {
                return false;
            };

            if !outputs_are_present(workspace_graph, &dep_task) {
                return false;
            }
        }

        // A failed or skipped dependency contributes nothing to the hash, and a
        // run would skip this task. Keep it rather than guessing.
        if matches!(state, TargetState::Failed | TargetState::Skipped) {
            return false;
        }
    }

    true
}

fn outputs_are_present(workspace_graph: &WorkspaceGraph, task: &Task) -> bool {
    if !task.has_outputs() {
        return true;
    }

    for (path, output) in &task.output_files {
        if !output.optional && !workspace_graph.root.join(path.as_str()).exists() {
            return false;
        }
    }

    if task.output_globs.is_empty() {
        return true;
    }

    match task.get_output_files(&workspace_graph.root, false) {
        // A required glob with no matches means the outputs are not on disk,
        // so a dependent that hashes those outputs cannot be checked yet.
        Ok(matches) => !matches.is_empty(),
        Err(_) => false,
    }
}

async fn resolve_toolchain_versions(
    app_context: &AppContext,
    workspace_graph: &WorkspaceGraph,
    tasks: &[Arc<Task>],
) {
    let mut seen = FxHashSet::default();

    for task in tasks {
        let Some(project_id) = task.target.find_project_id() else {
            continue;
        };

        let Ok(project) = workspace_graph.get_project(project_id) else {
            continue;
        };

        for toolchain_id in project.get_enabled_toolchains_for_task(task) {
            let Some(spec) = get_toolchain_spec(
                &app_context.toolchains_config,
                toolchain_id,
                Some(&project.config),
            ) else {
                continue;
            };

            let Some(version) = spec.req.clone() else {
                continue;
            };

            if !seen.insert((toolchain_id.clone(), version.to_string())) {
                continue;
            }

            // A run skips toolchain setup in these cases and hashes the version
            // requirement as written, so the query must not resolve it either.
            if toolchain_setup_is_skipped(&spec) {
                continue;
            }

            let Ok(toolchain) = app_context.toolchain_registry.load(toolchain_id).await else {
                continue;
            };

            if let Err(error) = toolchain.resolve_version(&version).await {
                debug!(
                    toolchain = toolchain_id.as_str(),
                    error = error.to_string(),
                    "Unable to resolve toolchain version while checking the cache"
                );
            }
        }
    }
}

fn toolchain_setup_is_skipped(spec: &moon_toolchain::ToolchainSpec) -> bool {
    let bag = moon_env_var::GlobalEnvBag::instance();

    if spec.is_global() || moon_toolchain::is_using_global_toolchain(bag, &spec.id) {
        return true;
    }

    moon_actions::utils::should_skip_action_matching("MOON_SKIP_SETUP_TOOLCHAIN", spec.target())
        .is_some()
}

fn required_deps_finished(task: &Task, finished: &FxHashSet<Target>) -> bool {
    task.deps
        .iter()
        .all(|dep| !dep.type_of.is_required_type() || finished.contains(&dep.target))
}

fn dependency_closure(
    workspace_graph: &WorkspaceGraph,
    tasks: &[Arc<Task>],
) -> miette::Result<Vec<Arc<Task>>> {
    let mut ordered = vec![];
    let mut visiting = FxHashSet::default();
    let mut visited = FxHashSet::default();
    for task in tasks {
        visit(
            workspace_graph,
            task,
            &mut visiting,
            &mut visited,
            &mut ordered,
        )?;
    }

    Ok(ordered)
}

fn visit(
    workspace_graph: &WorkspaceGraph,
    task: &Arc<Task>,
    visiting: &mut FxHashSet<Target>,
    visited: &mut FxHashSet<Target>,
    ordered: &mut Vec<Arc<Task>>,
) -> miette::Result<()> {
    if visited.contains(&task.target) {
        return Ok(());
    }

    if !visiting.insert(task.target.clone()) {
        return Ok(());
    }

    for dep in &task.deps {
        if !dep.type_of.is_required_type() {
            continue;
        }

        let dep_task = workspace_graph.get_task(&dep.target)?;
        visit(workspace_graph, &dep_task, visiting, visited, ordered)?;
    }

    visiting.remove(&task.target);
    visited.insert(task.target.clone());
    ordered.push(Arc::clone(task));

    Ok(())
}
