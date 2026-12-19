# Syscall audit and reduction plan

Audited on 2026-12-17 against `87a43f1058` (v3.0.0-alpha.1 plus one commit). Counts are measured;
savings are estimates derived from those counts.

The single largest cost is not in moon's own process. Each `git ls-files` that moon spawns to list a
project's inputs `lstat`s **every tracked file in the repository**, so a fully cached run of 600
tasks costs 1.42M syscalls on Linux, of which 85% are in those Git children. The next three items
are all in the task hashing path and account for most of what's left.

| #   | Fix                                                        | Where            | Measured today (warm run, 600 cached tasks)  | After (estimate) |
| --- | ---------------------------------------------------------- | ---------------- | -------------------------------------------- | ---------------- |
| 1   | Stop passing `--modified` to `git ls-files`; list once     | moon             | 1,205,687 in 231 Git children (Linux)        | ~200             |
| 2   | Memoize `Git::is_enabled`                                  | moon             | 32,488 `stat` (macOS), 12,600 (Linux)        | ~20              |
| 3   | Stat each task input once (in flight on `reduce-syscalls`) | moon             | 58,400 `stat`, 4 per task and file           | 14,600           |
| 4   | Resolve `git` and the shell to an absolute path once       | starbase         | 3,090 failed spawns; 22 `stat`s per run task | ~20              |
| 5   | Trim per-task and per-project state files                  | moon             | 15,400                                       | ~5,000           |
| 6   | Validate the cached graph without parsing every config     | moon + schematic | ~7,000 of a 9,500 fixed cost per command     | ~1,000           |

Items 1 to 5 together take the Linux warm run from about 1.42M syscalls to about 75K (-95%), and
moon's own process from about 165K to about 55K (-65%).

## Method

Fixture: 200 projects, each with `build`, `lint` and `test` (600 tasks, `build` has outputs and a
`^:build` dep), about 22 input files per task, 5,004 tracked files, no toolchain plugins, daemon off
unless stated. Binaries were built from this checkout with the dev profile and
`debug-assertions = false`, because debug builds probe thousands of `.wasm` paths through warpgate's
`find_debug_locator` and are not representative.

- **Linux** (aarch64 Debian container): `strace -f`, grouped by process (moon and its threads,
  forked children before `exec`, Git children, task children). The Git index was refreshed first so
  entries were not racily clean.
- **macOS**: a `DYLD_INSERT_LIBRARIES` interposer over about 80 libc entry points that records a
  backtrace per call, symbolized with `atos`. It covers the moon process only and attributes every
  call to the innermost `moon_*` frame. Mach traps and locks are not counted.

The two agree on moon's own work (warm `query projects`: 9,946 on Linux, 9,986 on macOS).

## Totals

| Scenario                                      | Linux, all processes | Linux, moon only | macOS, moon only |
| --------------------------------------------- | -------------------: | ---------------: | ---------------: |
| `moon --version`                              |                  383 |              383 |              131 |
| `query projects`, graph cache hit             |                9,946 |            8,854 |            9,986 |
| `query projects`, cold                        |               13,232 |           12,139 |           16,146 |
| `run pkg-7:lint`, cached                      |               31,396 |            8,491 |            9,484 |
| `run :build :lint :test`, cold                |            1,744,757 |          351,546 |          233,476 |
| `run :build :lint :test`, everything cached   |            1,417,241 |          168,956 |          160,756 |
| `run :build`, outputs restored from the cache |            1,237,499 |          100,602 |           92,631 |

Where the Linux warm run goes:

| Process group                    |  Syscalls | Share |
| -------------------------------- | --------: | ----: |
| `git ls-files` (231 processes)   | 1,205,687 | 85.1% |
| moon                             |   168,956 | 11.9% |
| Forked children before `exec`    |    31,418 |  2.2% |
| `git status` (1 process)         |    10,648 |  0.8% |
| Other Git commands (5 processes) |       532 |  0.0% |

Where moon's own 160,756 calls go in that run (macOS attribution):

| Call site                                                       |  Calls | Share | Unit cost                          |
| --------------------------------------------------------------- | -----: | ----: | ---------------------------------- |
| Input `stat`s in `exec_ls_files`, `process_inputs`, `hash_file` | 58,400 |   36% | 4 per task and input file          |
| `Git::is_enabled`                                               | 32,488 |   20% | 18 per call, 3 calls per task      |
| `hash_file` open, read, close                                   | 20,052 |   12% | 4 per unique file (memoized after) |
| Spawning `git ls-files` (parent side)                           | 18,300 |   11% | ~89 per spawn                      |
| `lastRun.json`, `stdout.log`, `stderr.log`, fingerprint check   | 12,608 |    8% | 21 per task                        |
| Project configs and locating projects                           |  4,540 |    3% | ~23 per project, 35 with its hash  |
| Sync lock and `snapshot.json`                                   |  2,817 |    2% | 14 per project                     |
| tokio, mimalloc, everything else                                | 11,551 |    7% |                                    |

## Findings

### 1. `git ls-files --modified` stats the whole index, once per project

[`GitTree::exec_ls_files`](../../crates/vcs/src/git/tree.rs) runs
`git ls-files --cached --modified --others --exclude-standard -- <project>`. With `--modified`, Git
`lstat`s every index entry before it applies the pathspec, so the cost per call is the size of the
repository, not of the project. The total is projects x tracked files.

Measured on the fixture, for a project with 25 files:

| Command                                                       | Syscalls | Files returned |
| ------------------------------------------------------------- | -------: | -------------: |
| `ls-files --cached --modified --others ... -- packages/pkg-7` |    5,383 |             25 |
| `ls-files --cached --others ... -- packages/pkg-7`            |      383 |             25 |
| `ls-files --cached -- packages/pkg-7`                         |      120 |             25 |
| `ls-files --cached` (whole repository)                        |      157 |          5,004 |

`--modified` adds nothing: modified tracked files are already listed by `--cached`, and
[`TaskHasher::aggregate_inputs`](../../crates/task-hasher/src/task_hasher.rs#L103) merges
`get_changed_files()` (one cached `git status`) afterwards, adding changed files and removing
deleted ones. It gets worse when files are newer than the index, as after a fresh checkout in CI:
Git then re-reads file contents. My first trace, taken right after committing the fixture, had 2.8M
syscalls and 412K file opens in these children.

Two further costs in the same place:

- Concurrent tasks of one project race before starbase's output cache is filled: 231 spawns for 200
  scopes. (The `reduce-syscalls` branch adds single-flight for this.)
- `--others` prunes by string prefix, so listing `packages/pkg-1` also reads `pkg-10` to `pkg-19`
  and `pkg-100` to `pkg-199` (111 project directories here).

**Fix.**

1. Drop `--modified`. One line, no behavior change, 14x fewer syscalls per call.
2. Then replace per-scope listings with one tree per process: `git ls-files --cached -z` for the
   worktree (and each submodule), sorted, with untracked files taken from the `git status` moon
   already runs. A scope lookup becomes a prefix range in memory. This removes about 230 spawns and
   the forked-child overhead that comes with them (about 125 syscalls each on Linux).

Risk for step 2: untracked files outside the task's project are found today through `--others`; the
status result must be filtered by scope, not only by `project.source`. The listing is as stale as
the cached `git status` already is, and outputs are normally ignored, so I expect no change in
hashes. Compare input maps for root-level and cross-project globs, submodules and worktrees.

### 2. `Git::is_enabled` scans `PATH` on every call

[`Git::is_enabled`](../../crates/vcs/src/git/git_client.rs) is
`git_dir.exists() && find_command_on_path("git").is_some()`. It is called from
[`hash_inputs`](../../crates/task-hasher/src/task_hasher.rs#L86),
[`aggregate_inputs`](../../crates/task-hasher/src/task_hasher.rs#L105),
[`TaskRunner::is_cache_enabled`](../../crates/task-runner/src/task_runner.rs#L400) and
[`CommandBuilder`](../../crates/task-runner/src/command_builder.rs#L404): 3 times per cached task, 4
per executed one. Each call stats `.git` and then every `PATH` entry up to Git's (18 `stat`s with my
17-entry `PATH`, 7 in the container). That is 20% of moon's calls in a warm run and 18.5% in a cold
one (43,290).

**Fix.** Compute it once in `Git::load` or behind a `OnceLock<bool>`. Neither input changes during a
run.

### 3. Each task input is statted four times

For every task and input file: `is_file()` in `exec_ls_files`, `exists()` and `is_file()` in
[`process_inputs`](../../crates/task-hasher/src/task_hasher.rs#L235), and `metadata()` in
[`hash_file`](../../crates/cache/src/file_hasher.rs). The content is read once per process thanks to
the memo, but the 4,600 unique files here cost 58,400 `stat`s.

**Fix.** Already in progress on `reduce-syscalls` (candidates without probing, validation inside the
hash worker) and described in [SYSCALLS_ASTRA.md](./SYSCALLS_ASTRA.md). That gets to one per task
and file. Finding 1 step 2 composes with it. Going further, to one per unique file, means sharing
metadata across tasks, which is only safe for files no task can write; I would not do that without
the persistent cache in finding 9.

### 4. Every spawn retries `exec` per `PATH` entry, and every task looks up its shell

- starbase_process passes bare program names (`git`) to `Command`, so libc tries each `PATH`
  directory: 15 failed `posix_spawn` calls per Git command on my Mac (3,090 in a warm run), 4 failed
  `execve` per spawn in the container (955). `resolve_program` only runs when a custom `PATH` is
  set.
- `starbase_shell::resolve_shell_program` walks `PATH` for `bash` on every
  `create_wrapped_command_with`: 22 `stat`s per executed task (13,200 in the cold run).
- `Command::get_cache_key` and `pre_log_command` each call `env::current_dir()`: 1,406 `getcwd` plus
  the same number of `stat` and `fstat` in a warm run.
- On Linux glibc's `posix_spawn` also resets every signal in the child: 121 `rt_sigaction` per spawn
  (98,978 in the cold run). Only fewer spawns help with that.

**Fix (starbase).** Memoize program resolution per `(name, PATH)` in starbase_process and spawn by
absolute path; memoize the shell path per `ShellType` and `PATH` in starbase_shell; read the working
directory once.

### 5. Per-task and per-project state files on a cache hit

Per cached task (21 calls):

- [`CacheItem::load`](../../crates/cache-item/src/cache_item.rs#L14) does `exists()` and then reads
  `lastRun.json` (6 calls). Read and treat `NotFound` as empty instead.
- [`TaskRunner::run`](../../crates/task-runner/src/task_runner.rs#L211) rewrites `lastRun.json`
  after every task, hit or not, because `last_run_time` changed (4 calls). On a hit nothing else
  changed. Skipping the write needs a decision: today a hit refreshes `last_run_time`, which
  `cacheLifetime` compares against, so a frequently hit task never goes stale.
- [`hydrate`](../../crates/task-runner/src/task_runner.rs#L974) reads `stdout.log` and `stderr.log`
  with `exists()` plus a full read each (10 calls), although they are usually empty. Store the sizes
  (or the logs, when small) in `lastRun.json` and skip empty files.

Per project in the pipeline (14 calls), in
[`sync_project`](../../crates/actions/src/actions/sync_project.rs):

- `snapshot.json` is rewritten on every run (4 calls). Write it only when the graph was rebuilt or
  the file is missing.
- A lock file is created, locked, unlocked and deleted (10 calls) even when no toolchain or
  extension implements `sync_project`. Take the lock only when something will sync.

When a task executes, add 7 calls for
[`persist_state`](../../crates/task-runner/src/task_runner.rs#L1082) and about 9 per stored blob in
[`CasStore`](../../crates/cas/src/cas.rs) (`contains_object`, a `stat` of the temp directory, a
`stat` and `chmod` in `grant_owner_write_access`, and a `stat` plus `mkdir` of the fan-out directory
before each rename). Cache which fan-out directories exist, and take the mode from the metadata the
packer already has.

### 6. A graph cache hit still parses every project config

About 9,500 calls per command are fixed cost in a 200-project workspace, roughly 35 per project,
before any task is considered:

- schematic's `SourceTracker::key` canonicalizes each config path: `realpath` plus one `getattrlist`
  per path component on macOS (11 per project here), `readlinkat` on Linux (4).
- The config is read once to parse it and again to hash it for the graph key.
- [`create_graph_cache_hasher`](../../crates/workspace/src/workspace_cache.rs#L194) stats all seven
  `moon.*` candidates per project.
- [`locate_projects_with_globs`](../../crates/workspace/src/projects_locator.rs#L82) calls
  `is_file()` and then `is_dir()` on each match (the `is_dir()` runs before the cheap path
  comparison on line 99), and [`GitTree::is_ignored`](../../crates/vcs/src/git/tree.rs) stats again
  to learn it is a directory.
- [`move_input_dirs_to_globs`](../../crates/task-expander/src/task_expander.rs#L340) stats each file
  input of each expanded task.

**Fix.** Short term: hash the bytes that were parsed; replace the seven probes with the name found
during discovery plus one `readdir` of the project directory; reorder the `is_dir()` check and pass
the known file type to `is_ignored`; drop `canonicalize` in schematic for absolute paths. Long term,
validate from recorded size and mtime and defer parsing until a miss, as designed in
[WS_GRAPH_NODE_CACHE.md](./WS_GRAPH_NODE_CACHE.md).

### 7. Creating a `miette::Report` queries the terminal

starbase's `setup_miette` hook builds `MietteHandlerOpts` for every report, which calls
`terminal_size()`: 5 `ioctl`s per report on macOS.
[`Target::get_project_id`](../../crates/target/src/target.rs#L141) returns such a report for `^:`
and `~:` targets, and callers like
[`create_project_dep_from_task_dep`](../../crates/task-builder/src/task_deps_builder.rs#L341) and
`apply_filters_to_deps` discard it. Building the graph for 200 projects makes 5,400 `ioctl`s (3,000
of the 12,139 calls in a cold `query projects` on Linux).

**Fix.** Add a non-failing accessor (`Option<&str>`) and use it where the error is discarded (most
of the 17 call sites of `get_project_id` only test for `Ok`). In starbase, build the handler options
once.

### 8. Startup and daemon

- Six Git commands run on every pipeline command for facts available without a process: `--version`,
  `branch --show-current`, `rev-parse --verify HEAD`, `rev-parse --is-shallow-repository`,
  `remote get-url` and `status`. Each costs about 300 syscalls on Linux across parent, forked child
  and Git. `gix` is already loaded for discovery and can answer all but `status`.
- [`sync_pkl_schemas`](../../crates/actions/src/operations/sync_config_schemas.rs#L18) scans `PATH`
  for `pkl` on every command. Check `pkl_dir.exists()` first.
- With the daemon running, the client makes as many calls as without it (161,182 against 160,756).
  The server made 113,000 during one run: 24,376 are `write`s, because it is started with
  `--log trace` and each event is written unbuffered, once to the log file and once to stderr, which
  is `/dev/null`. Cache cleanup accounts for most of the rest (see SYSCALLS_ASTRA.md).
- An idle daemon wakes 20 to 30 times a second: `starbase_console::flush_on_loop` sleeps 100 ms in a
  loop per stream, for up to the 4 hour idle limit.

### 9. Not yet worth acting on

- `sched_yield` (74,576) and `futex` (70,145) in the Linux cold run suggest lock spinning, but
  `strace` distorts timing. Measure with `perf` before drawing conclusions.
- mimalloc issues about 4,700 `madvise` calls per warm run. A purge delay would remove most.
- A persistent hash cache (path, size, mtime to hash) would cut unchanged inputs from 5 calls to 1
  per unique file per process. It is the next step after findings 1 to 3, and fits the daemon.
- `git status` costs 10,648 syscalls here, one `lstat` per tracked file, and is a third of a single
  cached task's total on Linux. Only a watcher (the daemon, or Git's fsmonitor) avoids it.

## Plan

Each step is independently shippable. Order is by measured saving per unit of risk.

1. **Git listing** (moon). Drop `--modified`; memoize `is_enabled`. Then the single tree per
   process. Expect the Linux warm run to fall from 1.42M to about 290K, then to about 150K.
2. **Input validation** (moon). Land the work on `reduce-syscalls`. About -44K.
3. **Program and shell resolution** (starbase_process, starbase_shell), then bump in moon. Removes
   the failed spawn attempts and 22 `stat`s per executed task.
4. **State files** (moon). `CacheItem::load`, log reads, snapshot and sync lock, then the
   `lastRun.json` rewrite once the `cacheLifetime` question is settled. About -10K per warm run.
5. **Discarded errors** (moon, starbase). `Target` accessor, cached handler options.
6. **Warm graph** (moon, schematic). The short-term items first; deferred parsing with the graph
   node cache work.
7. **Startup and daemon** (moon, starbase). Git facts through `gix`, buffered daemon logging without
   the stderr sink, an event-driven console flush, bounded cleanup.

Guardrail: add a Linux CI job that generates this fixture with `moon_bench_utils`, runs the warm and
cold scenarios under `strace -f -c`, and fails when a process group exceeds a recorded budget. Count
Git children separately; they are where the regression in finding 1 hid.
