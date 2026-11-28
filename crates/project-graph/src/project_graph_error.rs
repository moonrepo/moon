use miette::Diagnostic;
use moon_common::{Style, Stylize};
use moon_config::DependencyScope;
use std::path::PathBuf;
use thiserror::Error;

#[derive(Error, Debug, Diagnostic)]
pub enum ProjectGraphError {
    #[diagnostic(code(project_graph::no_default_project))]
    #[error("No default project has been configured.")]
    NoDefaultProject,

    #[diagnostic(code(project_graph::no_default_project))]
    #[error(
        "No default project has been configured, unable to run the task {} without a project scope.",
        .task_id.style(Style::Id),
    )]
    NoDefaultProjectForTask { task_id: String },

    #[diagnostic(code(project_graph::invalid_default_id))]
    #[error(
        "Invalid default project, no project exists with the identifier {}.",
        .id.style(Style::Id),
    )]
    InvalidDefaultId { id: String },

    #[diagnostic(code(project_graph::missing_from_path))]
    #[error("No project could be located starting from path {}.", .dir.style(Style::Path))]
    MissingFromPath { dir: PathBuf },

    #[diagnostic(code(project_graph::unknown_id))]
    #[error("No project has been configured with the identifier or alias {}.", .id.style(Style::Id))]
    UnconfiguredID { id: String },

    #[diagnostic(
        code(project_graph::would_cycle),
        help(
            "Cycles are only allowed between production and development dependencies. To break this one, make one of its dependencies a {} dependency, with `scope` in `dependsOn`, or in the manifest that it's inferred from.",
            .other_scope
        )
    )]
    #[error(
        "Unable to create project graph, adding a relationship from {} to {} would introduce a cycle: {}.",
        .source_id.style(Style::Id),
        .target_id.style(Style::Id),
        .cycle,
    )]
    WouldCycle {
        source_id: String,
        target_id: String,
        cycle: String,
        other_scope: String,
    },
}

impl ProjectGraphError {
    /// Create an error for the provided cycle of project IDs, which starts and
    /// ends with the project that the new dependency is from, and continues with
    /// the project that it's on. The scope is the new dependency's.
    pub fn would_cycle(cycle: Vec<String>, scope: &DependencyScope) -> Self {
        Self::WouldCycle {
            source_id: cycle.first().cloned().unwrap_or_default(),
            target_id: cycle.get(1).cloned().unwrap_or_default(),
            cycle: cycle
                .iter()
                .map(|id| id.style(Style::Id).to_string())
                .collect::<Vec<_>>()
                .join(" → "),
            other_scope: if scope.is_production_group() {
                "development"
            } else {
                "production"
            }
            .into(),
        }
    }
}
