use extism_pdk::*;
use moon_common::Id;
use moon_pdk_api::AnyResult;
use moon_project::Project;
use moon_task::{Target, Task};
use rustc_hash::FxHashMap;
use serde::de::DeserializeOwned;

#[host_fn]
extern "ExtismHost" {
    fn load_project_by_id(id: String) -> Json<Project>;
    fn load_projects_by_id(ids: Json<Vec<String>>) -> Json<FxHashMap<Id, Project>>;
    fn load_task_by_target(target: String) -> Json<Task>;
    fn load_tasks_by_target(targets: Json<Vec<String>>) -> Json<FxHashMap<Target, Task>>;
    fn load_extension_config_by_id<T: DeserializeOwned>(extension_id: String) -> Json<T>;
    fn load_toolchain_config_by_id<T: DeserializeOwned>(
        toolchain_id: String,
        project_id: Option<String>,
    ) -> Json<T>;
}

/// Load a single project by ID.
pub fn load_project(id: impl AsRef<str>) -> AnyResult<Project> {
    let project = unsafe { load_project_by_id(id.as_ref().into())? };

    Ok(project.0)
}

/// Load multiple projects by ID.
pub fn load_projects<I, V>(ids: I) -> AnyResult<FxHashMap<Id, Project>>
where
    I: IntoIterator<Item = V>,
    V: AsRef<str>,
{
    let projects = unsafe {
        load_projects_by_id(Json::from(
            ids.into_iter()
                .map(|p| p.as_ref().to_owned())
                .collect::<Vec<_>>(),
        ))?
    };

    Ok(projects.0)
}

/// Load a single task by target.
pub fn load_task(target: impl AsRef<str>) -> AnyResult<Task> {
    let task = unsafe { load_task_by_target(target.as_ref().into())? };

    Ok(task.0)
}

/// Load multiple tasks by target.
pub fn load_tasks<I, V>(targets: I) -> AnyResult<FxHashMap<Target, Task>>
where
    I: IntoIterator<Item = V>,
    V: AsRef<str>,
{
    let tasks = unsafe {
        load_tasks_by_target(Json::from(
            targets
                .into_iter()
                .map(|p| p.as_ref().to_owned())
                .collect::<Vec<_>>(),
        ))?
    };

    Ok(tasks.0)
}

/// Load configuration for a extension by ID.
pub fn load_extension_config<T: DeserializeOwned>(extension_id: impl AsRef<str>) -> AnyResult<T> {
    let config = unsafe { load_extension_config_by_id(extension_id.as_ref().into())? };

    Ok(config.0)
}

/// Load configuration for a toolchain by ID.
pub fn load_toolchain_config<T: DeserializeOwned>(toolchain_id: impl AsRef<str>) -> AnyResult<T> {
    let config = unsafe { load_toolchain_config_by_id(toolchain_id.as_ref().into(), None)? };

    Ok(config.0)
}

/// Load project-level configuration for a toolchain by ID.
pub fn load_project_toolchain_config<T: DeserializeOwned>(
    project_id: impl AsRef<str>,
    toolchain_id: impl AsRef<str>,
) -> AnyResult<T> {
    let config = unsafe {
        load_toolchain_config_by_id(
            toolchain_id.as_ref().into(),
            Some(project_id.as_ref().into()),
        )?
    };

    Ok(config.0)
}

/// Load workspace-level or project-level configuration for a toolchain by ID,
/// depending on whether a project ID is provided.
pub fn load_project_or_workspace_toolchain_config<T: DeserializeOwned>(
    project_id: Option<impl AsRef<str>>,
    toolchain_id: impl AsRef<str>,
) -> AnyResult<T> {
    match project_id {
        Some(project_id) => load_project_toolchain_config(project_id, toolchain_id),
        None => load_toolchain_config(toolchain_id),
    }
}
