# Cache issues: Diagnosis and fixes

moon's cache is powered by content-based hashing. Every task run generates a hash from multiple
sources (command, args, inputs, outputs, env, dependencies, toolchains, etc). If the hash matches a
previous run, moon skips execution and restores the cached output.

When the cache behaves unexpectedly, it's almost always because the inputs to the hash don't match
what you think they should.

---

## Table of contents

1. [Unexpected cache hit](#unexpected-cache-hit) — task uses stale results
2. [Unexpected cache miss](#unexpected-cache-miss) — task re-runs every time
3. [Outputs not restored](#outputs-not-restored) — cache hit but files missing
4. [Dependency cache strategies](#dependency-cache-strategies) — controlling how deps invalidate the
   hash
5. [Fingerprint checks in the hash](#fingerprint-checks-in-the-hash) — checks that fold script
   output into the hash
6. [Local cache layout](#local-cache-layout) — the content-addressable store, hash fingerprints, and
   the shared worktree cache
7. [Daemon-offloaded archiving & hydration](#daemon-offloaded-archiving--hydration) — background
   cache work and where its errors go
8. [Debugging tools](#debugging-tools) — commands for any cache issue

---

## Unexpected cache hit

**Symptom:** The task returns cached results when it should re-run. A source file changed, but moon
says "cached" and serves old output.

**Root cause:** The changed file isn't covered by the task's `inputs`.

### Diagnosis

```bash
# 1. Get the hash from the last run
cat .moon/cache/states/<project>/<task>/lastRun.json

# 2. Inspect what was included in the hash
moon hash <hash>
```

The hash fingerprint shows every source that contributed to the hash. If the file you changed isn't
listed, it's not in `inputs`.

> Hash fingerprints are stored locally in `.moon/cache/objects`, and are never shared through a
> remote cache, so a hash taken from CI logs has no fingerprint on your machine. If `moon hash`
> reports "Unable to find a hash fingerprint", run the task locally (with `--force` on a cache hit)
> to generate one. `moon clean` also removes fingerprints older than the cache lifetime.

### Common causes

**Inputs don't cover all relevant files:**

```yaml
# PROBLEM: only src/ is covered, but tests import from shared/
inputs:
  - 'src/**/*'

# FIX: add the missing directory
inputs:
  - 'src/**/*'
  - 'shared/**/*'
```

**The input is marked `affectedOnly`:**

An `affectedOnly` input only decides whether the task is affected, and is excluded from the task's
hash and affected files. A change to it makes the task run under `--affected`, but the run can still
hit the cache. Remove `affectedOnly` from inputs whose contents change the task's results.

```yaml
inputs:
  # Only used to determine whether the task is affected, never hashed
  - file: 'CHANGELOG.md'
    affectedOnly: true
```

The manifest and lockfile inputs that tasks inherit from their toolchains (like
`.../{package.json,package-lock.json}`) are `affectedOnly` too. Dependency changes still reach the
hash through the toolchain layer (see "Lockfile and dependency changes" below).

**Undeclared task dependency:**

If task A depends on the output of task B, but `deps` doesn't include B, then B's outputs won't be
factored into A's hash.

```yaml
# FIX: declare the dependency
tasks:
  build-app:
    command: 'vite build'
    deps:
      - 'shared-lib:build'
```

**Dependency declared but `cacheStrategy` is `'ignored'`:**

When a dep doesn't declare outputs, its `cacheStrategy` defaults to `ignored`, meaning the dep's
hash doesn't contribute to this task. If you have a build task depending on a `lint` or `test` task
(neither of which declares outputs) and expect lint/test changes to invalidate the build, they
**won't**. Opt in explicitly:

```yaml
tasks:
  build:
    command: 'vite build'
    deps:
      - target: '~:lint'
        cacheStrategy: 'hash'
```

See [Dependency cache strategies](#dependency-cache-strategies) for the full picture.

**The dep that changed is a `cleanup` or `wait` dep:**

`cleanup` and `wait` deps never contribute to the task's hash, as they don't complete before the
task runs — their `cacheStrategy` can only be `ignored`. Changing a server that the task waits on
won't invalidate the task. If the task's results depend on it, track its source files in the task's
`inputs`, or make it a `required` dep.

**Environment variable not included:**

If the task's behavior changes based on an env var (like `NODE_ENV`), but that var isn't declared in
the task's `env` config, it won't affect the hash.

```yaml
# FIX: declare env vars that affect the output
tasks:
  build:
    command: 'vite build'
    env:
      NODE_ENV: 'production'
```

Alternatively, you can track an env var in `inputs` using the `$` prefix:

```yaml
inputs:
  - 'src/**/*'
  - '$NODE_ENV'
```

**No `cacheLifetime` for results that go stale over time:**

Without `options.cacheLifetime`, an entry hits for as long as it exists in the cache. Set it for
tasks whose results depend on time or external state, and an expired entry is skipped (a debug log
starting with "Cache skip, a lifetime has been configured"), so the task runs again.

### Quick fix

```bash
# Force a fresh run to confirm the problem is cache-related
moon run <project>:<task> --force
```

If `--force` produces the correct output, the cache is stale. Expand inputs to cover the missing
files.

---

## Unexpected cache miss

**Symptom:** The task re-runs from scratch every time, even though nothing meaningful changed. You
never see "cached" in the output.

**Root cause:** Something in the hash changes on every run — usually the inputs are too broad, or
they pick up files that are regenerated on every run.

### Diagnosis

```bash
# 1. Run the task twice
moon run <project>:<task> --force
moon run <project>:<task>

# 2. Get both hashes
cat .moon/cache/states/<project>/<task>/lastRun.json
# Note: you need hashes from two consecutive runs

# 3. Diff the hashes to see what changed
moon hash <hash1> <hash2>
```

The diff highlights exactly which fields differ between runs. This tells you what's causing the
cache miss.

### Common causes

**Inputs too broad:**

With the default `hasher.walkStrategy: 'vcs'`, glob inputs only see files that git lists (tracked,
plus untracked files that aren't ignored). With `walkStrategy: 'glob'` (or without a VCS), the file
system is walked instead, and only a few paths are excluded. See "Unexpected files in the hash
fingerprint" below.

```yaml
# PROBLEM: **/* matches too many irrelevant files in the project directory
inputs:
  - '**/*'

# FIX: be specific
inputs:
  - 'src/**/*'
  - 'package.json'
  - 'tsconfig.json'
```

**Generated files that match `inputs`, but aren't declared as `outputs`:**

A task's own declared `outputs` are excluded from its inputs, and their contents never go into its
own hash (only the configured output paths do). But files the task (or another task) regenerates on
every run — timestamps in generated files, sourcemaps with absolute paths, build manifests with
dates — cause the hash to differ when they match `inputs` without being declared as `outputs`.
Likewise, an upstream dep's volatile outputs propagate when consumed through
`cacheStrategy: 'outputs'`.

**Lockfile and dependency changes:**

If `package-lock.json`, `yarn.lock`, etc, is in `inputs` (without `affectedOnly`), any change to it
invalidates the cache. But even when it's not, the toolchain layer hashes the project's manifest
dependencies — with versions resolved from the lockfile when `hasher.optimization` is `'accuracy'`
(the default) — so a dependency bump still invalidates tasks. `hasher.optimization: 'performance'`
skips parsing the lockfile.

**The hash differs between machines (remote cache misses):**

A task's hash includes the version that each of its toolchains **resolved** to when it was setup
(like `22.22.3`), not the configured version (like `~22`). Machines that resolve a partial version
or an alias differently (like a newer patch on CI) get different hashes, and don't share remote
cache entries. Pin the toolchain to a full version in `.moon/toolchains.*` or `.prototools`. As
fingerprints are local, run `moon hash <hash>` on each machine and compare the toolchain versions to
confirm.

**Remote cache request failures** (HTTP API):

With an HTTP remote cache, a transient error (like a `503` from a CDN under load) can fail to
retrieve some blobs. moon then tries the other storage backends (like the local cache), and when the
outputs still can't be fully retrieved, it treats the run as a **cache miss** and re-runs the task,
without an error. The debug log shows "Failed to retrieve blobs, will attempt to retrieve remaining
from other storage backends" (with the HTTP status), followed by "Failed to hydrate task manifest as
some blobs were missing". Requests that fail with a transient error (connection failure, timeout,
`5xx`, `408`, or `429`) are retried with exponential backoff, up to `remote.cache.retryCount` times
(default `3`, `0` disables). If failures persist, raise the count, or check the remote service. A
host that's unreachable while connecting disables the remote cache for that run, with a warning.
Retries don't apply to the gRPC API.

**The task is used as a `cleanup` or `wait` dep:**

A task that's ran as a `cleanup` or `wait` dep always runs its command and is never hydrated from
the cache, since the task depending on it relies on it actually running (like starting a server).
This is by design, not a cache miss.

**A `fingerprint` check with volatile output:**

If the task has a `fingerprint` check, the script's output is folded into the hash on every run. If
that output changes each time (a timestamp, PID, random value, or a rapidly-changing version), the
hash changes and the cache always misses. See
[Fingerprint checks in the hash](#fingerprint-checks-in-the-hash).

**Unexpected files in the hash fingerprint:**

Whether `.gitignore` applies depends on how the inputs were collected:

- **Default (`hasher.walkStrategy: 'vcs'`)** — glob inputs are collected from the git index and
  working tree (the same files as `git ls-files --cached --others --exclude-standard`) for the
  directories they cover, so **untracked ignored files are excluded**. This applies to every glob
  input: project-relative, workspace-relative (`/`-prefixed), and those of root-level projects.
  `.gitignore` does _not_ help for tracked files, or for explicitly listed file inputs.
- **`walkStrategy: 'glob'`** — the file system is walked, and files that match the **root**
  `.gitignore`, or are within a directory that does, are excluded, even when they're tracked. Nested
  `.gitignore` files are not consulted, and explicitly listed file inputs are always hashed.
- **Without a VCS** — the file system is walked, and `.gitignore` is **not** consulted. With both
  this and `walkStrategy: 'glob'`, only `.git`/`.svn` directories and `.DS_Store` files (at any
  depth), and a `node_modules` directory directly in the directory that the glob starts from, are
  otherwise excluded (`node_modules` nested deeper are NOT).

In all cases, task outputs are excluded from their own inputs, and everything else must be handled
by narrowing `inputs` or adding patterns to the workspace `hasher.ignorePatterns` setting. File
contents are always hashed by moon itself, never through git.

### Quick fix

```bash
# Narrow inputs to only the files that matter
# Exclude volatile outputs
# Use moon hash diff to pinpoint the changing field
```

---

## Outputs not restored

**Symptom:** moon says "cached" (cache hit), but the expected output files don't appear in the
project directory.

**Root cause:** The `outputs` configuration doesn't match the actual files the task produces, or the
cached outputs are missing.

### Diagnosis

```bash
# 1. Verify the outputs config
moon task <project>:<task> --json
# Check outputFiles and outputGlobs

# 2. Watch the hydration step
moon run <project>:<task> --log debug
# Look for "Hydrating task outputs from local cache" (or remote), "Did not hydrate",
# or "Hash matches previous run, reusing existing outputs"
```

Task outputs are stored in the local content-addressable store (`.moon/cache/manifests` and
`.moon/cache/blobs`), not as per-hash archives, so they can't be listed or extracted by hash. See
[Local cache layout](#local-cache-layout).

When the hash matches the task's last (successful) run, and its output files still exist (and match
the output globs and optional files of that run), moon reuses them as-is instead of hydrating. An
output that was modified, but still exists, is **not** restored in that case — re-run with
`--force`.

### Common causes

**Outputs misconfigured — path relativity:**

Output paths can be project-relative or workspace-relative. By default they are project-relative,
but you can use workspace-relative paths directly in the `outputs` config. If the build tool writes
to an unexpected location, the paths won't match.

```yaml
# PROBLEM: build writes to <workspace>/dist, not <project>/dist
outputs:
  - 'dist' # relative to project root

# FIX: adjust the path or the build tool's output directory
```

**Glob outputs + extra files:**

If `outputs` uses a glob like `dist/**/*`, and the build produces files outside that glob, those
files won't be archived. On hydration, only the archived files are restored.

**Cached outputs don't exist:**

If the task has never completed successfully with caching enabled, there's nothing to restore. This
happens when:

- The task was previously run with `--cache off`
- The task errored on the run that generated this hash
- The cache was cleaned (`moon clean`)
- `cache.cas.maxSize` evicted it — least-recently-used. Eviction only runs during garbage collection
  (`moon clean`, or the post-pipeline cleanup when a daemon is connected and
  `pipeline.autoCleanCache` is enabled, the default), never at write time.
- A daemon-side archive failure — archiving through the daemon is fire-and-forget, so a failed
  archive stores nothing and the only evidence is in the daemon's server logs.

**Daemon errors are swallowed:**

When the daemon is running, archiving and hydration go through it. Storage failures inside the
daemon aren't surfaced: a daemon-side hydrate failure is reported back as "nothing cached", so the
task silently re-runs (an unexpected cache miss) instead of erroring — the real cause only exists in
the daemon's server logs. See
[Daemon-offloaded archiving & hydration](#daemon-offloaded-archiving--hydration).

### Quick fix

```bash
# 1. Force a successful run, which writes new cached outputs
moon run <project>:<task> --force

# 2. Remove the outputs, so they can't be reused as-is
rm -rf <project>/dist  # or whatever the output directory is

# 3. Run again without --force to test hydration
moon run <project>:<task> --log debug

# 4. Check if output files appeared
ls <project>/dist/
```

---

## Dependency cache strategies

Each `required` entry in `deps` can declare a `cacheStrategy` that controls how that dep contributes
to the current task's cache hash:

| Strategy    | Effect on this task's hash                                                                                           | Use when                                                       |
| ----------- | -------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------- |
| `'hash'`    | Mixes in the dep's full hash. Any change to the dep (inputs, command, args, env) invalidates this task.              | You want any upstream change to force a rebuild.               |
| `'ignored'` | Dep is a sequencing edge only; its changes never invalidate this task.                                               | The dep produces no artifact you care about (e.g. lint, test). |
| `'outputs'` | Mixes in the dep's output files instead of its hash. This task is only invalidated when upstream **outputs** change. | Build tasks that consume a dep's artifacts but not its source. |

### The default

When `cacheStrategy` is omitted, the effective default is chosen based on whether the dep declares
outputs:

- Dep **with** outputs → defaults to `'hash'`.
- Dep **without** outputs → defaults to `'ignored'`.

So tasks that depend on output-less tasks (lint, test, typecheck, etc.) are not invalidated by them,
which is usually correct, but can surprise you if you expect lint/test churn to invalidate
downstream tasks.

### Diagnosis

```bash
# Inspect the resolved deps and their cacheStrategy
moon task <project>:<task> --json
```

Each entry under `deps` shows its resolved `cacheStrategy`. If you didn't set it, the field reflects
the default chosen for you.

Only `required` deps (the default `type`) can use `hash` or `outputs`. `cleanup` and `wait` deps
don't complete before the task runs, so they're always `ignored`, and configuring another strategy
is a validation error.

Mechanism note for `'outputs'`: the dep's output files and globs are injected into the consuming
task's **inputs** by the expander (the hash itself only records a marker for the strategy). So in
`moon hash` output, an upstream's `dist/` files showing up as this task's inputs is expected, not a
config bug.

### Common surprises

**A build task no longer rebuilds when upstream source changes**

The upstream task lost its `outputs` declaration, so the dep silently switched from `hash` to
`ignored`. Re-declare outputs on the upstream task or explicitly set `cacheStrategy: 'hash'`.

**A build task rebuilds even when only an upstream's source comments changed**

The upstream is contributing its full hash. Switch the dep to `cacheStrategy: 'outputs'` so only
output-file changes invalidate this task:

```yaml
tasks:
  build:
    command: 'webpack'
    deps:
      - target: '^:build'
        cacheStrategy: 'outputs'
```

**Build not invalidated by a `test` dep**

You declared `deps: ['~:test']` on a build task expecting test changes to invalidate it. As `test`
has no outputs, the dep is `ignored` by default. Set `cacheStrategy: 'hash'` explicitly if you need
it.

---

## Fingerprint checks in the hash

A task's `checks` can include one or more `fingerprint` entries. Unlike `requirement` and
`condition` checks (which gate or skip a task), a `fingerprint` check always runs and folds its
script output into the task's cache hash. This lets you invalidate the cache based on **external
state** that isn't captured by `inputs` — for example, a compiler version or a remote API's schema.

```yaml
tasks:
  build:
    command: 'cargo build'
    checks:
      - check: 'fingerprint'
        script: 'rustc --version'
        # What portion of the run to hash:
        #   true (default) → all output   'exit-code' → just the code
        #   'stdout' → stdout only         'stderr' → stderr only
        hash: 'stdout'
```

### Symptom: cache misses on every run after adding a fingerprint

The fingerprint script's output is volatile. `rustc --version` is stable; `date` or a build
timestamp is not. Anything non-deterministic in the hashed portion changes the hash each run.

**Diagnosis:**

```bash
# Diff two consecutive runs — the fingerprint check contributes to the hash fingerprint
moon run <project>:<task> --force
moon hash <hash1> <hash2>
```

If the differing field corresponds to a check, the fingerprint output is the cause.

**Fixes:**

- Narrow what's hashed with the `hash` field — `hash: 'exit-code'` ignores volatile stdout/stderr.
- Make the script deterministic (print only a stable version string, not a timestamp).
- Remove the fingerprint if the external state doesn't actually affect the output.

### Symptom: a fingerprint check aborts the task

If the fingerprint script exits **non-zero**, moon raises `FingerprintCheckFailed`
(`task_runner::hash_check_failed`) during hash generation and the task does not run. A script that
fails to spawn at all is also fatal, but the underlying process error propagates as-is instead of
that variant. Run the script manually to debug it.

One exception: a fingerprint script that hits the task's `options.timeout` is **silently non-fatal**
— the attempt is marked timed-out and contributes _nothing_ to the hash, so the hash quietly loses
that content instead of erroring.

> Fingerprint checks run during hash generation, which happens on **every** run — even on cache
> hits, and even when the task's cache is disabled. Setting `hash: false` still runs the script but
> hashes nothing. For the gating/skipping check types (`requirement`, `condition`), see
> [config-mistakes.md § Task checks](./config-mistakes.md#task-checks).

---

## Local cache layout

Everything lives under `.moon/cache` in the workspace root. The directories that matter for cache
debugging:

| Path                                          | Contents                                                                                                | Shared with worktrees |
| --------------------------------------------- | ------------------------------------------------------------------------------------------------------- | --------------------- |
| `blobs/`                                      | Content-addressable blobs: task output files, and the cached workspace graph                            | Yes, when enabled     |
| `manifests/`                                  | Content-addressable manifests that list the blobs (and stdout/stderr) of each cached task run           | Yes, when enabled     |
| `objects/`                                    | Hash fingerprints (read with `moon hash`), and the workspace graph, VCS hooks, and version check states | No                    |
| `states/<project>/snapshot.json`              | The project's resolved config and tasks                                                                 | No                    |
| `states/<project>/<task>/lastRun.json`        | The last run's `hash`, `exitCode`, time, and output globs hash                                          | No                    |
| `states/<project>/<task>/{stdout,stderr}.log` | The last run's output                                                                                   | No                    |
| `locks/`                                      | Lock files, including `task-<name>.lock` for `file` task locks                                          | No                    |

The stores are prefix-sharded by hash (e.g. `blobs/ab/cdef1234…`), and contain raw content-addressed
files, not archives.

**What to check:**

- If `cache.cas.maxSize` is set (e.g. `'10gb'`), least-recently-used outputs are **evicted** when
  the limit is exceeded — a missing entry may simply have been evicted. Eviction only happens during
  garbage collection (`moon clean`, or the post-pipeline cleanup when a daemon is connected) — never
  at write time, so the cache can temporarily exceed the limit.
- The `cache.cas.verifyIntegrity` setting re-verifies blob content when it's read (never for
  manifests), but local hydration links blobs straight from their paths without reading them through
  the verifying code path — so turning it on doesn't catch corruption during local hydration. For
  suspected corruption, run `moon clean --all` (or delete `.moon/cache/blobs` and
  `.moon/cache/manifests`), then re-run with `--force`.
- `MOON_CACHE_*` environment variables (like `MOON_CACHE_CAS_VERIFY_INTEGRITY` and
  `MOON_CACHE_SHARED_WORKTREE_CACHE`) override the `cache` settings — check the shell and CI
  environment for overrides the config doesn't show.

### Shared worktree cache

The `cache.sharedWorktreeCache` setting, or the `MOON_CACHE_SHARED_WORKTREE_CACHE` environment
variable, shares the content-addressable store between all git worktrees of a repository on the same
machine. It only takes effect when moon runs inside a git worktree.

**What changes when it's on:**

- `blobs/` and `manifests/` live in the **base checkout's** `.moon/cache` directory (or
  `~/.moon/cache/shared` when the repository root has no `.moon` directory, like a bare clone) — a
  worktree's own `.moon/cache/blobs/` being empty or absent is normal, not a corruption sign.
- Hash fingerprints (`objects/`), locks, and states remain worktree-specific, so `moon hash`,
  `lastRun.json`, and `stdout.log` only know about runs in the current worktree.
- A cache hit in a fresh worktree may hydrate from a task that ran in a _different_ worktree. If the
  restored outputs look wrong, diff the hash fingerprints from both worktrees (run `moon hash` in
  each) before blaming the restore itself.

**Quick toggle for diagnosis:**

```bash
MOON_CACHE_SHARED_WORKTREE_CACHE=false moon run <project>:<task>
```

---

## Daemon-offloaded archiving & hydration

The [daemon](https://titon.dev/moon/docs/guides/daemon) is enabled by default (`daemon` in
`.moon/workspace.*`), but is never used in CI, or in Docker containers other than development
containers. When it's running, output archiving (after a run) and hydration (on a cache hit) are
routed through it. **Storage failures** inside the daemon aren't surfaced by the main process — the
daemon logs a warning and the pipeline carries on. When the request to the daemon itself fails (the
daemon went away, or an unpack error), moon logs a warning, like "Failed to hydrate task outputs in
the daemon, hydrating in-process instead", and does the work in-process. The two paths behave
differently:

- **Archiving is fire-and-forget.** The daemon acknowledges the request, then does the storage work
  in the background. A failure means nothing was stored — silently — and cached outputs can appear
  slightly _after_ the run completes, so an immediately-after check of the cache can race the
  daemon.
- **Hydration is awaited**, but a daemon-side storage failure is reported back as "nothing cached",
  which the runner treats as a plain cache miss — the task re-runs instead of erroring. An
  unexpected re-run (or a cache that never seems to hit) can therefore be a hydrate failure in
  disguise.

**Debugging implications:**

- For either symptom, the only evidence lives in the daemon's server logs:

  ```bash
  moon daemon logs
  # or read directly:
  cat .moon/cache/daemon/server.log
  ```

- To take the daemon out of the equation, re-run with the daemon disabled — hydration then runs
  in-process and surfaces errors directly. (In-process archiving is still queued in the background,
  so archive failures show up as `warn` log lines, like "Failed to store blobs, will skip caching
  the manifest", rather than task errors.)

  ```bash
  MOON_DAEMON=false moon run <project>:<task> --force
  ```

---

## Debugging tools

These commands are useful for any cache investigation:

```bash
# Inspect a hash fingerprint (all sources that generated the hash)
# Fingerprints are objects in .moon/cache/objects/ — read them through this command
moon hash <hash>

# Compare two hashes (see exactly what changed)
moon hash <hash1> <hash2>

# JSON output for programmatic analysis
moon hash <hash> --json
moon hash <hash1> <hash2> --json

# See last run metadata (exit code, hash, timing)
cat .moon/cache/states/<project>/<task>/lastRun.json

# See full project snapshot (all resolved tasks and config)
cat .moon/cache/states/<project>/snapshot.json

# Watch hashing, hydration, and archiving decisions
moon run <project>:<task> --log debug

# Tail the daemon's server log — archive/hydrate failures land here
moon daemon logs

# Run with the daemon disabled, so cache errors surface in-process
MOON_DAEMON=false moon run <project>:<task> --force

# Force a fresh run (bypasses cache, writes new cache)
moon run <project>:<task> --force

# Disable cache entirely (no reads or writes)
moon run <project>:<task> --cache off

# Other cache modes
moon run <project>:<task> --cache read   # read but don't write
moon run <project>:<task> --cache write  # write but don't read

# Remove stale cache entries, or everything
moon clean
moon clean --all
```

### `--force` vs `--cache off`

These are different:

| Flag            | Reads cache | Writes cache | Use when                                                       |
| --------------- | ----------- | ------------ | -------------------------------------------------------------- |
| `--force`       | No          | Yes          | You want a fresh run but still want to populate the cache.     |
| `--cache off`   | No          | No           | You want to completely bypass caching (e.g., debugging).       |
| `--cache read`  | Yes         | No           | You want to use existing cache but not pollute it.             |
| `--cache write` | No          | Yes          | Like `--force`, but `--affected` still skips unaffected tasks. |
| (default)       | Yes         | Yes          | Normal operation.                                              |
