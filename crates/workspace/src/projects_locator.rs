use crate::workspace_builder::WorkspaceBuilderContext;
use crate::workspace_builder_error::WorkspaceBuilderError;
use moon_common::path::{WorkspaceRelativePathBuf, is_root_level_source, to_virtual_string};
use moon_common::{Id, color};
use moon_config::WorkspaceProjectGlobFormat;
use starbase_utils::fs;
use starbase_utils::glob::{self, GlobWalkOptions};
use std::path::Path;
use tracing::{debug, instrument, warn};

fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.starts_with('.'))
        .unwrap_or_default()
}

/// Infer a project name from a source path, by using the name of
/// the project folder.
fn infer_project_id_and_source(
    path: &str,
    format: WorkspaceProjectGlobFormat,
) -> miette::Result<(Id, WorkspaceRelativePathBuf)> {
    let (id, source) = match format {
        WorkspaceProjectGlobFormat::DirName => {
            if let Some(index) = path.rfind('/') {
                (&path[index + 1..], path)
            } else {
                (path, path)
            }
        }
        WorkspaceProjectGlobFormat::SourcePath => (path, path),
    };

    Ok((
        Id::clean(id)?,
        WorkspaceRelativePathBuf::from(source.trim_start_matches("./")),
    ))
}

/// For each pattern in the globs list, glob the file system
/// for potential projects, and infer their name and source.
#[instrument(skip_all)]
pub fn locate_projects_with_globs<'glob, I, V>(
    context: &WorkspaceBuilderContext,
    globs: I,
    sources: &mut Vec<(Id, WorkspaceRelativePathBuf)>,
    format: WorkspaceProjectGlobFormat,
    validate_roots: bool,
) -> miette::Result<()>
where
    I: IntoIterator<Item = &'glob V>,
    V: AsRef<str> + 'glob,
{
    let mut locate_globs = vec![];
    let mut add_root_level = false;
    let has_root_level = sources
        .iter()
        .any(|(_, source)| is_root_level_source(source));

    // Root-level project has special handling
    for glob in globs.into_iter() {
        let glob = glob.as_ref();

        if glob == "." {
            add_root_level = true;
        } else {
            locate_globs.push(glob);
        }
    }

    // Glob for all other projects
    let config_names = context.config_loader.get_project_file_names();
    let mut potential_projects = glob::walk_fast_with_options(
        &context.workspace_root,
        locate_globs,
        GlobWalkOptions::default().log_results(),
    )?;

    potential_projects.sort();

    for mut project_root in potential_projects {
        // Follow symlinks once for both classification and root validation.
        let metadata = project_root.metadata().ok();

        // Remove trailing filename
        if metadata.as_ref().is_some_and(|meta| meta.is_file()) {
            let is_config_file = config_names.iter().any(|name| project_root.ends_with(name));

            project_root = project_root.parent().unwrap().to_owned();

            // Handle root-level project; only a moon config file marks the
            // workspace root as a project, otherwise globs like `*` would
            // create one for any matched root-level file
            if project_root == context.workspace_root {
                if is_config_file {
                    add_root_level = true;
                }

                continue;
            }
        }
        // Handle root-level project
        else if project_root == context.workspace_root {
            add_root_level = true;
            continue;
        }

        // Skip projects within hidden folders
        if is_hidden(&project_root) {
            debug!(
                path = ?project_root,
                "Received a project within a hidden folder. These are not supported through globs, but can be mapped explicitly with project sources!"
            );

            continue;
        }

        let project_source =
            to_virtual_string(project_root.strip_prefix(&context.workspace_root).unwrap())?;

        // Don't allow projects within the config directory
        if project_source.is_empty()
            || project_source.starts_with(".moon")
            || project_source.starts_with(".config/moon")
        {
            continue;
        }

        if let Some(vcs) = &context.vcs
            && vcs.is_ignored(&project_root)
        {
            warn!(
                source = project_source,
                "Found a project with source {}, but this path has been ignored by your VCS, skipping",
                color::file(&project_source)
            );

            continue;
        }

        // A glob may match a dangling symlink. Ignore excluded matches
        // above before reporting missing roots for a full cached build.
        if validate_roots && metadata.is_none() {
            return Err(WorkspaceBuilderError::MissingProjectAtSource(project_source).into());
        }

        sources.push(infer_project_id_and_source(&project_source, format)?);
    }

    if add_root_level && !has_root_level {
        sources.push((
            Id::clean(fs::file_name(&context.workspace_root))?,
            WorkspaceRelativePathBuf::from("."),
        ));
    }

    Ok(())
}
