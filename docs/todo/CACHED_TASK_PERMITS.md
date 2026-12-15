# Cached tasks: check the cache before taking a concurrency permit

A plan for the second ask of [#2801](https://github.com/moonrepo/moon/issues/2801): a task whose
result is cached shouldn't need a concurrency permit, and should only take one when it must run its
command. Written on 2026-12-14 against `3.0-issues` at `9da78b2bb5`, plus the uncommitted fix for
the first ask (see [Current state](#current-state)). Code is referenced by file and function, as
line numbers drift.

Nothing here has been implemented.

## Status

As of 2026-12-14, on `3.0-issues`.

| Item                                                                                                 | Status   | Reasoning                                   |
| ---------------------------------------------------------------------------------------------------- | -------- | ------------------------------------------- |
| [1. Split a task job into a check and a run phase](#1-split-a-task-job-into-a-check-and-a-run-phase) | Not done | Not started.                                |
| [2. Request run permits from the dispatch loop](#2-request-run-permits-from-the-dispatch-loop)       | Not done | Not started. Depends on 1.                  |
| [3. Bound the check phase](#3-bound-the-check-phase)                                                 | Not done | Not started. Needs a decision on the limit. |
| [4. Report the wait](#4-report-the-wait)                                                             | Not done | Not started.                                |
| [5. Tests](#5-tests)                                                                                 | Not done | Not started.                                |
| [6. Changelog and docs](#6-changelog-and-docs)                                                       | Not done | Not started.                                |

## Problem

The report has a chain of 6 cached `high` priority builds and an `app:final` task, alongside 8 `low`
priority leaf tasks that each `sleep 8`, at `--concurrency 2`. `chain-2:build` was ready at 0.47s,
but waited 33.4s for a permit, while the rest of the chain took 0.3s. In CI, with about 1,700 tasks
at concurrency 8, the median permit wait was 7.4s, p90 23.9s, and the max 169.6s, and deep chains
started 7 to 10 minutes late.

The reporter asked for either of:

1. The ready job with the highest priority takes the next free permit.
2. Cache hits run without a permit (or with their own), until the cache check shows that the task
   must run.

## Current state

The first ask is fixed on `3.0-issues`:

- The dispatch loop (`ActionPipeline::dispatch_jobs` in
  `crates/action-pipeline/src/action_pipeline.rs`) takes a free permit before it asks
  `JobDispatcher::next(has_permit)` for a job, and hands it to that job. A freed permit goes to the
  ready job with the highest priority at that moment, instead of the job that queued first. Without
  a permit, only jobs that don't require one are dispatched (persistent jobs, and jobs that others
  only wait on to start).
- `ActionGraph::group_priorities` gives each node the highest priority of the nodes that depend on
  it, directly or transitively.

What remains: a `RunTask` job holds its permit for its whole run. `TaskRunner::internal_run`
(`crates/task-runner/src/task_runner.rs`) checks its dependencies, hashes (`hash`), hydrates
(`hydrate`, through `is_cached`), and only then runs its command (`execute`) and archives its
outputs (`archive`). Within a priority, jobs are chosen in topological order, so when every task has
the same priority, a cached chain waits for a free permit at every link, behind long running tasks
that hold all of them. A `priority` only helps tasks that are marked with it.

## Plan

### 1. Split a task job into a check and a run phase

- Dispatch a `RunTask` job without a run permit when it may be hydrated: caching is enabled
  (`TaskRunner::is_cache_enabled`), and it's not interactive or persistent. The dispatcher only has
  the node, so either add a flag to `RunTaskNode` when the graph is built, or dispatch every
  non-interactive `RunTask` job without one, and let the runner request one right away when caching
  is disabled.
- In `TaskRunner::internal_run`, request the run permit right before `execute`, when hydration
  failed, or when `ActionContext::should_always_run` skips it. There's a precedent: `execute`
  already waits for the task's `lock` inside the runner, and records it as an
  `Operation::lock_acquisition()`.
- `moon_task_runner` doesn't know about the pipeline, so the runner needs a way to request a permit,
  like a handle on `ActionContext`, or an argument passed through the `run_task` action
  (`crates/actions/src/actions/run_task.rs`), that resolves to a guard.

### 2. Request run permits from the dispatch loop

Permits mustn't be handed to runners in the order they ask, or this brings back the bug that the
first fix solved. The dispatch loop chooses instead:

- Runners send a request, like `(NodeIndex, oneshot::Sender<OwnedSemaphorePermit>)`, on a channel to
  the loop.
- When the loop holds a permit, it serves the pending request or the ready job
  (`JobDispatcher::next(true)`) with the highest priority, then by topological order. A request
  should probably win a tie, as its job has already done its check.
- When nothing can be dispatched, the loop waits on `job_handles.standard.join_next()`. It must also
  wake for a new request, with a `tokio::select!`.
- If the request's job was aborted while waiting, sending the permit fails, and the loop keeps it
  for the next job.
- A runner that's waiting for a permit must stop waiting when the pipeline is aborted or cancelled
  (`JobContext::is_aborted_or_cancelled`).

### 3. Bound the check phase

Hashing reads the task's inputs, and hydrating reads the local cache, or downloads from the remote
cache, and writes the outputs. That I/O is bounded by `--concurrency` today, and wouldn't be once
the check phase runs without a permit. Options:

- A second semaphore for the check phase, sized as a multiple of the concurrency, or by a new
  `pipeline` setting.
- Rely on existing limits, like the 100 permit semaphore of the HTTP remote cache
  (`crates/cache-remote/src/http_remote_storage.rs`). Local hashing and hydration would then be
  unbounded.

### 4. Report the wait

`Event::ActionStarted` is emitted in `crates/action-pipeline/src/action_runner.rs` before the task
hashes, so a task that waits for a run permit shows as started, and its duration includes the wait.
Record the wait as an operation (like the task lock's), so that run reports and `--summary` explain
it. The task `timeout` isn't affected, as it's started for each attempt in `TaskExecutor`
(`crates/task-runner/src/task_executor.rs`).

### 5. Tests

- A pipeline test in `crates/action-pipeline/tests/action_pipeline_test.rs`, at concurrency 1: run a
  chain of cacheable tasks to fill the cache, then run it again alongside a long running task, and
  assert that the chain is hydrated while the long task holds the only permit. The long task must
  work on every platform, like a task that waits for a file the test creates once the chain has
  completed, instead of `sleep`.
- Dispatcher tests in `crates/action-pipeline/src/job_dispatcher.rs`, for serving requests and ready
  jobs by priority.
- Task runner tests in `crates/task-runner/tests/task_runner_test.rs`: no permit is requested on a
  cache hit, one is requested before the command runs, and one is requested right away when caching
  is disabled.
- Run them with `WARPGATE_PLUGINS_DIR` pointing at the test WASM plugins, built from `wasm/`.

### 6. Changelog and docs

- A `CHANGELOG.md` entry under **Action pipeline**, for #2801.
- Update the `priority` section of `website/docs/config/project.mdx`, which describes the first fix,
  to say that a task only takes a slot once it must run its command, and say what `--concurrency`
  bounds.

## Rejected alternatives

- **A priority-ordered semaphore that runners wait on directly.** Tried first for #2801, and dropped
  in favor of choosing in the dispatch loop, which reuses the dispatcher's priority order. It would
  be a smaller change here, but it's a custom concurrency primitive, with cancellation edge cases (a
  permit handed to a waiter that's being dropped must be passed on).

## Limits and open questions

- Which limit bounds the check phase ([3](#3-bound-the-check-phase)).
- Whether other actions, like installing dependencies, should get the same split. They're `critical`
  already, so they're chosen first.
- Whether #2801 is closed once the first fix is released, with this plan tracking the rest, or stays
  open until this lands.
