use crate::output_archiver::OutputArchiver;
use crate::output_hydrater::HydrateFrom;
use crate::run_state::{TaskRunCacheState, TaskRunState};
use moon_app_context::AppContext;
use moon_cache::StorageOptions;
use moon_common::format_error_chain;
use moon_task::Task;
use moon_time::is_stale;
use tracing::{debug, warn};

pub fn is_task_cache_enabled(app_context: &AppContext, task: &Task) -> bool {
    // Without a VCS root (for example in a Docker container), disable caching.
    task.options.cache.is_enabled() && app_context.vcs.is_enabled()
}

/// Look up a task result without running the task or hydrating its outputs.
pub async fn lookup_task_cache(
    app_context: &AppContext,
    task: &Task,
    state: &TaskRunState,
    last_run: &TaskRunCacheState,
    archiver: &OutputArchiver<'_>,
    hash: &str,
) -> miette::Result<Option<HydrateFrom>> {
    let cache_engine = &app_context.cache_engine;

    debug!(
        task_target = task.target.as_str(),
        hash, "Checking if task has been cached using hash"
    );

    // If a lifetime has been configured, we need to check the last run and the archive
    // for staleness, and return a cache miss/skip
    let cache_lifetime = match &task.options.cache_lifetime {
        Some(lifetime) => Some(app_context.cache_engine.parse_lifetime(lifetime)?),
        None => None,
    };

    let is_cache_stale = || {
        if let Some(duration) = cache_lifetime
            && last_run.last_run_time > 0
            && is_stale(last_run.last_run_time, duration)
        {
            debug!(
                task_target = task.target.as_str(),
                hash,
                "Cache skip, a lifetime has been configured and the last run is stale, continuing run"
            );

            return true;
        }

        false
    };

    // If hash is the same as the previous build, we can simply abort!
    // However, ensure the outputs also exist, otherwise we should hydrate
    if last_run.exit_code == 0
        && last_run.hash == hash
        && archiver.has_previous_outputs_been_created(&last_run.output_globs_hash)?
    {
        if is_cache_stale() {
            return Ok(None);
        }

        debug!(
            task_target = task.target.as_str(),
            hash, "Hash matches previous run, reusing existing outputs"
        );

        return Ok(Some(HydrateFrom::PreviousOutput));
    }

    if !cache_engine.is_readable() {
        debug!(
            task_target = task.target.as_str(),
            hash, "Cache is not readable, continuing run"
        );

        return Ok(None);
    }

    // A previous run that failed doesn't prevent hydration, as failed runs
    // are never archived, so a manifest for this hash is always from a run
    // that passed. The previous run may have also been for a different hash!

    // Check if last run is stale
    if is_cache_stale() {
        return Ok(None);
    }

    // Then check the storage backends, but don't bubble up errors,
    // just treat them as cache misses
    if state.digest.is_valid() {
        match cache_engine
            .actions_storage
            .with_options(StorageOptions {
                include_local: state.local_cache_readable,
                include_remote: state.remote_cache_readable,
                ..Default::default()
            })
            .load_task_manifest(&state.digest)
            .await
        {
            Ok(Some(source)) => {
                // Like the last run, a stored manifest is checked against
                // the lifetime by its own age, as the last run may be for
                // another hash, or may have failed. Without a timestamp, or
                // with one in the future, the age is unknown, so it's fresh
                if let Some(duration) = cache_lifetime
                    && let Some(stored_at) = source.manifest.upload_completed_at
                    && stored_at.elapsed().is_ok_and(|elapsed| elapsed >= duration)
                {
                    debug!(
                        task_target = task.target.as_str(),
                        hash,
                        "Cache skip, a lifetime has been configured and the cached manifest is stale, continuing run"
                    );

                    return Ok(None);
                }

                return Ok(Some(HydrateFrom::Storage(Box::new(source))));
            }
            Ok(None) => {}
            Err(error) => {
                warn!(
                    task_target = task.target.as_str(),
                    hash,
                    error = format_error_chain(&error),
                    "Failed to check storage backends for a cached manifest, treating as a cache miss"
                );
            }
        }
    }

    debug!(
        task_target = task.target.as_str(),
        hash, "Cache miss, continuing run"
    );

    Ok(None)
}
