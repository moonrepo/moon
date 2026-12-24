use moon_action::{ActionNode, RunTaskNode};
use moon_action_context::{ActionContext, TargetState};
use moon_app_context::AppContext;
use moon_config::TaskDependencyCacheStrategy;
use moon_layout_graph::LayoutGraph;
use moon_task::{Target, Task};
use moon_task_runner::TaskRunner;
use moon_workspace_graph::WorkspaceGraph;
use rustc_hash::FxHashSet;
use std::sync::Arc;
use tracing::debug;

/// Drop tasks whose cache entry can be confirmed without running anything.
/// Tasks whose hash cannot be computed yet, because a dependency's outputs are
/// not available, stay in the result so a later run still schedules them.
pub async fn exclude_cached_tasks(
    app_context: &Arc<AppContext>,
    layout_graph: &LayoutGraph,
    workspace_graph: &WorkspaceGraph,
    tasks: Vec<Arc<Task>>,
) -> miette::Result<Vec<Arc<Task>>> {
    if tasks.is_empty() {
        return Ok(tasks);
    }

    app_context
        .cache_engine
        .actions_storage
        .spawn_connect_backends();

    let ordered = dependency_closure(workspace_graph, &tasks)?;
    let context = ActionContext::default();
    let mut cached = FxHashSet::default();
    let mut confirmed_cached = FxHashSet::default();

    for task in &ordered {
        match probe_task(
            app_context,
            layout_graph,
            workspace_graph,
            &context,
            task,
            &confirmed_cached,
        )
        .await
        {
            Probe::Known { state, is_cached } => {
                if is_cached {
                    confirmed_cached.insert(task.target.clone());
                    cached.insert(task.target.clone());
                }

                context.set_target_state(&task.target, state);
            }
            Probe::Unknown => {
                debug!(
                    task_target = task.target.as_str(),
                    "Keeping task, its cache status cannot be determined without running dependencies"
                );
            }
        }
    }

    Ok(tasks
        .into_iter()
        .filter(|task| !cached.contains(&task.target))
        .collect())
}

enum Probe {
    Known { state: TargetState, is_cached: bool },
    Unknown,
}

async fn probe_task(
    app_context: &Arc<AppContext>,
    layout_graph: &LayoutGraph,
    workspace_graph: &WorkspaceGraph,
    context: &ActionContext,
    task: &Arc<Task>,
    confirmed_cached: &FxHashSet<Target>,
) -> Probe {
    if task.is_excluded_from_current_os() {
        return Probe::Known {
            state: TargetState::SkippedOs,
            is_cached: false,
        };
    }

    if !dependencies_are_determined(workspace_graph, context, task, confirmed_cached) {
        return Probe::Unknown;
    }

    let cache_enabled = task.options.cache.is_enabled() && app_context.vcs.is_enabled();

    if !cache_enabled {
        return Probe::Known {
            state: TargetState::Passthrough,
            is_cached: false,
        };
    }

    let Some(project_id) = task.target.find_project_id() else {
        return Probe::Unknown;
    };

    let Ok(project) = workspace_graph.get_project(project_id) else {
        return Probe::Unknown;
    };

    let Ok(mut runner) = TaskRunner::new(app_context, layout_graph, &project, task, None) else {
        return Probe::Unknown;
    };

    let node = ActionNode::run_task(RunTaskNode {
        interactive: task.is_interactive(),
        persistent: task.is_persistent(),
        target: task.target.clone(),
        ..RunTaskNode::new(task.target.clone())
    });

    let hash = match runner.hash(context, &node).await {
        Ok(hash) => hash,
        Err(error) => {
            debug!(
                task_target = task.target.as_str(),
                error = error.to_string(),
                "Keeping task, hashing failed while checking the cache"
            );

            return Probe::Unknown;
        }
    };

    let is_cached = match runner.is_cached(hash.as_str()).await {
        Ok(hit) => hit.is_some(),
        Err(error) => {
            debug!(
                task_target = task.target.as_str(),
                error = error.to_string(),
                "Keeping task, cache lookup failed"
            );

            false
        }
    };

    Probe::Known {
        state: TargetState::Passed(hash.to_string()),
        is_cached,
    }
}

fn dependencies_are_determined(
    workspace_graph: &WorkspaceGraph,
    context: &ActionContext,
    task: &Task,
    confirmed_cached: &FxHashSet<Target>,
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

        // Outputs are hashed as inputs of this task. Those files are only
        // trustworthy once the dependency itself is a confirmed cache hit and
        // the outputs are present, which is what a later run would hydrate.
        if matches!(
            dep.cache_strategy,
            Some(TaskDependencyCacheStrategy::Outputs)
        ) {
            if !confirmed_cached.contains(&dep.target) {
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
        // Cycles are rejected when the graph is built. If one is reached here,
        // leave the task unhashed so the query stays conservative.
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
