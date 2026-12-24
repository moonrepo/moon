---
name: debug-task
description: >-
  Diagnose and fix moon tasks that are broken, misconfigured, or behaving unexpectedly. Use this
  skill when a moon task is failing, not running, skipped, hanging, producing stale or wrong output,
  cached when it shouldn't be, re-running every time, or missing outputs after a cache hit. Also
  covers pipeline hangs, tasks that only work in CI but not locally (or vice versa), tasks skipped
  or selected by --affected, --affected-depth, --dependents, or --no-dependencies, and task
  inheritance not applying to a project. Activate on any mention of "moon run" or "moon task"
  combined with a problem — errors, stale cache, missing outputs, wrong results, "nothing to do", or
  unexpected behavior. Also use for task options (persistent, runInCI, onFailure, envOverride,
  affectedFiles, lock, timeout, outputStyle, cacheLifetime), affectedOnly inputs, task checks,
  cleanup and wait dependencies, and project-level taskOptions. Not for creating new tasks, setting
  up workspaces, configuring toolchains, or learning moon concepts.
license: MIT
allowed-tools: Bash(moon:*) Read
compatibility: >-
  Requires moon >= 3.0.0 CLI installed and a configured moon workspace.
metadata:
  moon-version-min: '3.0.0'
  moon-version-tested: '3.0.0'
  category: 'debugging'
  ecosystem: 'moonrepo'
---

# moon task debugger

A workflow-oriented diagnostic skill for troubleshooting moon tasks. This is not a reference manual
— it guides you through a structured debugging flow so you can isolate the problem quickly.

For conceptual background, see the [moon documentation](https://titon.dev/moon/docs).

**Before you start:** Ask the user for the `<project>:<task>` target to debug. If they haven't
provided a specific target, prompt them for it — the diagnostic flow requires a concrete target to
inspect.

---

## Quick-start: 5-step diagnostic flow

Work through these steps in order. Most issues resolve by step 3.

### Step 1: Inspect the resolved task configuration

The first thing to check is whether the task is configured the way the user expects. moon merges
configuration from multiple sources (global tasks, project config, inheritance), so the resolved
result can surprise people.

```bash
# Show the fully resolved task config (with inheritance applied)
moon task <project>:<task>

# Machine-readable version for programmatic inspection
moon task <project>:<task> --json

# The project's inherited configs, toolchains, and dependencies roots
moon project <project> --json
```

> JSON output omits every field that is its default value, including most task `options` (like
> `cache`, `persistent`, and `runInCI`). A missing field means the default, not "unset".

**What to verify:**

- `command` vs `script` — if the command contains pipes (`|`), redirects (`>`), chained commands
  (`&&`), or complex syntax, it must use `script`, not `command`.
- `inputs` — are they too broad (`**/*` captures everything) or too narrow (missing source files)?
  Check `state.defaultInputs` (true = using default `**/*`) and `state.emptyInputs` (true =
  explicitly set to `[]`, or a task of the root-level project in a monorepo that configured no
  inputs). Inputs with `affectedOnly` only decide whether the task is affected, and are never
  hashed. Tasks (unless their inputs are `[]`) also inherit an `affectedOnly` parent traversal glob
  for their toolchains' manifests and lockfiles, like `.../{Cargo.lock,Cargo.toml}`.
- `outputs` — are they declared for build tasks? Missing outputs means the cache can never hydrate
  artifacts. Outputs also decide the **default `cacheStrategy`** of any task that depends on this
  one (see `deps`).
- `toolchains` — is the correct toolchain(s) assigned? An incorrect toolchain means wrong tool
  versions. Configured toolchains come first, followed by related ones (those they require, and
  enabled toolchains that require them, like `npm` for `node`), and the **first** is the primary
  (used by `$taskToolchain`). On `PATH`, a toolchain's executables (and activated environment) come
  before those of the toolchains it requires, so the configured `npm` wins over the one bundled with
  Node.js. The task's hash includes the version each toolchain **resolved** to (like `22.22.3`), not
  the configured one (like `~22`).
- `deps` — are task dependencies correct and complete? Each dep has a `type`: `required` (default,
  runs before and must pass), `cleanup` (runs _after_ the task, even when it fails), or `wait` (the
  task only waits for it to _start_). The human-readable `moon task` output labels the non-required
  ones, like `db:stop (cleanup)`. A `required` dep also has a `cacheStrategy` (`hash` / `ignored` /
  `outputs`) that controls whether it contributes to this task's hash: when omitted, it's `hash` if
  the dep declares outputs, else `ignored`.
- `options` — check `persistent`, `runInCI`, `cache`, `affectedFiles`, `lock`, `timeout`,
  `retryCount`, `onFailure`, `envOverride`, `outputStyle`, and `os`.
- `env` — environment variables can also be inherited from a **workspace-level `env`** in
  `.moon/tasks/**/*` (merged into the project's `env`, project wins), and the project can change the
  merge behavior via `workspace.mergeStrategies.env`. Toolchains that have been setup can also
  **activate their environment** (like `JAVA_HOME`), which sets variables the task config never
  mentions — but never overrides variables the task already configures. A task's `env` (and a dep's
  `env`) only applies when the variable **isn't already set in the shell**, unless
  `options.envOverride` is enabled.
- `checks` — shell scripts that run **before** the task. Their type determines the outcome: a
  `requirement` failing makes the task **fail**, all `condition` checks passing makes the task
  **skip**, and a `fingerprint` folds script output into the task hash. A surprising fail, skip, or
  cache invalidation often traces back to a check.
- `tags` — labels for grouping tasks. Affects targets like `:#quality` and MQL `taskTag` queries. If
  a task isn't matched by a `#tag` target you expected, check this list.
- `type` — an explicit `type` wins; otherwise `build` (has outputs), `run` (has a `preset`, or is
  persistent), else `test`. A persistent task with outputs is `build`.
- `preset` — `server` or `utility` apply multiple option defaults at once. Tasks named `dev`,
  `serve`, or `start` get the `server` preset automatically.
- `inherited` (from `moon project --json`) — `configs` lists the `.moon/tasks/**/*` configs the
  project inherited from, in merge order, and `layers` lists which of them each task came from.
  Other output, like `moon projects --json`, only has their paths in `inheritedFrom`.

**Red flags:**

- `command: 'eslint . && prettier --check .'` — shell syntax in `command` is a task build error
  (`task_builder::unsupported_command_syntax`). Use `script` instead.
- Empty `outputs` on a build task — cache will never restore artifacts.
- `inputs: ['**/*']` — too broad, cache invalidates on every change.
- A non-persistent task with a `required` dep on a `persistent` task — a hard error when tasks are
  built (`task_builder::dependency::persistent_requirement`). Use `type: 'wait'` to only wait for it
  to start — and since `wait` deps are still subject to the `runInCI` check (persistent and `server`
  preset tasks default to `runInCI: false`), also set `runInCI: true` on the persistent dep (or
  `'skip'` on it, or `false` on the dependent), otherwise it fails with
  `task_builder::dependency::run_in_ci_mismatch`.
- A `wait` dep with no `cleanup` dep that stops it — a waited-on task is never stopped for you, so a
  non-persistent one keeps the pipeline running until it exits, and a persistent one keeps it
  running until moon is exited.
- A `wait` dep on a task that has caching enabled — waited-on deps are started before the cache is
  checked, so on a cache hit the server starts and is then immediately stopped by its cleanup.
  Disable `cache` on tasks that wait on long-running deps.
- `command: 'noop'` or `nop` / `no-op` — the task is intentionally a no-op and does nothing. moon
  skips it.
- `runInCI: 'only'` — task runs in CI but NOT locally (common surprise).
- `runInCI: 'skip'` — task is skipped in CI but relationships remain valid.
- `os` set to a platform the user isn't on — the task is skipped (never hashed or cached), and its
  dependents still run. `moon task --json` shows `command: noop` with cleared args/outputs.
- `onFailure: allow` — the failure is still recorded and displayed, but the pipeline continues and
  moon exits successfully, so it's easy to miss. Other tasks can't depend on it, except as a
  `cleanup` dep (`task_builder::dependency::no_allowed_failures`).
- `onFailure: expect` — the task passes when its command fails, and fails with "was expected to
  fail, but it passed" once the underlying problem is fixed (remove the setting). It's never cached,
  exit codes 126/127 or a signal don't count as the expected failure, and it can't be combined with
  `persistent` (`task_builder::options::expect_failure_conflict`).
- A `lock` on a persistent or `wait` task — the lock is held until the task exits, so every other
  task with the same lock waits forever.
- A `condition` check present — the task will **skip** whenever all conditions pass. A task that
  "never runs" may have a condition that always passes.
- A `fingerprint` check present — its script output is hashed, so volatile output (timestamps,
  versions) causes cache misses on every run.

### Step 2: Run with maximum verbosity

If the config looks right, run the task with debug logging to see what moon is actually doing under
the hood.

```bash
# Debug-level logging with cache bypass (note: --force also runs tasks that aren't affected)
moon run <project>:<task> --log debug --force

# Deep debugging: reveal env vars and stdin passed to the process
MOON_DEBUG_PROCESS_ENV=true MOON_DEBUG_PROCESS_INPUT=true moon run <project>:<task> --log trace --force
```

**What to look for in the logs:**

- Toolchain resolution — is the right version of node/deno/bun/etc being used?
- Hash generation — what sources are being hashed?
- Affected status — is the task being skipped because it's "not affected"? `--force` runs tasks even
  when they're not affected, so drop it (and pass `--affected`) when diagnosing this. The "Tracking
  affected tasks" step prints one reason per affected task (an environment variable, a file, or a
  dependency task, with its hop count when it's 2 or more hops away).
- Graph selection — the "Building action graph" step logs the affected depth, the dependents depth,
  and whether dependencies are skipped (`--no-dependencies`).
- Locks — "Waiting to acquire task lock" without a following "Acquired task lock" means another task
  holds the `lock`.
- Process execution — what command is actually being spawned?

**Visualize the execution graph** to spot dependency issues:

```bash
moon action-graph <project>:<task> --dot   # DOT format
moon action-graph <project>:<task> --json  # JSON format
```

**Inspect the dependencies roots** (like a package manager workspace) that toolchains located, when
a task runs with the wrong dependencies, environment, or install:

```bash
moon layout-graph --info
```

> Always pass `--dot`, `--json`, or `--info` (layout graph only) as an agent. Without them, graph
> commands start a local web server and open a browser, and block until they're interrupted.

> For all graph commands and output formats, see `references/environment-debug.md`.

### Step 3: Inspect cache state

If the task runs but produces wrong results, or runs when it shouldn't, or doesn't run when it
should, the cache is the likely culprit.

```bash
# Inspect a hash fingerprint to see what inputs were hashed
moon hash <hash>

# Compare two hashes to see what changed between runs
moon hash <hash1> <hash2>

# Short-form hashes work too
moon hash 0b55b234 2388552f
```

The last hash of a task is in `.moon/cache/states/<project>/<task>/lastRun.json`. Hash fingerprints
are stored in the local objects store (`.moon/cache/objects`), so always read them through
`moon hash`. They're never shared with a remote cache or other worktrees, so a hash from CI logs has
no fingerprint locally. If it reports "Unable to find a hash fingerprint", run the task locally with
`--force` to generate one, or it was removed by `moon clean`.

> For cache file locations, hash interpretation, and the `--force` vs `--cache off` comparison, see
> `references/cache-issues.md`.

### Step 4: Diagnose the problem type

Use this table to jump to the right reference:

| Symptom                                                           | Likely cause                                                                                                                                                                                                                                                                                            | Quick check                                                                                      | Reference                         |
| ----------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------ | --------------------------------- |
| Task doesn't exist                                                | Inheritance not applied — check `inheritedBy` conditions in `.moon/tasks/**/*` against the project's `toolchains`, `language`, `stack`, `layer`, and `tags` (a detected-only language doesn't match `inheritedBy.languages`); or the task is in a second `moon.*` file, as only the first one is loaded | `moon project <project> --json` — inspect `inherited` and `tasks`                                | `references/config-mistakes.md`   |
| "Nothing to do"                                                   | `--affected` + no changes, `runInCI: false`, or `inheritedBy` mismatch (global task not inherited)                                                                                                                                                                                                      | Check flags, `options.runInCI`, and `inheritedBy`                                                | `references/decision-tree.md`     |
| `--affected` misses changed files (or runs everything)            | Shallow git clone in CI — with no base, moon warns "Detected a shallow checkout…" and disables affected (so everything runs); with an explicit base, diffs may be inaccurate                                                                                                                            | Check clone depth; use full history (`fetch-depth: 0`)                                           | `references/decision-tree.md`     |
| Task affected, but only a manifest or lockfile changed            | Tasks inherit an `affectedOnly` input for their toolchains' manifests and lockfiles, in the project or any parent directory. It's not hashed, so the task should hit the cache                                                                                                                          | `moon task <target> --json` — inspect `inputs`                                                   | `references/decision-tree.md`     |
| Dependent task doesn't run                                        | `--dependents` defaults to `none` (also in `moon ci`); pass `--dependents direct`, or request the target explicitly. A lowered `--affected-depth` can also stop a requested dependent from being affected                                                                                               | `moon run <target> --log debug` — look at "Building action graph"                                | `references/decision-tree.md`     |
| Task consumes stale dependency outputs                            | `--no-dependencies` (or `graph.noDependencies` in an execution plan) skipped dependency tasks that weren't selected themselves                                                                                                                                                                          | Check the command line and execution plan                                                        | `references/decision-tree.md`     |
| Task fails: "…is unable to run as the requirement check … failed" | A `requirement` check script exited non-zero (`task_runner::requirement_check_failed`); a failing `fingerprint` script also fails the task (`task_runner::hash_check_failed`)                                                                                                                           | `moon task <target> --json` — inspect `checks`                                                   | `references/config-mistakes.md`   |
| Task skipped, not affected/CI-related                             | All `condition` checks passed, so the task was intentionally skipped                                                                                                                                                                                                                                    | `moon run <target> --log debug` — look for "Skipping task as all conditional checks have passed" | `references/config-mistakes.md`   |
| Task skipped on one platform                                      | `options.os` doesn't include the current OS                                                                                                                                                                                                                                                             | `moon run <target> --log debug` — look for "Skipping task as it's for another operating system"  | `references/config-mistakes.md`   |
| Task errors on execution                                          | Wrong `command`/`script`, bad toolchain                                                                                                                                                                                                                                                                 | `moon run <target> --log debug`                                                                  | `references/config-mistakes.md`   |
| Stale cache (cached when it shouldn't be)                         | Inputs too narrow, an input marked `affectedOnly`, missing `env` vars, or dep `cacheStrategy: 'ignored'` (the default for deps without outputs)                                                                                                                                                         | `moon hash <hash>`                                                                               | `references/cache-issues.md`      |
| Cache miss (re-runs every time)                                   | Inputs too broad, volatile outputs, or dep `cacheStrategy: 'hash'` propagating upstream churn                                                                                                                                                                                                           | `moon hash <h1> <h2>`                                                                            | `references/cache-issues.md`      |
| Cache miss from a `fingerprint` check                             | A `fingerprint` check's script output is volatile (timestamps, PIDs), changing the hash every run                                                                                                                                                                                                       | `moon hash <h1> <h2>` — look for the check hash                                                  | `references/cache-issues.md`      |
| Remote cache misses between machines                              | The hash includes each toolchain's resolved version, so machines that resolve a partial version (like `~22`) differently get different hashes                                                                                                                                                           | `moon hash <h1> <h2>` — compare toolchain versions                                               | `references/cache-issues.md`      |
| Outputs not restored after cache hit                              | `outputs` misconfigured; or a daemon-side storage failure — with the daemon, outputs are archived and hydrated by it, failures are logged only by the daemon, and a failed hydrate becomes a silent cache miss                                                                                          | `moon daemon logs`; re-run with `MOON_DAEMON=false`                                              | `references/cache-issues.md`      |
| Task re-runs after remote cache errors                            | A transient HTTP remote cache error (like a `503`) failed to retrieve some blobs, so the run was treated as a cache miss; requests are retried `remote.cache.retryCount` times (default `3`)                                                                                                            | `moon run <target> --log debug` — look for "Failed to retrieve blobs"                            | `references/cache-issues.md`      |
| Env var has unexpected value                                      | Workspace-level `env` in `.moon/tasks/**/*` merged in, or `workspace.mergeStrategies.env` changed the merge behavior; or the variable is already set in the shell (a task's `env`, and `deps.*.env`, only applies when it isn't, unless `options.envOverride` is enabled)                               | `moon task <target> --json` — inspect `env`; `env \| grep <VAR>`                                 | `references/config-mistakes.md`   |
| Env var set that the config doesn't mention                       | A toolchain activated its environment (like `JAVA_HOME`)                                                                                                                                                                                                                                                | `MOON_DEBUG_PROCESS_ENV=true moon run <target> --log debug`                                      | `references/environment-debug.md` |
| Wrong dependencies or environment for a toolchain                 | The toolchain located a different dependencies root than expected (like a nested workspace), or the project overrides the toolchain's version                                                                                                                                                           | `moon layout-graph --info`; `moon project <project>` lists its roots                             | `references/environment-debug.md` |
| Cache behaves differently across git worktrees                    | `cache.sharedWorktreeCache` shares blobs and manifests via the base checkout's `.moon/cache`, while hash fingerprints and states stay per worktree                                                                                                                                                      | Check the setting and `MOON_CACHE_SHARED_WORKTREE_CACHE`                                         | `references/cache-issues.md`      |
| Build re-runs on every upstream input change                      | Dep using the default `cacheStrategy: 'hash'` (for deps with outputs) instead of `'outputs'`                                                                                                                                                                                                            | `moon task <target> --json` — inspect dep entries                                                | `references/cache-issues.md`      |
| Task not matched by `#tag` target                                 | Missing `tags` on the task, or `mergeTags` dropped them during inheritance                                                                                                                                                                                                                              | `moon task <target> --json` — check `tags`                                                       | `references/config-mistakes.md`   |
| Task hangs / pipeline stuck                                       | A `wait` dep that is never stopped by a `cleanup` dep, a persistent task that was requested (it runs until interrupted, by design), or a persistent/`wait` task holding a `lock` another task needs                                                                                                     | `moon action-graph <target> --dot`; `moon task <target>` for dep types                           | `references/config-mistakes.md`   |
| Lock contention / hang                                            | Tasks share the same `lock` (type, name, permits, and scope must all match); a persistent or `wait` task holding it never releases it. A `file` lock is also shared with other moon processes in the workspace, or in all worktrees of the repository with `scope: 'repository'`                        | Check `options.lock`; look for `.moon/cache/locks/task-<name>.lock`, or in `~/.moon/cache/locks` | `references/config-mistakes.md`   |
| Cleanup dep didn't run                                            | The task was hydrated from the cache or skipped (nothing to clean up), the pipeline was interrupted by a signal (Ctrl+C), or the cleanup has `runInCI` disabled                                                                                                                                         | `moon run <target> --log debug` — look for "nothing to clean up"                                 | `references/config-mistakes.md`   |
| Task can't reach a `wait` dep (connection refused)                | `wait` only waits for the dep to _start_, not to be _ready_                                                                                                                                                                                                                                             | Poll a health check before sending requests                                                      | `references/config-mistakes.md`   |
| Persistent task doesn't run in CI                                 | Persistent tasks default to `runInCI: false`; when enabled, they only run for the tasks that depend on them, or when explicitly targeted                                                                                                                                                                | `moon task <target> --json` — inspect `options.runInCI`                                          | `references/config-mistakes.md`   |
| Background process killed when the task ends early                | Tasks (and their checks) run in their own process group (Unix) or job object (Windows), so a timeout, an aborted pipeline, or a signal also terminates the processes they started                                                                                                                       | Run the process as its own `persistent` task                                                     | `references/config-mistakes.md`   |
| Output not displayed (or displayed when it shouldn't be)          | `outputStyle` applies to every target, including those passed on the command line; `--output-style` overrides it for every task                                                                                                                                                                         | Check `options.outputStyle` and the command line                                                 | `references/config-mistakes.md`   |
| `moon hash` can't find a fingerprint                              | Fingerprints are local only (never from CI or a remote cache), and `moon clean` removes old ones                                                                                                                                                                                                        | `moon run <target> --force`, then `moon hash` the new hash                                       | `references/cache-issues.md`      |
| Task is slow                                                      | Dep chain bottleneck, no parallelism                                                                                                                                                                                                                                                                    | `moon action-graph <target> --dot`                                                               | `references/decision-tree.md`     |
| Task does nothing (no-op)                                         | Command is `noop`/`nop`/`no-op`                                                                                                                                                                                                                                                                         | `moon task <target> --json`                                                                      | `references/config-mistakes.md`   |
| Task "fails silently"                                             | `onFailure: allow` — the task is still marked failed, but the pipeline continues and the exit code ignores it                                                                                                                                                                                           | Check `options.onFailure`                                                                        | `references/config-mistakes.md`   |
| Task fails: "…was expected to fail, but it passed"                | `options.onFailure` is `expect` and the command now succeeds, so the known failure was fixed (`task_runner::unexpected_pass`). Exit codes `126`/`127`, signals, and timeouts are not the expected failure (`task_runner::unexpected_failure`)                                                           | Remove `options.onFailure` (or fix the command if it exited `126`/`127`)                         | `references/config-mistakes.md`   |
| Task skipped locally                                              | `runInCI: 'only'` set                                                                                                                                                                                                                                                                                   | Check `options.runInCI`                                                                          | `references/config-mistakes.md`   |
| Task skipped in CI                                                | `runInCI: false` or `'skip'`                                                                                                                                                                                                                                                                            | Check `options.runInCI`                                                                          | `references/config-mistakes.md`   |
| Task times out                                                    | `timeout` option set too low                                                                                                                                                                                                                                                                            | Check `options.timeout`                                                                          | `references/config-mistakes.md`   |

### Step 5: Validate the fix

After making changes, verify the fix actually worked:

```bash
# Bypass cache to force a fresh run
moon run <project>:<task> --force

# Disable cache entirely (no reads OR writes)
moon run <project>:<task> --cache off

# Verify the resolved config reflects your changes
moon task <project>:<task> --json
```

**`--force` vs `--cache off`:**

- `--force` ignores existing cache but **writes** new cache after execution — and also runs tasks
  that aren't affected (affected files are still tracked and passed to tasks).
- `--cache off` disables caching entirely — no reads, no writes.

> For all cache modes, see `references/cache-issues.md`.

---

## Common mistakes at a glance

These are the issues that come up most often. For details and fixes, see
`references/config-mistakes.md`.

- **Shell syntax in `command`** — pipes, `&&`, redirects require `script`; moon rejects them as a
  task build error.
- **Missing `outputs` on build tasks** — cache can never hydrate artifacts.
- **Overly broad `inputs`** — `**/*` invalidates cache on every change; be specific.
- **`affectedOnly` on an input the task reads** — the input decides whether the task is affected,
  but isn't hashed, so changing it can still hit a stale cache.
- **Volatile outputs** — timestamps or absolute paths in build artifacts cause permanent cache
  misses.
- **Persistent task in `deps`** — a `required` dep on a persistent task is a hard error; tasks named
  `dev`/`start`/`serve` auto-get the `server` preset. Depend on it with `type: 'wait'`, enable
  `runInCI` on it (it defaults to off, and `wait` deps are still CI-checked), and pair it with a
  `cleanup` dep that stops it.
- **`--affected` vs `--force` confusion** — `--affected` restricts which tasks run; `--force`
  bypasses the cache **and** runs tasks that aren't affected, so `--force` overrides `--affected`
  (tasks run even when not affected, but still receive their affected files).
- **Expecting dependents to run** — `moon run`, `moon ci`, and the other run commands only add the
  dependents of the selected targets with `--dependents <depth>` (default `none`).
  `--affected-depth` only changes which of the selected tasks count as affected, and never adds
  tasks.
- **`onFailure: allow` hiding errors** — the failure is still recorded and displayed, but the
  pipeline continues and moon exits successfully; check stderr at
  `.moon/cache/states/<project>/<task>/stderr.log`.
- **`lock` contention** — a shared lock serializes tasks; a persistent (or `wait`) task holding a
  lock never releases it, so other tasks with that lock hang. Tasks only share a lock when its
  `type`, `name`, `permits`, and `scope` all match, so a mismatch in any of them creates a separate
  lock.
- **`runInCI: 'only'`** — task silently skips when run locally (most surprising variant).
- **Missing outputs change the dep `cacheStrategy`** — a dep without `outputs` defaults to
  `cacheStrategy: 'ignored'`, so downstream tasks don't invalidate on its changes; set
  `cacheStrategy: 'hash'` explicitly when they should.
- **MQL project fields on task queries** — the query is a positional argument
  (`moon query tasks "taskTag=quality"`; there's no `--query` flag on `moon query`). `projectTag=`
  and `tag=` (and other project fields, except `project=`) match **nothing** on task queries — use
  `taskTag=`, or the `--tags` flag (`moon query tasks --tags quality`), or query projects instead.
- **A `checks` script silently changes task behavior** — a `requirement` failing aborts the task, a
  passing `condition` skips it, and a `fingerprint` mixes script output into the hash. Inspect
  `checks` in `moon task <target> --json` when a task fails, skips, or re-runs for no obvious
  reason.
- **Shallow git clone breaks `--affected`** — with a shallow clone (depth 1) and no explicit base,
  moon warns "Detected a shallow checkout…" and disables affected filtering for `moon run`/`ci`/
  `exec`, so **everything runs** (`moon query … --affected` gets an empty list instead). With an
  explicit base (`--base`, `MOON_BASE`, or a detected PR base), it diffs anyway and the result may
  be inaccurate. Use a full clone (`fetch-depth: 0`), or a blobless partial clone with full history
  (`git clone --filter=blob:none`).
- **Daemon archiving/hydration failures are invisible in the main process** — the daemon is enabled
  by default (except in CI and non-development Docker containers), and it archives and hydrates task
  outputs. Its storage failures only appear in `moon daemon logs`. To rule the daemon out, re-run
  with `MOON_DAEMON=false` (or `daemon: false` in `.moon/workspace.*`). Also check the user's
  shell/CI for `MOON_CACHE_*` overrides that silently change cache behavior.
- **Workspace-level `env` is an inheritance layer** — `.moon/tasks/**/*` files can define `env`
  inherited by all matching projects. Project values win on conflict, unless
  `workspace.mergeStrategies.env` says otherwise (`append`, `prepend`, `preserve`, `replace`).
- **Multiple `moon.*` files in a project** — only the first one found is loaded (in `yml`, `yaml`,
  `jsonc`, `json`, `pkl`, `hcl`, `toml` order), so tasks in the others don't exist.
- **Expecting a `cleanup` dep to always run** — cleanups are skipped when there's nothing to clean
  up (the task was hydrated from the cache or skipped, and didn't start a `wait` dep), and they
  never run when the pipeline is interrupted by a signal like Ctrl+C.
- **`cleanup` and `wait` deps don't affect the cache** — they never contribute to the task's hash
  (their `cacheStrategy` can only be `ignored`), and they always run their command instead of being
  hydrated.
- **Persistent tasks run within the pipeline** — they start as soon as their own deps complete. In
  CI, they're skipped unless `runInCI` is explicitly enabled, and even then only run for their
  dependents or when explicitly targeted. `moon check` skips them unless another task depends on
  them.
- **Disabled installs still setup toolchains** — with `pipeline.installDependencies` disabled, the
  `InstallDependencies` actions are skipped, but toolchains are still setup and their environments
  are still activated for tasks.

---

## When to load references

Each reference file covers a specific problem domain in depth. Load them only when the diagnostic
flow points you there — don't load everything upfront.

| Reference                         | When to load                                                                                                                                                                                                             |
| --------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `references/decision-tree.md`     | When the symptom doesn't match the quick table above, or you need a systematic walk-through of all possibilities.                                                                                                        |
| `references/cache-issues.md`      | When the problem is clearly cache-related: unexpected hits, unexpected misses, outputs not restoring.                                                                                                                    |
| `references/config-mistakes.md`   | When the task config is wrong: command vs script, inheritance bugs, presets, persistent tasks, dependency types (`cleanup`/`wait`), affectedFiles, lock, timeout, retries, runInCI variants, onFailure, os, outputStyle. |
| `references/environment-debug.md` | When you need to go deeper with env vars, log levels, trace profiles, or inspection tools.                                                                                                                               |
