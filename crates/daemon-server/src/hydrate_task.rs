use moon_app_context::AppContext;
use moon_cache_storage::TaskManifest;
use moon_config::Output;
use moon_hash::Digest;
use moon_workspace_graph::WorkspaceGraph;
use moon_workspace_graph::tasks::{Target, Task};
use starbase_utils::json::{self, JsonValue};
use std::sync::Arc;
use tonic::Status;

/// Find the task to hydrate outputs for in the daemon's workspace graph, so that
/// its existing outputs can be deleted.
///
/// The graph is loaded in the background, and is rebuilt a while after a config
/// file changes, so it may be missing the task, or have an outdated version of it.
/// Deleting the outputs of an outdated task could delete files that are no longer
/// outputs, so decline the request unless we're certain that the client has the
/// same outputs, in which case the client hydrates in-process instead.
pub async fn find_task_to_hydrate(
    app_context: &AppContext,
    workspace_graph: &WorkspaceGraph,
    target: &str,
    digest: &Digest,
    manifest: &TaskManifest,
) -> Result<Arc<Task>, Status> {
    let decline = |reason: &str| Status::failed_precondition(format!("{target}: {reason}"));

    let task = workspace_graph
        .get_task(
            &Target::parse(target).map_err(|error| Status::invalid_argument(error.to_string()))?,
        )
        .map_err(|_| decline("task does not exist in the daemon's workspace graph"))?;

    // The client's outputs are only known before expansion, and what these
    // expand to depends on more than the task, like the environment
    if task.outputs.iter().any(has_tokens) {
        return Err(decline("outputs contain tokens or variables"));
    }

    if !is_same_outputs(app_context, &task, digest)
        .await
        .map_err(|error| Status::unknown(error.to_string()))?
    {
        return Err(decline(
            "outputs are different in the daemon's workspace graph",
        ));
    }

    // Outputs are relative to the project, which may have been moved
    for path in manifest
        .files
        .iter()
        // Files without a digest are not restored
        .filter(|file| file.digest.is_some())
        .map(|file| &file.path)
        .chain(manifest.symlinks.iter().map(|link| &link.path))
    {
        if !task
            .is_output_path(path)
            .map_err(|error| Status::unknown(error.to_string()))?
        {
            return Err(decline(
                "files to restore are not outputs in the daemon's workspace graph",
            ));
        }
    }

    Ok(task)
}

fn has_tokens(output: &Output) -> bool {
    matches!(output, Output::TokenFunc(_) | Output::TokenVar(_)) || output.as_str().contains('$')
}

/// Compare the task's outputs to those in the hash fingerprint that the client
/// stored when it generated the hash, which is what the digest refers to.
async fn is_same_outputs(
    app_context: &AppContext,
    task: &Task,
    digest: &Digest,
) -> miette::Result<bool> {
    let Some(fingerprint) = app_context
        .cache_engine
        .objects_storage
        .load_hash_fingerprint(digest)
        .await?
    else {
        return Ok(false);
    };

    let Ok(JsonValue::Array(contents)) =
        json::serde_json::from_slice::<JsonValue>(&fingerprint.read_bytes()?)
    else {
        return Ok(false);
    };

    let target = json::json!(&task.target);
    let outputs = json::json!(&task.outputs);

    Ok(contents.iter().any(|content| {
        content.get("target") == Some(&target) && content.get("outputs") == Some(&outputs)
    }))
}
