use extism_pdk::*;
use moon_pdk_api::*;

#[plugin_fn]
pub fn register_extension(
    Json(input): Json<RegisterExtensionInput>,
) -> FnResult<Json<RegisterExtensionOutput>> {
    Ok(Json(RegisterExtensionOutput {
        name: input.id.to_string(),
        ..Default::default()
    }))
}

#[plugin_fn]
pub fn sync_project(Json(input): Json<SyncProjectInput>) -> FnResult<Json<SyncOutput>> {
    let mut output = SyncOutput::default();
    let mut op = Operation::new("sync-project-test")?;

    if input.project.id == "b" {
        output
            .changed_files
            .push(input.context.workspace_root.join("file-ext.txt"));
    }

    op.finish(OperationStatus::Passed);

    output.operations.push(op);
    output
        .operations
        .extend(create_failed_operations(&input.extension_config)?);

    Ok(Json(output))
}

#[plugin_fn]
pub fn sync_workspace(Json(input): Json<SyncWorkspaceInput>) -> FnResult<Json<SyncOutput>> {
    let mut output = SyncOutput::default();
    let mut op = Operation::new("sync-workspace-test")?;

    output
        .changed_files
        .push(input.context.workspace_root.join("file-ext.txt"));

    op.finish(OperationStatus::Passed);

    output.operations.push(op);
    output
        .operations
        .extend(create_failed_operations(&input.extension_config)?);

    Ok(Json(output))
}

// When configured with `failOperations`, fail an operation that has a fallback
// (without an error), and then an operation with an error
fn create_failed_operations(config: &json::Value) -> AnyResult<Vec<Operation>> {
    if !config
        .get("failOperations")
        .and_then(|value| value.as_bool())
        .unwrap_or_default()
    {
        return Ok(vec![]);
    }

    let (fallback, _) = Operation::track_with_fallback("fallback-test", || -> AnyResult<()> {
        Err(Error::msg("Fell back to something else"))
    })?;

    let (failure, _) = Operation::track_with_error("failure-test", || -> AnyResult<()> {
        Err(Error::msg("Something went wrong"))
    })?;

    Ok(vec![fallback, failure])
}
