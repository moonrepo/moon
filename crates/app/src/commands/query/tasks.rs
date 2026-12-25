use super::{HEADING_AFFECTED, HEADING_FILTERS};
use crate::app_options::AffectedOption;
use crate::queries::changed_files::*;
use crate::queries::tasks::*;
use crate::session::{MoonSession, SessionResult};
use clap::Args;
use moon_affected::{AffectedTracker, Depth};
use moon_common::{Id, is_ci};
use moon_workspace_graph::GraphConnections;
use starbase_utils::json;
use std::collections::BTreeMap;
use std::sync::Arc;
use tracing::instrument;

#[derive(Args, Clone, Debug)]
pub struct QueryTasksArgs {
    #[arg(help = "Filter tasks using a query (takes precedence over options)")]
    query: Option<String>,

    // Affected
    #[arg(
        long,
        help = "Filter tasks that are affected based on changed files",
        help_heading = HEADING_AFFECTED,
        group = "affected-args"
    )]
    affected: Option<Option<AffectedOption>>,

    #[arg(
        long,
        default_value_t,
        help = "Include dependencies of affected tasks, up to this depth (none, direct, deep, or a number of hops)",
        help_heading = HEADING_AFFECTED,
        requires = "affected-args",
    )]
    dependencies: Depth,

    #[arg(
        long,
        default_value_t,
        help = "Include dependents of affected tasks, up to this depth (none, direct, deep, or a number of hops)",
        help_heading = HEADING_AFFECTED,
        requires = "affected-args",
    )]
    dependents: Depth,

    // Filters
    #[arg(long, help = "Filter tasks that match this ID", help_heading = HEADING_FILTERS)]
    id: Option<String>,

    #[arg(long, help = "Filter tasks with the provided command", help_heading = HEADING_FILTERS)]
    command: Option<String>,

    #[arg(long, help = "Filter tasks that belong to a project", help_heading = HEADING_FILTERS)]
    project: Option<String>,

    #[arg(long, help = "Filter tasks with the provided script", help_heading = HEADING_FILTERS)]
    script: Option<String>,

    #[arg(long, help = "Filter tasks that belong to a toolchain", help_heading = HEADING_FILTERS)]
    toolchain: Option<String>,

    #[arg(long, help = "Filter tasks that have the following tags", help_heading = HEADING_FILTERS)]
    tags: Option<String>,

    #[arg(long = "type", help = "Filter tasks of this type", help_heading = HEADING_FILTERS)]
    type_of: Option<String>,

    #[arg(
        long,
        help = "Exclude tasks that already have a cached result. Tasks whose cache status cannot be determined without running dependencies are kept",
        help_heading = HEADING_FILTERS
    )]
    exclude_cached: bool,
}

#[instrument(skip(session))]
pub async fn tasks(session: MoonSession, args: QueryTasksArgs) -> SessionResult {
    let workspace_graph = session.get_workspace_graph().await?;

    let mut options = QueryTasksOptions {
        affected: None,
        id: args.id,
        command: args.command,
        query: args.query,
        include: Default::default(),
        project: args.project,
        script: args.script,
        tags: args.tags,
        toolchain: args.toolchain,
        type_of: args.type_of,
        exclude_cached: args.exclude_cached,
    };

    // Filter down to affected tasks only
    if let Some(by) = &args.affected {
        let vcs = session.get_vcs_adapter()?;
        let changed_files = query_changed_files_for_affected(&vcs, by.as_ref()).await?;

        let mut affected_tracker = AffectedTracker::new(workspace_graph.clone(), changed_files);
        affected_tracker.set_ci_check(is_ci());
        affected_tracker.set_depth(args.dependents);
        affected_tracker.track_tasks().await?;

        let affected = affected_tracker.build();

        // Dependencies are never affected, so include them explicitly
        if !args.dependencies.is_none() {
            let tasks = affected
                .tasks
                .keys()
                .map(|target| workspace_graph.get_task(target))
                .collect::<miette::Result<Vec<_>>>()?;
            let tasks = tasks.iter().map(|task| task.as_ref()).collect::<Vec<_>>();

            options.include.extend(
                workspace_graph
                    .tasks
                    .dependencies_within(&tasks, args.dependencies),
            );
        }

        options.affected = Some(affected);
    }

    // Query for tasks that match the filters
    let mut tasks = query_tasks(&workspace_graph, &options).await?;

    if args.exclude_cached {
        let app_context = session.get_app_context().await?;
        let mut layout_graph = session.build_layout_graph().await?;
        layout_graph.place_all().await?;
        let layout_graph = layout_graph.build();

        let concurrency = session
            .cli
            .concurrency
            .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |count| count.get()));

        tasks = crate::queries::cached_tasks::exclude_cached_tasks(
            &app_context,
            Arc::new(layout_graph),
            Arc::clone(&workspace_graph),
            tasks,
            concurrency,
        )
        .await?;
    }

    let mut result = QueryTasksResult {
        tasks: BTreeMap::default(),
        options,
    };

    for task in tasks {
        let Some(project_id) = task.target.find_project_id() else {
            continue;
        };

        result
            .tasks
            .entry(Id::raw(project_id))
            .or_default()
            .insert(task.id.clone(), task);
    }

    session
        .console
        .out
        .write_line(json::format(&result, true)?)?;

    Ok(None)
}
