use crate::commands::layout_graph::format_placement;
use crate::prompts::select_identifier;
use crate::session::{MoonSession, SessionResult};
use clap::Args;
use convert_case::{Case, Casing};
use iocraft::prelude::{View, element};
use moon_common::path::WorkspaceRelativePathBuf;
use moon_common::{Id, is_test_env};
use moon_console::ui::{
    Container, Entry, List, ListItem, Map, MapItem, Section, SelectOption, SelectProps, Style,
    StyledText,
};
use moon_layout_graph::Placement;
use moon_project::Project;
use moon_toolchain::DependenciesWorkspaceRole;
use serde::Serialize;
use starbase_utils::json;
use tracing::instrument;

/// A dependencies root that the project is a member of.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DependenciesRootJson<'graph> {
    toolchain: &'graph Id,
    root: &'graph WorkspaceRelativePathBuf,
    role: DependenciesWorkspaceRole,
}

/// The project, with the dependencies roots that it's a member of.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProjectJson<'data> {
    #[serde(flatten)]
    project: &'data Project,
    dependencies_roots: Vec<DependenciesRootJson<'data>>,
}

#[derive(Args, Clone, Debug)]
pub struct ProjectArgs {
    #[arg(help = "Project ID to inspect")]
    id: Option<Id>,

    #[arg(long, help = "Print in JSON format")]
    json: bool,

    #[arg(long, help = "Do not include tasks in output")]
    no_tasks: bool,
}

#[instrument(skip(session))]
pub async fn project(session: MoonSession, args: ProjectArgs) -> SessionResult {
    let workspace_graph = session.get_workspace_graph().await?;

    let id = select_identifier(&session.console, &args.id, || {
        Ok(SelectProps {
            label: "Which project to view?".into(),
            error: "No projects available. Have they been configured?".into(),
            options: workspace_graph
                .get_projects_unexpanded()
                .into_iter()
                .map(|project| {
                    SelectOption::new(&project.id).description_opt(
                        project
                            .config
                            .project
                            .as_ref()
                            .and_then(|cfg| cfg.description.clone()),
                    )
                })
                .collect(),
            ..Default::default()
        })
    })
    .await?;

    let project = workspace_graph.get_project_with_tasks(&id)?;
    let project = workspace_graph
        .projects
        .get_with_inherited_tasks(&project)?;
    let config = &project.config;
    let console = &session.console;

    // The dependencies roots that the project is a member of, for its
    // toolchains and its tasks' toolchains, placed like a run would
    let mut layout_builder = session.build_layout_graph().await?;
    layout_builder
        .place_project(workspace_graph.get_project(&project.id)?)
        .await?;

    let layout_graph = layout_builder.build();
    let memberships = layout_graph
        .bindings(&project.id)
        .iter()
        .filter_map(|binding| match &binding.placement {
            Placement::Root { index, role } => Some((binding, layout_graph.root(*index), *role)),
            _ => None,
        })
        .collect::<Vec<_>>();

    if args.json {
        console.out.write_line(json::format(
            &ProjectJson {
                project: &project,
                dependencies_roots: memberships
                    .iter()
                    .map(|(_, root, role)| DependenciesRootJson {
                        toolchain: &root.toolchain,
                        root: &root.root,
                        role: *role,
                    })
                    .collect(),
            },
            true,
        )?)?;

        return Ok(None);
    }

    let show_in_prod = !is_test_env();
    let dependencies_roots = memberships
        .iter()
        .map(|(binding, ..)| format_placement(&layout_graph, binding))
        .collect::<Vec<_>>();

    session.console.render(element! {
        Container {
            #(config.project.as_ref().map(|meta| {
                element! {
                    Section(title: meta.title.as_deref().unwrap_or("Metadata")) {
                        #(meta.description.as_ref().map(|description| {
                            element! {
                                View(margin_bottom: 1) {
                                    StyledText(
                                        content: description,
                                    )
                                }
                            }
                        }))
                        #(meta.channel.as_ref().map(|channel| {
                            element! {
                                Entry(
                                    name: "Channel",
                                    content: channel.to_string(),
                                )
                            }
                        }))
                        #(meta.owner.as_ref().map(|owner| {
                            element! {
                                Entry(
                                    name: "Owner",
                                    content: owner.to_string(),
                                )
                            }
                        }))
                        #(if meta.maintainers.is_empty() {
                            None
                        } else {
                            Some(element! {
                                Entry(
                                    name: "Maintainers",
                                    content: meta.maintainers.join(", "),
                                )
                            })
                        })
                        #(meta.metadata.iter().map(|(key, value)| {
                            element! {
                                 Entry(
                                    name: key.to_case(Case::Title),
                                    content: value.to_string(),
                                )
                            }
                        }))
                    }
                }
            }))

            Section(title: "About") {
                Entry(
                    name: "Project",
                    value: element! {
                        StyledText(
                            content: project.id.to_string(),
                            style: Style::Id
                        )
                    }.into_any()
                )
                #((!project.aliases.is_empty()).then(|| {
                    element! {
                        Entry(
                            name: if project.aliases.len() == 1 {
                                "Alias"
                            } else {
                                "Aliases"
                            },
                            content: project.aliases
                                .iter()
                                .map(|alias| alias.alias.clone())
                                .collect::<Vec<_>>()
                                .join(", "),
                        )
                    }
                }))
                Entry(
                    name: "Source",
                    value: element! {
                        StyledText(
                            content: project.source.to_string(),
                            style: Style::File
                        )
                    }.into_any()
                )
                #(show_in_prod.then(|| {
                    element! {
                        Entry(
                            name: "Root",
                            value: element! {
                                StyledText(
                                    content: project.root.to_string_lossy(),
                                    style: Style::Path
                                )
                            }.into_any()
                        )
                    }
                }))
                #((!dependencies_roots.is_empty()).then(|| {
                    element! {
                        Entry(
                            name: if dependencies_roots.len() == 1 {
                                "Toolchain"
                            } else {
                                "Toolchains"
                            }
                        ) {
                            List {
                                #(dependencies_roots.iter().map(|root| {
                                    element! {
                                        ListItem {
                                            StyledText(
                                                content: root,
                                            )
                                        }
                                    }
                                }))
                            }
                        }
                    }
                }))
                Entry(
                    name: "Language",
                    content: project.language.to_string(),
                )
                Entry(
                    name: "Stack",
                    content: project.stack.to_string(),
                )
                Entry(
                    name: "Layer",
                    content: project.layer.to_string(),
                )
                 Entry(
                    name: "Depends on",
                    no_children: project.dependencies.is_empty()
                ) {
                    List {
                        #(project.dependencies.iter().map(|dep| {
                            element! {
                                ListItem {
                                    StyledText(
                                        content: format!(
                                            "{} <mutedlight>({})</mutedlight>",
                                            dep.id,
                                            if let Some(via) = &dep.via {
                                                format!("{} via {via}", dep.scope)
                                            } else {
                                                dep.scope.to_string()
                                            },
                                        ),
                                        style: Style::Id
                                    )
                                }
                            }
                        }))
                    }
                }
            }

            Section(title: "Configuration") {
                #(project.inherited.as_ref().map(|inherited| {
                    element! {
                        Entry(
                            name: "Inherits from",
                            no_children: inherited.configs.is_empty()
                        ) {
                            List {
                                #(inherited.configs.keys().map(|layer| {
                                    element! {
                                        ListItem {
                                            StyledText(
                                                content: layer,
                                                style: Style::File
                                            )
                                        }
                                    }
                                }))
                            }
                        }
                    }
                }))
                Entry(
                    name: "Tags",
                    no_children: config.tags.is_empty()
                ) {
                    List {
                        #(config.tags.iter().map(|tag| {
                            element! {
                                ListItem {
                                    StyledText(
                                        content: tag.as_str(),
                                        style: Style::Id
                                    )
                                }
                            }
                        }))
                    }
                }
                Entry(
                    name: "Environment variables",
                    no_children: config.env.is_empty()
                ) {
                    Map {
                        #(config.env.iter().map(|(key, value)| {
                            element! {
                                MapItem(
                                    name: element! {
                                        StyledText(
                                            content: key,
                                            style: Style::Property
                                        )
                                    }.into_any(),
                                    value: element! {
                                        StyledText(
                                            content: value.as_deref().unwrap_or("(removed)"),
                                            style: Style::MutedLight
                                        )
                                    }.into_any(),
                                )
                            }
                        }))
                    }
                }
            }

            #((!project.file_groups.is_empty()).then(|| {
                element! {
                    Section(title: "File groups") {
                        #(project.file_groups.iter().map(|(id, group)| {
                            let mut files = vec![];
                            files.extend(&group.files);
                            files.extend(&group.globs);
                            files.sort();

                            element! {
                                Entry(name: id.as_str()) {
                                    List {
                                        #(files.into_iter().map(|file| {
                                            element! {
                                                ListItem {
                                                    StyledText(
                                                        content: file.as_str(),
                                                        style: Style::File
                                                    )
                                                }
                                            }
                                        }))
                                    }
                                }
                            }
                        }))
                    }
                }
            }))

            #((!project.tasks.is_empty() && !args.no_tasks).then(|| {
                element! {
                    Section(title: "Tasks") {
                        #(project.tasks.values().map(|task| {
                            element! {
                                Entry(name: task.id.as_str()) {
                                    View {
                                        StyledText(
                                            content: "› ",
                                            style: Style::Muted
                                        )
                                        StyledText(
                                            content: task.get_command_line(),
                                            style: Style::Shell
                                        )
                                    }
                                }
                            }
                        }))
                    }
                }
            }))
        }
    })?;

    Ok(None)
}
