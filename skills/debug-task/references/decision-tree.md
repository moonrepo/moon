# Decision tree: moon task diagnostics

A systematic walk-through for diagnosing any moon task issue. Start at the top and follow the
branches. Each leaf gives you the exact commands to run and what to fix.

---

## Does the task exist?

```bash
moon task <project>:<task> --json
```

If this returns an error or exit code 1, the task does not exist in that project.

### NO — task not found

**Check 1: Is it defined in the project config?**

Look in the project's config file (`moon.{json,jsonc,hcl,pkl,toml,yaml,yml}`) under `tasks:`.

```bash
# Read the project's config file directly
cat <project-root>/moon.yml  # or moon.json, moon.toml, etc.
```

Only the **first** `moon.*` file found in the project is loaded (in `yml`, `yaml`, `jsonc`, `json`,
`pkl`, `hcl`, `toml` order). If the project has more than one, tasks defined in the others don't
exist — merge them into one file.

**Check 2: Should it be inherited from global tasks?**

Global tasks live in `.moon/tasks/**/*`. Inheritance depends on `inheritedBy` conditions matching
the project's `toolchains`, `stack`, `layer`, `language`, or `tags` (project tags — distinct from
the per-task `tags`).

```bash
# See what the project's metadata looks like
moon project <project> --json
```

Compare the project against the `inheritedBy` conditions in the global task file. In the JSON,
project tags live under `.config.tags`, not at the top level. For languages, compare
`.config.language` — inheritance matches the **configured** language, so a language moon only
_detected_ (the top-level `.language`) doesn't satisfy `inheritedBy.languages`; set `language`
explicitly. Toolchains, on the other hand, match configured, inferred, and detected toolchains (and
the toolchains that those require), so they don't need to be declared.
`moon project <project> --json` also lists the configs the project inherited from
(`inherited.configs`), and which of them each task came from (`inherited.layers`).

Common inheritance failures:

- Project doesn't use the right toolchain (e.g., global task requires `toolchain: 'node'`, but the
  project neither configures nor is detected as using it)
- Multiple `inheritedBy` fields are defined and the project doesn't satisfy them all — every defined
  field must match (an implicit AND across fields). Explicit `and`/`or`/`not` clauses only exist for
  `tags` and `toolchains`; `languages`/`layers`/`stacks` are plain OR-lists. There's also a `files`
  condition (at least one of the listed project-relative files must exist). `order` isn't a
  condition — it only controls the order configs are inherited in.
- Project explicitly excludes the task via `workspace.inheritedTasks.exclude`
- Project renames the task via `workspace.inheritedTasks.rename`
- Project restricts inheritance with `workspace.inheritedTasks.include` — an allowlist of task IDs
  (when set, only those are inherited; `[]` inherits none)
- The user expected `:#tag` to match the task, but the task's own `tags` field is missing the tag —
  or `options.mergeTags: 'replace'` dropped inherited tags. See `config-mistakes.md` § Task tags and
  `#tag` targets.

**Check 3: Is the task ID spelled correctly?**

Task IDs support unicode alphanumeric characters plus `/`, `.`, `_`, and `-` (see `ID_PATTERN` in
the `starbase_id` crate for the full regex). A leading `@` is accepted by the ID pattern, but only
works for **project** IDs in targets — a task ID starting with `@` can be configured, but can't be
targeted (`moon run proj:@x` fails with an invalid target format error). Check for typos, especially
with similar names (e.g., `build` vs `buildApp`).

**Fix:** Add the task to the project config, fix the `inheritedBy` conditions, or correct the task
ID.

---

## Does the task execute?

```bash
moon run <project>:<task> --log debug --force
```

### NO — "nothing to do" or skipped

**Check 1: Was `--affected` used?**

`--affected` restricts execution to tasks whose inputs changed. In CI (or with an explicit
`--base`/`MOON_BASE`), that's compared against the base branch — or, in CI on the default branch
with no base or head, against the previous commit; **locally**, with no base or head, only
uncommitted working-tree changes count. If no inputs changed, the task is skipped entirely.

```bash
# Run without --affected to confirm (--force also runs tasks that aren't affected)
moon run <project>:<task> --force
```

Files matched only by `affectedOnly` inputs still make the task affected (they're just not hashed).

If `--affected` behaves oddly in CI, suspect a **shallow git clone**. There are two cases:

- **No explicit base** — moon detects the shallow checkout up front, warns "Detected a shallow
  checkout, unable to run Git commands to determine changed files", and **disables** affected
  filtering for `moon run`/`ci`/`exec` (so everything runs; `moon query … --affected` gets an empty
  list instead).
- **Explicit base** (`--base`, `MOON_BASE`, or a detected PR base) — moon warns that "changed files
  may be inaccurate" and diffs anyway. If the merge base can't be resolved, moon warns ("Unable to
  resolve a merge base between the base and head revisions…") and diffs directly against the base —
  which can include changes outside of the range.

Use a full clone (`fetch-depth: 0` with `actions/checkout`), or a blobless partial clone that keeps
history (`git clone --filter=blob:none`; with `actions/checkout`, `filter: 'blob:none'` together
with `fetch-depth: 0`).

A task is also affected when a task it depends on (via `deps`) is affected, up to `--affected-depth`
hops (`none`, `direct`, `deep`, or a number; defaults to `deep`). If a dependent task was expected
to run but didn't, check for a lowered `--affected-depth` (or `MOON_AFFECTED_DEPTH` in the
environment). The "Tracking affected tasks" step prints one reason per affected task — an
environment variable, else a file, else a dependency task (`affected by dependency task <target>`,
with `(N hops away)` when it's 2 or more hops away). It's printed with `--log debug`. Note that
`--affected-depth` never adds tasks that the target locators didn't match; to also run dependents of
the requested targets, pass `--dependents <DEPTH>`.

`moon ci` doesn't run the dependents of affected tasks that it didn't select itself (`--dependents`
defaults to `none` everywhere). If a dependent outside of the requested targets should run in CI,
pass `--dependents direct`, or add its target to the `moon ci` command. The `--query` option also
bounds the dependents that `--dependents` adds, so a dependent in a project that doesn't match the
query is never added.

The "Building action graph" step logs the affected depth, the dependents depth, and whether
dependencies are skipped, which is the quickest way to confirm what the command line (or an
execution plan's `affected.depth`, `graph.dependents`, and `graph.noDependencies`) resolved to.

**Check 2: Is `runInCI` blocking execution?**

```bash
moon task <project>:<task> --json
# Check options.runInCI and state.setRunInCi
```

If `state.setRunInCi` is `true`, `runInCI` was set explicitly in config, applied by a preset, or
forced off by `interactive: true`. If the key is **absent** (it's omitted from the JSON when false),
the value defaulted from the task type (build/test tasks run in CI, others don't) — and persistent
tasks default to off regardless of their type. `options.runInCI` is also omitted when it's the
default. See `config-mistakes.md` § `runInCI` variants for the full table of values and their
local/CI behavior.

**Check 3: Is the `os` option filtering this platform out?**

If `options.os` is set and doesn't match the current platform, the task is skipped before it's
hashed (its dependents still run). The debug log shows "Skipping task as it's for another operating
system".

```bash
moon task <project>:<task> --json
# Check options.os — values: 'linux', 'macos', 'windows'
```

**Check 4: Is the task a no-op?**

Tasks with command `noop`, `nop`, or `no-op` intentionally do nothing. moon recognizes these as
special no-operation commands.

```bash
moon task <project>:<task> --json
# If command is "noop"/"nop"/"no-op", the task is intentionally empty
```

**Check 5: Are there input changes?**

The task may be legitimately cached. Check if the hash matches a previous run:

```bash
# Look at the last run info
cat .moon/cache/states/<project>/<task>/lastRun.json
```

**Check 6: Did a `condition` check skip the task?**

If the task has one or more `condition` checks and **all** of them pass, moon intentionally skips
the task (the target ends in a `SkippedConditional` state). This is the inverse of a requirement —
passing conditions mean "already done, don't run."

```bash
moon task <project>:<task> --json          # inspect the `checks` array
moon run <project>:<task> --log debug --force 2>&1 | grep -i "condition"
# "Skipping task as all conditional checks have passed"  → skipped by condition
```

See `config-mistakes.md` § Task checks.

**Check 7: Is it a persistent task in CI, or in `moon check`?**

Persistent tasks never complete, so `moon ci` only runs them (with `runInCI` explicitly enabled) for
the tasks that depend on them, or when explicitly passed as a target — never because they're
affected. `moon check` likewise only runs them when another task depends on them, and exits with a
non-zero code when the checked projects have no build or test tasks at all.

```bash
moon task <project>:<task> --json
# Check options.persistent and options.runInCI
```

**Check 8: Is it a `cleanup` dep, or does it wait on a dep that failed?**

A `cleanup` dep is skipped when there's nothing to clean up (the task it cleans up after was
skipped, or hydrated from the cache), and never runs when the pipeline is interrupted by a signal. A
task with a `wait` dep is skipped when that dep already failed, or was skipped (other than by its
own `condition` checks, which count as complete), before the task started.

```bash
moon run <project>:<task> --log debug 2>&1 | grep -i "clean"
# "Skipping cleanup job, as there's nothing to clean up"  → expected skip
```

See `config-mistakes.md` § Task dep `type`.

**Fix:** Remove `--affected` if you want to force execution. Set `runInCI: 'always'` if the task
must always run in CI. Remove or change the `os` option if platform filtering is unwanted. Use
`--force` to bypass the cache. If a `condition` check is skipping the task, adjust or remove the
condition so it no longer passes.

### YES, but it shouldn't have — unexpectedly affected

**Check 1: Did a toolchain manifest or lockfile change?**

Tasks inherit an `affectedOnly` input for their toolchains' manifests and lockfiles (like
`.../{package.json,pnpm-lock.yaml}`), in the project root or any parent directory up to the
workspace root. A change to the root lockfile of a dependencies workspace therefore affects every
task that uses those toolchains. These inputs aren't hashed, so the tasks should hit the cache.

```bash
moon task <project>:<task> --json   # inspect inputGlobs for a `.../` glob with affectedOnly
```

**Check 2: Was it affected through a dependency?**

The "Tracking affected tasks" step (with `--log debug`) prints
`affected by dependency task <target>` when no environment variable or file affected the task
directly, with `(N hops away)` when it's 2 or more hops away. Lower `--affected-depth` (like
`direct` or `none`) to limit how far affected state propagates.

### NO — execution error

**Check 1: Is the command valid?**

```bash
moon task <project>:<task> --json
```

Look at the `command` and `args` fields. Is the binary installed and on PATH? Is the toolchain set
up correctly?

**Check 2: Is `command` used where `script` is needed?**

If the command contains `&&`, `|`, `>`, or other shell syntax, it must use `script` instead of
`command`. The `command` field only accepts a single binary.

**Check 3: Is the working directory correct?**

By default, tasks run from the project root. If `options.runFromWorkspaceRoot` is `true`, it runs
from the workspace root instead. Verify file paths in the command are relative to the correct
directory.

**Check 4: Is the toolchain providing the right version?**

```bash
moon run <project>:<task> --log debug --force 2>&1 | grep -i "toolchain\|version\|resolv"
```

**Check 5: Are environment variables correct?**

Use `MOON_DEBUG_PROCESS_ENV=true` with `--log debug` to log every variable moon sets on the command
(task `env`, plugin-injected and activated variables). Variables inherited from the shell aren't
shown — and a task's `env` value only applies when the shell doesn't already export that variable.
See `environment-debug.md` for all debug env vars and log levels.

Toolchains that have been setup also **activate their environment** when the command is built, which
can set variables (like `JAVA_HOME`) and prepend paths to `PATH`. They never override variables the
task already configures (but **do** override the same variables exported in the shell, and beat
`options.envFile` values). When a task has multiple toolchains, a toolchain's paths and variables
come before those of the toolchains it requires (so a configured `npm` wins over the one bundled
with Node.js), and otherwise the first one in the task's `toolchains` wins. If the wrong tool or
variable wins, check the order of the task's `toolchains`.

The environment is setup in the toolchain's **dependencies root** (like the root of a package
manager workspace). If a task runs with the wrong dependencies or virtual environment, check where
the project was placed:

```bash
moon layout-graph --info   # roots, their members, and diagnostics for unexpected placements
moon project <project>     # the dependencies roots the project belongs to, with its role
```

**Check 6: Is `timeout` or `onFailure` involved?**

Check `options.timeout` and `options.onFailure` in the JSON output. If `onFailure` is `allow`, the
task is still marked as failed, but the pipeline continues and moon's exit code ignores it (a "Task
… has failed, but is marked to allow failures, continuing pipeline" warning is logged) — check
stderr at `.moon/cache/states/<project>/<task>/stderr.log`. See `config-mistakes.md` for details on
both options.

**Check 7: Did a `requirement` or `fingerprint` check fail?**

`checks` run **before** the task. A `requirement` check that exits non-zero raises
`RequirementCheckFailed` ("Task X is unable to run as the requirement check `<script>` failed"), and
a `fingerprint` script that exits non-zero raises `FingerprintCheckFailed` ("Task X failed to run
fingerprint check `<script>`") during hashing — in both cases the task never executes. A check
script that fails to spawn at all is fatal for every check type, with the raw process error.

```bash
moon task <project>:<task> --json          # inspect the `checks` array
# Run the failing check script by hand to see why it exits non-zero
```

See `config-mistakes.md` § Task checks.

**Check 8: Is it a dependency cycle error at graph-build time?**

Project cycles are always a hard error, but they're validated **per dependency-scope partition**:
production scopes (`production`, `peer`) and development scopes (`development`, `build`, `root`) are
separate graphs, so a cycle that crosses the boundary (common in Go: prod dependency one way,
test-only dependency back) is valid and doesn't error.

If the error ("Unable to create project graph, adding a relationship from … would introduce a
cycle") names two projects, inspect their `dependsOn` scopes — breaking the cycle, or moving one
edge to a different scope so the cycle crosses the partition boundary, are the fixes. Task graph
cycles ("Unable to create task graph, …") and action graph cycles ("A dependency cycle has been
detected for …", or "Unable to create action graph, …", which describes the whole cycle) must be
broken in the tasks' `deps`.

**Check 9: Is it a dependency type error at task-build time?**

Invalid `cleanup`/`wait` relationships are rejected before anything runs: a persistent task as (or
with) a `cleanup` dep, a `wait` dep on an interactive task, a task depending on itself, or the same
dep with two different types. A **non-persistent** task with a `required` dep on a persistent task
errors too (`PersistentDepRequirement`, which suggests `type: 'wait'`) — though in CI-enabled tasks
the `runInCI` mismatch error usually fires first. See `config-mistakes.md` § Task builder validation
errors.

**Fix:** Switch `command` to `script` for shell syntax. Fix the binary path or toolchain. Correct
the working directory. If a check is failing, fix (or remove) the offending check script. See
`config-mistakes.md` for the full `command` vs `script` guide.

---

## Does the task produce correct results?

### NO — stale or incorrect output (cache problem)

**The output is from a previous run (stale cache):**

The task's `inputs` don't cover all files that affect the output. A source file changed but wasn't
in `inputs`, so the hash didn't change, and moon served the old cached output.

```bash
# Inspect what was hashed
moon hash <hash>

# Force a fresh run to confirm
moon run <project>:<task> --force
```

> See `cache-issues.md` for detailed cache diagnosis.

**The dep that changed has `cacheStrategy: 'ignored'`:**

Deps without outputs default to `cacheStrategy: 'ignored'`, so changes to them don't invalidate this
task. If you expected an upstream lint/test change to bust the cache, this is why. See
`cache-issues.md` § Dependency cache strategies.

**The changed file is an `affectedOnly` input:**

The file made the task affected, but isn't hashed, so the run hit the cache. Remove `affectedOnly`
from inputs whose contents change the task's results.

**Dependencies were skipped with `--no-dependencies`:**

`--no-dependencies` (or `graph.noDependencies` in an execution plan) doesn't insert dependency tasks
that weren't selected themselves, so a task can consume a dependency's stale or missing outputs.
Re-run without `--no-dependencies` to confirm.

**The output is missing files:**

The task's `outputs` don't cover all files the build produces. moon only archives and restores
what's declared in `outputs`.

```bash
moon task <project>:<task> --json
# Check outputFiles and outputGlobs
```

**Fix:** Expand `inputs` to cover all source files. Expand `outputs` to cover all build artifacts.
See `cache-issues.md` for the full diagnosis flow.

### NO — wrong configuration applied

The task config doesn't match what you expect because of inheritance.

```bash
# See the fully resolved config
moon task <project>:<task> --json

# See which config files contributed
moon project <project> --json
```

The project's `inherited.layers` field shows which global config files were merged for each task.
Check merge strategies (`mergeArgs`, `mergeChecks`, `mergeDeps`, `mergeEnv`, `mergeInputs`,
`mergeOutputs`, `mergeTags`, `mergeToolchains`, and the umbrella `merge` that sets them all) — every
one defaults to `append`. Also check the project's `taskOptions`, which sets defaults for every task
in the project.

> See `config-mistakes.md` for common inheritance bugs.

---

## Does the pipeline finish?

### NO — it keeps running after the task completed

**Check 1: Was a persistent task requested?** Persistent tasks (servers, watchers) never exit by
design — `moon run app:dev` runs until you stop it.

**Check 2: Is there a `wait` dep without a matching `cleanup`?** Waited-on deps are not stopped when
the task completes. A non-persistent one keeps the pipeline running until it exits; a persistent one
until moon is exited.

```bash
moon task <project>:<task>   # deps labeled "(wait)" and "(cleanup)"
```

**Check 3: Is a long-running task holding a `lock`?** A persistent or `wait` task holds its `lock`
for as long as it runs, so another task with the same lock waits forever. With a `file` lock,
another moon process in the workspace (like a `moon run` in another terminal) can hold it too.

```bash
moon run <project>:<task> --log debug 2>&1 | grep -i "task lock"
# "Waiting to acquire task lock" without "Acquired task lock" → still waiting
```

**Fix:** Add a `cleanup` dep that stops the waited-on task, and make sure the stopped process exits
successfully (handle `SIGTERM`) — otherwise it counts as a failure and fails the pipeline. Remove
the shared `lock` from long-running tasks. See `config-mistakes.md` § Task dep `type` and § `lock`
contention.

---

## Is the task slow?

### Check 1: Dependency chain bottleneck

```bash
moon action-graph <project>:<task> --dot
```

Visualize the graph and look for:

- Long serial chains where tasks could run in parallel.
- Tasks that don't need to depend on each other but do.
- Serial deps (`runDepsInParallel: false`) that could run in parallel.
- `SetupToolchain`, `SetupEnvironment`, and `InstallDependencies` actions that every task waits on.
  Check the run report (`.moon/cache/runReport.json`) for their duration before blaming the task.
  The `InstallDependencies` actions stay in the graph even when `pipeline.installDependencies`
  disables them (they're skipped when they run), while a toolchain without a tool or environment to
  setup (like `system`), or with its own `installDependencies` disabled, has no such action.

### Check 2: Cache, inputs, lock, or retries

```bash
moon task <project>:<task> --json
```

- **No cache?** Check `options.cache` — may be `false` or set by preset. See `cache-issues.md` for
  cache miss diagnosis.
- **Broad inputs?** Check `state.defaultInputs` — if `true`, the default `**/*` glob is hashing the
  entire project directory.
- **Lock?** Check `options.lock` — a shared lock serializes tasks. The time spent waiting is
  recorded as a `lock-acquisition` operation in the run report (`.moon/cache/runReport.json`). See
  `config-mistakes.md` § `lock` contention.
- **Retries?** Check `options.retryCount` — flaky tasks with retries multiply execution time.

**Fix:** Remove unnecessary `deps`, narrow `inputs`, ensure caching is enabled, review lock usage,
and investigate flaky tasks.

---

## Trace profiling for deep performance issues

For performance issues that aren't obvious from the action graph:

```bash
# Generate a trace profile
moon run <project>:<task> --dump --force

# This creates a .json trace file in the working directory
# Open it in Chrome DevTools: chrome://tracing
```

The trace shows exactly where time is spent — toolchain setup, dependency installation, hash
generation, process execution — with microsecond precision.
