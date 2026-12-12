use crate::actions_error::ActionsError;
use convert_case::{Case, Casing};
use moon_action::{Action, ActionStatus, Operation};
use moon_pdk_api::{Operation as PluginOperation, OperationStatus, SyncOutput};
use moon_plugin::{CallResult, Plugin};
use moon_time::chrono::{DateTime, Local};
use std::path::PathBuf;
use std::sync::Arc;

pub fn convert_plugin_operation<P: Plugin>(
    plugin: &Arc<P>,
    base: PluginOperation,
) -> miette::Result<Operation> {
    let mut op = Operation::sync_operation(base.id.to_case(Case::Kebab))?;

    op.plugin = Some(plugin.get_id().to_owned());

    op.started_at = base
        .started_at
        .map(|ts| DateTime::<Local>::from(ts).naive_utc())
        .unwrap();

    op.finished_at = base
        .finished_at
        .map(|ts| DateTime::<Local>::from(ts).naive_utc());

    op.duration = base.duration;

    op.status = match base.status {
        OperationStatus::Pending => ActionStatus::Running,
        OperationStatus::Failed => ActionStatus::Failed,
        OperationStatus::Passed => ActionStatus::Passed,
    };

    if let Some(error) = base.error {
        op.error = Some(error);
        op.status = ActionStatus::Failed;
    }

    Ok(op)
}

pub fn convert_plugin_operations<P: Plugin>(
    plugin: &Arc<P>,
    base: Vec<PluginOperation>,
) -> miette::Result<Vec<Operation>> {
    let mut ops = vec![];

    for item in base {
        ops.push(convert_plugin_operation(plugin, item)?);
    }

    Ok(ops)
}

pub fn inherit_changed_files(op: &mut Operation, files: Vec<PathBuf>) {
    if let Some(meta) = op.get_file_state_mut() {
        meta.changed_files.extend(files);
    }
}

pub fn finalize_action_operations<P: Plugin>(
    action: &mut Action,
    plugin: &Arc<P>,
    mut op: Operation,
    plugin_ops: Vec<PluginOperation>,
    changed_files: Vec<PathBuf>,
) -> miette::Result<()> {
    op.plugin = Some(plugin.get_id().to_owned());

    if op.status == ActionStatus::Running {
        op.finish(ActionStatus::Passed);
    }

    // Inherit plugin operations
    action
        .operations
        .extend(convert_plugin_operations(plugin, plugin_ops)?);

    // Inherit changed files
    inherit_changed_files(&mut op, changed_files);

    action.operations.push(op);

    Ok(())
}

pub fn finalize_sync_operation<P: Plugin>(
    sync_result: CallResult<P, SyncOutput>,
) -> miette::Result<Operation> {
    // Add an operation for the overall sync
    let mut op = convert_plugin_operation(&sync_result.plugin, sync_result.operation)?;

    // Inherit plugin operations
    op.operations.extend(convert_plugin_operations(
        &sync_result.plugin,
        sync_result.output.operations,
    )?);

    // Inherit changed files
    inherit_changed_files(
        &mut op,
        sync_result
            .output
            .changed_files
            .into_iter()
            .map(|file| file.to_path_buf())
            .collect(),
    );

    // A failed operation fails the overall sync, while an operation's error
    // fails the action (in the action runner)
    if op
        .operations
        .iter()
        .any(|nested_op| nested_op.status == ActionStatus::Failed)
    {
        op.status = ActionStatus::Failed;
    }

    Ok(op)
}

/// Return an error for the first plugin operation that failed with an error,
/// checking an operation's nested operations before the next operation.
/// A failed operation without an error, like one with a fallback, is ignored.
pub fn check_plugin_operation_errors(operations: &[Operation]) -> miette::Result<()> {
    for op in operations {
        if op.status == ActionStatus::Failed
            && let (Some(plugin), Some(error)) = (&op.plugin, &op.error)
        {
            return Err(ActionsError::PluginOperationFailed {
                error: error.to_owned(),
                id: op.id.as_ref().map(|id| id.to_string()).unwrap_or_default(),
                plugin: plugin.to_string(),
            }
            .into());
        }

        check_plugin_operation_errors(&op.operations)?;
    }

    Ok(())
}
