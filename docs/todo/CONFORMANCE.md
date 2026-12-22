# Conformance

Tracks the remaining work to increase moon's conformance with the
[vx conformance suite](https://vznjs.github.io/vx/conformance/) (moonrepo/moon#2818). A case ID
links to its row on the results page, like
[`ex25la`](https://vznjs.github.io/vx/conformance/#ex25la).

The suite's moon adapter (`private/vx-conformance/src/adapters/moon.ts` in `vznjs/vx`) writes
`.moon/workspace.yml`, `.moon/toolchains.yml`, and `moon.yml`. Its sandbox has no network, so it
downloads the `javascript` and `bun` toolchains once before the cases, and loads them with `file://`
locators (`fetchMoonPlugins`). The JavaScript toolchain then infers project edges from
`package.json`, besides the `dependsOn` the adapter writes. It maps a persistent task to
`preset: server` with `runInCI: true`, and a dependant's edge to it to a `type: wait` dependency.

## Status

As of 2026-12-08, on `3.0-tc-improvements2`.

The Environment, Cache, and Config sections were audited on 2026-11-21, the Isolation section on
2026-11-24, and the Task graph section on 2026-11-28 (see [Task graph](#task-graph) below). The
other sections (Inputs, Outputs, Failures, Affected, Run report) have not been audited yet. Fixed
items are in moonrepo/moon#2820 (released in v2.6.6), one commit each. The last twelve rows are
smaller issues found while fixing and reviewing them, which no case tests directly, and the last
eight of them are from
[Other bugs found while reviewing the fixes](#other-bugs-found-while-reviewing-the-fixes).

| Item                                                                                                    | Cases                                                                | Status   | Reasoning                                                                                                                                                                                                                                 |
| ------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------- | -------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Unset and empty env inputs hash the same                                                                | `hjbima`                                                             | Done     | moonrepo/moon#2820 (`dd2d2df00d`): an unset input hashes as `null`, and an empty one as `""` (`TaskHasher`).                                                                                                                              |
| [Env inputs with lowercase names are file inputs](#env-inputs-with-lowercase-names-are-file-inputs)     | `f4a2p6`                                                             | Skipped  | Miles chose uppercase-only names. Lowercase support was reverted within moonrepo/moon#2820, and the docs say names must be uppercase.                                                                                                     |
| A separate `env` field, or an `{ env: '...' }` input                                                    | Related to `f4a2p6`                                                  | Not done | An idea for a major release. 3.0's `Input` has no such shape.                                                                                                                                                                             |
| Glob characters in a project's path, and `PATH` separators                                              | `rqk8s7`                                                             | Done     | moonrepo/moon#2820 (`dd2d2df00d`): project paths are escaped when joined with task globs, and `PATH` entries that can't be joined are skipped with a warning. Uses starbase_utils v0.14.13.                                               |
| A dependency's `bash` or `sh` bin replaces the task's shell                                             | `uqu850` (shell part)                                                | Done     | moonrepo/moon#2820 (`dd2d2df00d`), with starbase_shell v0.14.6, which resolves the shell to an absolute path, never within `node_modules`.                                                                                                |
| A failed run blocks hydrating a cached pass                                                             | `dbr6wr`                                                             | Done     | moonrepo/moon#2820 (`dd2d2df00d`): `TaskRunner::is_cached` no longer checks the last run's exit code before hydrating from storage.                                                                                                       |
| Timeouts greater than a day are ignored, and `0` kills the task                                         | `zqwwd3`                                                             | Done     | moonrepo/moon#2820 (`dd2d2df00d`): timeouts up to 1 week (`604800`) are enforced, and `0` disables them (`monitor_timeout`).                                                                                                              |
| [Servers behind `wait` dependencies](#servers-behind-wait-dependencies)                                 | `uqu850`, `4xjgil`, `s0p48p`, `ex25la`, `fkw67u`, `m2vx9r`, `40x9mk` | Not done | Planned for 3.0 as phases A to C (decisions confirmed on 2026-11-28), but not started on any branch. Persistent tasks still spawn into the root process set, and nothing stops them.                                                      |
| [Share the local cache across worktrees by default](#share-the-local-cache-across-worktrees-by-default) | `95qyl3`                                                             | Not done | Undecided. `cache.sharedWorktreeCache` still defaults to `false`.                                                                                                                                                                         |
| [Inputs that change while a task runs](#inputs-that-change-while-a-task-runs)                           | `o2iy1u`                                                             | Not done | Undecided. Inputs are still only read while hashing, and nothing is compared before archiving.                                                                                                                                            |
| [Cases that only fail without a toolchain](#cases-that-only-fail-without-a-toolchain)                   | `o8neo7`, `l2ggkq`                                                   | Skipped  | No moon change, feedback for the suite. Its adapter now loads the `javascript` and `bun` toolchains with `file://` locators.                                                                                                              |
| [Undeclared env variables reach the task](#undeclared-env-variables-reach-the-task)                     | `subb09`                                                             | Skipped  | Won't fix, by design (Miles, 2026-11-24): tasks get moon's whole environment, and env inputs only hash.                                                                                                                                   |
| [Empty env inputs don't mark tasks as affected](#empty-env-inputs-dont-mark-tasks-as-affected)          | Related to `hjbima`                                                  | Not done | Undecided. `is_task_directly_affected` (`crates/affected/src/affected_tracker.rs`) still requires a non-empty value.                                                                                                                      |
| [Env variables are substituted inside longer names](#env-variables-are-substituted-inside-longer-names) | Related to `f4a2p6`                                                  | Not done | Undecided. `ENV_VAR` still has no end boundary, so `$FOObar` substitutes `$FOO`.                                                                                                                                                          |
| [Token variables aren't escaped in globs](#token-variables-arent-escaped-in-globs)                      | Related to `rqk8s7`                                                  | Not done | Undecided. `create_glob_for_task` still substitutes the same raw values into both glob forms.                                                                                                                                             |
| [Env variables are substituted in project paths](#env-variables-are-substituted-in-project-paths)       | Related to `rqk8s7`                                                  | Not done | Undecided. Variables are still substituted after the project's path is joined (`create_path_for_task`).                                                                                                                                   |
| `MOON_AFFECTED_FILES` fails on a path with `:`                                                          | Related to `rqk8s7`                                                  | Not done | `CommandBuilder` still joins the files with `env::join_paths`.                                                                                                                                                                            |
| A requirement check that times out passes                                                               | Related to `zqwwd3`                                                  | Not done | A timed out check still has no output and no error, and `execute_checks` only fails an unsuccessful output.                                                                                                                               |
| A fingerprint check that times out is left out of the hash                                              | Related to `zqwwd3`                                                  | Not done | `hash_checks` still skips a result without output.                                                                                                                                                                                        |
| A timeout doesn't kill the task's child processes                                                       | Related to `zqwwd3`                                                  | Done     | moonrepo/moon#2819 (`884744b5da`): tasks and checks run in a process group or job object of their own, which a timeout kills. Not for interactive tasks on Unix, or output streamed to a terminal. The Failures cases haven't been rerun. |
| Values that an `envFile` substitutes from the environment aren't hashed                                 | Related to `hjbima`                                                  | Not done | Env files are still loaded when building the command, and only their contents are hashed.                                                                                                                                                 |
| `${VAR-x}` and `${VAR+x}` treat an empty variable as unset                                              | Related to `hjbima`                                                  | Not done | `EnvSubstitutor` still handles `-` like `:-`, and `+` like `:+`.                                                                                                                                                                          |
| Env wildcards in file groups aren't expanded                                                            | None                                                                 | Not done | `@envs` and `@group` still copy a file group's `$BAR_*` as is. Only a task's own wildcard inputs are expanded.                                                                                                                            |
| A project in a directory that starts with `!` hashes none of its inputs                                 | Related to `rqk8s7`                                                  | Not done | Still on starbase_utils v0.14.13, which treats the walked `!foo/...` pattern as a negation.                                                                                                                                               |

### Task graph

The issue lists 36 Task graph cases. They were run with the suite at `vznjs/vx@b86b78f` and moon
2.6.6 (see [Running the suite](#running-the-suite)), and each failure's cause was found in moon's
output and in the source on `master` (5ac30de102). `02etfh`, the scoped ID queries, the mutex case,
and the server cases were also reproduced with a build of `master`. The two cases that the suite has
since removed were checked against its older source. Each item was decided on 2026-11-28, and the
fixes are in moonrepo/moon#2828 (released in v2.6.7). What to tell the suite is collected in
[Feedback for the suite](#feedback-for-the-suite).

| Item                                                                                                                            | Cases                                                                                    | Status      | Reasoning                                                                                                                                                                                                                       |
| ------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------- | ----------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [`*` in a query doesn't match the `/` of a scoped ID](#-in-a-query-doesnt-match-the--of-a-scoped-id)                            | `129zd9`, `9sdepe`, `819een`                                                             | Done        | moonrepo/moon#2828: `Condition::matches` lets `*` match `/` in the ID fields, and `Condition::matches_path` keeps path globs for `projectSource`.                                                                               |
| [Workspace members with parentheses fail every command](#workspace-members-with-parentheses-fail-every-command)                 | `02etfh`                                                                                 | Done        | moonrepo/moon#2828: `normalize_member_globs` escapes a member without glob syntax as a literal path.                                                                                                                            |
| [A package that lists itself fails the project graph](#a-package-that-lists-itself-fails-the-project-graph)                     | None in the list (the suite's `iqehcx`)                                                  | Done        | moonrepo/moon#2828: `ProjectBuilder::build_dependencies` skips a dependency on the project's own ID or alias.                                                                                                                   |
| [Package cycles fail the project graph](#package-cycles-fail-the-project-graph)                                                 | `2tqi78`, `g0td5n`, `hjccqa`, `u9fs3j`                                                   | Partly done | moonrepo/moon#2828 names the whole cycle in `ProjectGraphError::WouldCycle`. Allowing cycles in 3.0 isn't decided.                                                                                                              |
| [Servers behind `wait` dependencies](#servers-behind-wait-dependencies)                                                         | `ex25la`, `fkw67u`, `k37bt6`, `1mpfs0`, `vgz3dt`, `o3vvy5`, `rt8xgr`, `bdocfp`, `m2vx9r` | Not done    | The same item as in the table above, not started.                                                                                                                                                                               |
| [Skipped dependencies hash as a constant](#skipped-dependencies-hash-as-a-constant)                                             | `o4zr1e`, `5j29d1`, `5hxanr`                                                             | Not done    | Deferred to 3.0, and not started. 3.0 replaced `--upstream` with `--no-dependencies` (moonrepo/moon#2760), and an ignored dependency still hashes as `"passthrough"`.                                                           |
| [Skipping dependencies drops the order between requested tasks](#skipping-dependencies-drops-the-order-between-requested-tasks) | `edgwlb`, `uv1h3v`                                                                       | Partly done | 3.0's `--no-dependencies` (moonrepo/moon#2760) links the dependencies that are in the graph (`link_present_dependencies`), which covers `uv1h3v`. A requested task reached through a skipped one (`edgwlb`) still isn't linked. |
| [A package linked under another name isn't a dependency](#a-package-linked-under-another-name-isnt-a-dependency)                | `5q1vzj`                                                                                 | Not done    | Decided as a change to the JavaScript toolchain in moonrepo/plugins, for later.                                                                                                                                                 |
| [`^:` stops at a dependency without the task](#-stops-at-a-dependency-without-the-task)                                         | `clhf25`, `c8zxlx`, `wj0sbn`, `hjccqa`, `u9fs3j`                                         | Skipped     | Not applicable: `^:` stays the direct dependencies, as documented.                                                                                                                                                              |
| [A task that depends on itself runs](#a-task-that-depends-on-itself-runs)                                                       | `j4guwx`                                                                                 | Skipped     | By design: an inherited dependency on the task itself is common, so `TaskDepsBuilder` skips it.                                                                                                                                 |
| [Task names with `:`, `[`, `]`, or spaces](#task-names-with----or-spaces)                                                       | `cdkejl`, `mk8gsy`, `8vbzr6`, `dmrgy4`                                                   | Skipped     | By design: a task ID is an identifier, and a target is `project:task`.                                                                                                                                                          |
| [A bare name doesn't select a scoped project](#a-bare-name-doesnt-select-a-scoped-project)                                      | `b2d5f9` (since removed from the suite)                                                  | Skipped     | By design: `project=core` matches an exact ID or alias, and `project~*/core` matches a scoped one.                                                                                                                              |
| [A `^:` task that no project declares passes](#a--task-that-no-project-declares-passes)                                         | `45ns7h` (since removed from the suite)                                                  | Skipped     | Won't fix: a warning isn't reliable when only part of the workspace graph is loaded.                                                                                                                                            |
| [Cases that pass with moon 2.6.6](#cases-that-pass-with-moon-266)                                                               | `y2biw5`, `j3e9fc`, `hy9v5c`, `oubn7u`                                                   | Done        | No moon change needed: they pass with moon 2.6.6 and the current adapter.                                                                                                                                                       |

## Running the suite

The suite only runs under bubblewrap, so on macOS it runs in a Linux container: an `oven/bun:debian`
image with `bubblewrap` and `git` installed, a user other than root (see `ROOT_BINDS` in
`src/sandbox.ts`), and a clone of `vznjs/vx` with `bun install` run. Then, with `--privileged` for
bubblewrap:

```shell
docker run --rm --privileged -v "$PWD/out:/out" <image> bash -c \
  'cd private/vx-conformance && bun src/cli.ts --tool moon --case graph/ --verbose --out /out/graph.json'
```

It installs `@titontech/moon` at npm's latest, and `--verbose` prints moon's output for each failed
run, which the results page doesn't show.

## Env inputs with lowercase names are file inputs

Case: [`f4a2p6`](https://vznjs.github.io/vx/conformance/#f4a2p6). An env input's name must be
uppercase (`[A-Z0-9_]`, `crates/config/src/patterns.rs`), the convention for environment variables,
so `$__proto__` is a file input, and the case's variable never keys the task. Lowercase names were
supported for a while during the audit, but that also made a bare lowercase output, like `$foo`,
fail to parse instead of being a file, so it was reverted. The docs now say that names must be
uppercase, and that a lowercase name is a file path. A separate `env` field, or an `{ env: '...' }`
input, like other tools use, would avoid parsing names out of paths, and could be considered for a
major release.

## Servers behind `wait` dependencies

Cases: [`uqu850`](https://vznjs.github.io/vx/conformance/#uqu850),
[`4xjgil`](https://vznjs.github.io/vx/conformance/#4xjgil),
[`s0p48p`](https://vznjs.github.io/vx/conformance/#s0p48p) (Environment and Cache), and
[`ex25la`](https://vznjs.github.io/vx/conformance/#ex25la),
[`fkw67u`](https://vznjs.github.io/vx/conformance/#fkw67u),
[`k37bt6`](https://vznjs.github.io/vx/conformance/#k37bt6),
[`1mpfs0`](https://vznjs.github.io/vx/conformance/#1mpfs0),
[`vgz3dt`](https://vznjs.github.io/vx/conformance/#vgz3dt),
[`o3vvy5`](https://vznjs.github.io/vx/conformance/#o3vvy5),
[`rt8xgr`](https://vznjs.github.io/vx/conformance/#rt8xgr),
[`bdocfp`](https://vznjs.github.io/vx/conformance/#bdocfp),
[`m2vx9r`](https://vznjs.github.io/vx/conformance/#m2vx9r) (Task graph), and
[`40x9mk`](https://vznjs.github.io/vx/conformance/#40x9mk) (Failures). They fail with "did not
finish within 30 s" (or 60 s), or "left running: sleep 60".

Five of the Task graph cases don't test how a server is stopped. With the hang taken out, by a
server that exits on its own after 4 seconds, they pass their other checks on `master`: at a
concurrency of 1, the dependant runs (`vgz3dt`), and two dependants run one at a time (`o3vvy5`); a
server that waits on another sees both up (`rt8xgr`); when one of two dependants changes, the server
starts and only that dependant runs (`bdocfp`); and with dependencies skipped, the dependant replays
and the server doesn't start (`m2vx9r`), as a skipped wait dependency isn't in the action graph. So
they only need phase A below, and the other four (`ex25la`, `fkw67u`, `k37bt6`, `1mpfs0`) test phase
A itself.

### Current behavior

These are moon 2.6's documented `wait` semantics (`website/docs/config/project.mdx`, "Wait
dependencies"), reproduced with a server running `sleep 8`:

- **The run lasts as long as the server.** A persistent task that others wait on is dispatched
  without a permit and marked as completed immediately (`ActionPipeline`, the persistent branch of
  the dispatch loop). Once all other jobs finish, the pipeline waits for every child process to exit
  (`wait_for_running_to_shutdown`), so the run only ends when the server does. The docs say a wait
  dependency is "not stopped once this task has completed", and to pair it with a `cleanup`
  dependency to stop it. The adapter can't do that, as stopping the server makes it exit non-zero,
  which fails the pipeline.
- **The server boots for a cached dependant.** A wait dependency is started before the cache of its
  dependant is checked, so it boots even when the dependant replays (a second `boot` line in the
  repro).
- **The dependant isn't keyed on the server.** A wait dependency's `cacheStrategy` is forced to
  `ignored` (`TaskDepsBuilder`, for non-required dependency types), and the persistent job's state
  is set to `TargetState::Passthrough` before it hashes. After editing the server's sources, the
  dependant still replays with the same hash.

### What the cases expect

- The server is up while its dependant runs, and the run ends when the dependant does (`ex25la`,
  `uqu850`).
- The server is asked to stop with a catchable signal, then force killed (`fkw67u`), including a
  server that ignores `SIGTERM` (`k37bt6`), and a child of the server's shell that ignores it and
  keeps the output pipe open (`1mpfs0`).
- A server doesn't take a concurrency slot, but its dependants do (`vgz3dt`, `o3vvy5`).
- A server that another server depends on stays up while the other does (`rt8xgr`).
- When the dependant fails, the run fails promptly and the server is stopped (`40x9mk`).
- The dependant runs again when the server's sources change (`4xjgil`).
- When every dependant replays from the cache, the server isn't started (`s0p48p`). The server
  "declares it reads no files, so its dependant can be keyed without it": the dependant's key uses
  the server's inputs, without starting it. When one dependant must run, the server starts, even
  though another replays (`bdocfp`).

### Target

`develop-3.0`, not `master`, in a new worktree off `origin/develop-3.0`:

- It changes documented behavior.
- 3.0 has rewritten the action graph builder, and changed the dispatcher, pipeline, and task runner,
  so a 2.x implementation would be thrown away.
- 3.0 uses starbase_process v0.4 (moonrepo/moon#2819), where `ProcessSet::nested_with_grace(..)` and
  `ProcessSet::shutdown(SignalType::Terminate)` send a catchable signal, then force kill after the
  grace period. That's how a single server is stopped. Today, every task spawns into the root set.

The cases keep failing on 2.x.

### Plan

Three phases, each shippable on its own, as one PR each, in order.

**Phase A: stop servers that nothing needs anymore.** Fixes the hangs (`ex25la`, `uqu850`, `fkw67u`,
`40x9mk`, and the other Task graph cases), and step 1 of the other cases.

1. Spawn each persistent task into its own nested `ProcessSet`, with the grace period of
   `pipeline.killProcessThreshold`, and keep a stop handle for it per target (in `ActionContext`).
   The force kill after the grace period must reach the whole process tree, not only the shell, and
   the pipeline must not wait for the output pipes to close (`k37bt6`, `1mpfs0`).
2. In `JobDispatcher`, count the outstanding wait dependants of each persistent job, and decrement
   when each one finishes (passed, failed, skipped, or hydrated).
3. At zero, stop the server, unless it's a primary target (`moon run api:dev web:e2e`), or another
   persistent task depends on it.
4. A stop that moon requested is a success (for example a new `Stopped` status), whatever the exit
   code of the server, like 143 after a `SIGTERM`.
5. Docs: replace "is not stopped once this task has completed" and the advice to stop it with a
   `cleanup` dependency.

**Phase B: key dependants on their servers' inputs** (`4xjgil`).

1. Allow `cacheStrategy: hash` for wait dependencies (`TaskDepsBuilder`), and default to it for
   persistent wait dependencies.
2. In the dependant's `TaskRunner::hash`, compute the wait dependency's input fingerprint with
   `TaskHasher` (its inputs, env, and command, and the hashes of its own required dependencies),
   instead of reading its state, as it never produces a result to hash.

**Phase C: start servers only when needed** (`s0p48p`). Requires phase B, as the key must not need
the server running.

1. For wait edges, dispatch the dependant first. It hashes and checks the cache. On a hit, it
   hydrates, and the server is never started. On a miss, it asks the dispatcher to start its wait
   dependencies, and waits until they've started (`JobDispatcher::has_started_wait_dependency`). One
   dependant's miss starts the server for all of them (`bdocfp`), as it does today.
2. A wait dependency that no dependant requested finishes as `Skipped`. Cleanup dependencies already
   skip when there's nothing to clean up, so they compose.
3. The biggest change: the persistent and wait dispatch in `ActionPipeline`, `JobDispatcher`, and
   `TaskRunner` (hash and hydrate before dependencies start). Remove the docs caveat about disabling
   the cache of tasks that wait on servers.

### Decisions

Confirmed on 2026-11-28:

1. Target `develop-3.0`.
2. Stopping is the default for wait dependencies on 3.0, without a new option.
3. A dependant is keyed on its servers' inputs by default, with `cacheStrategy: ignored` to opt out.
4. One PR per phase, A, then B, then C.

### Tests

- `JobDispatcher` graph tests for `TaskDependencyType::Wait`: stop after the last dependant, the
  primary target exemption, and (phase C) the lazy start.
- `moon_cli` run tests mirroring each case, with a time limit, that check no processes are left
  running.

## Share the local cache across worktrees by default

Case: [`95qyl3`](https://vznjs.github.io/vx/conformance/#95qyl3). Not a bug: the local cache lives
in each checkout's `.moon/cache`, and sharing is opt-in. On 2.x it passes with
`experiments.casOutputsCache` and `cache.unstable_sharedWorktreeCache`. On `develop-3.0`, the CAS is
the only local cache, and `cache.sharedWorktreeCache` defaults to `false`. Flipping that default
needs coverage for concurrent writers from two worktrees, a bare repository layout (which falls back
to `~/.moon/cache/shared`), and `moon clean` not removing another worktree's entries.

## Inputs that change while a task runs

Case: [`o2iy1u`](https://vznjs.github.io/vx/conformance/#o2iy1u), which every tool but vx fails.
moon hashes a task before it runs, and never checks its inputs again before archiving, so a result
built from an input that changed mid-run is stored under the old key. A possible approach, behind an
experiment at first: snapshot the size, modified time, and inode of the task's input files (and
those of its `cacheStrategy: hash` dependencies) while hashing, then compare them after the command
passes, and skip archiving when anything changed. Measure the cost with the `bench` crate first.

## Cases that only fail without a toolchain

Cases: [`o8neo7`](https://vznjs.github.io/vx/conformance/#o8neo7) (dependency bin on `PATH`) and
[`l2ggkq`](https://vznjs.github.io/vx/conformance/#l2ggkq) (malformed `package.json`). Both pass
with the `javascript` toolchain enabled, as it adds `node_modules/.bin` to `PATH`, and is what reads
`package.json`. Feedback for the suite: vendor the toolchain's WASM plugin into the sandbox and
reference it with a `file://` locator in `.moon/toolchains.yml`. A minor polish for the plugins
repository: the parse error shows the WASI path (`/workspace/...`) instead of the real path.

## Undeclared env variables reach the task

Case: [`subb09`](https://vznjs.github.io/vx/conformance/#subb09), the only Isolation case, which Nx
also fails. Not a bug, and won't be changed: a task runs with moon's whole environment, plus the
variables that moon, its toolchains, and the task's `env` and `envFile` set. An env input, like
`$API_SECRET`, only adds the variable to the task's hash, and so does a variable that the command
substitutes, with `inferInputs`. Removing undeclared variables, like Turborepo's strict env mode,
would break the many tasks that rely on tokens, CI variables, or tool settings from the environment,
until they declare them. Feedback for the suite: mark the case as not applicable to moon.

## Empty env inputs don't mark tasks as affected

Related to [`hjbima`](https://vznjs.github.io/vx/conformance/#hjbima), which is fixed for the hash:
an unset env input and one set to an empty string now hash differently. The affected tracker still
treats an empty variable as unset, and only marks a task as affected by an env input when the
variable is set and not empty (`is_task_directly_affected` in
`crates/affected/src/affected_tracker.rs`). So setting a variable to `""` changes the task's hash,
but doesn't make it affected. This was left as is during the audit, as treating empty as unset there
was intentional. Decide whether the two should agree.

## Env variables are substituted inside longer names

Related to [`f4a2p6`](https://vznjs.github.io/vx/conformance/#f4a2p6). Substitution uses `ENV_VAR`
(`crates/env-var/src/lib.rs`), which matches a name without a boundary. So in `$FOObar` it
substitutes `$FOO` and keeps `bar`, and in a `$Foo` file input it substitutes `$F`, giving `oo`. A
name of only underscores is no longer substituted, so `$__proto__` is kept as-is. The same regex
infers env inputs from a command (`inferInputs`, `EnvScanner` in
`crates/env-var/src/env_scanner.rs`), so `$FOObar` in a command infers `$FOO`. Matching the whole
name, or not substituting a partial match, changes how args, env, inputs, and outputs are
substituted everywhere, so it needs its own change and tests.

## Token variables aren't escaped in globs

Related to [`rqk8s7`](https://vznjs.github.io/vx/conformance/#rqk8s7). A task glob is kept as
configured, alongside a form that moon walks and matches with, where the project's path is escaped.
Token variables are replaced in both forms afterward, with their values as-is
(`create_glob_for_task` in `crates/task-expander/src/token_expander.rs`). In a `packages/[lib]`
project, an input of `/$projectSource/src/**/*` becomes `packages/[lib]/src/**/*` in both forms, so
`[lib]` is a character class, and the task hashes none of its files. A fix would replace token
variables with escaped values in the form to walk and match with. Of the path variables, this mostly
affects `$projectSource`, as the others are absolute. But `$target` always contains `:`, so an
output like `dist/$target/**/*` fails with "Failed to create glob" in every project, as it did on
v2.6.4.

## Env variables are substituted in project paths

Related to [`rqk8s7`](https://vznjs.github.io/vx/conformance/#rqk8s7), and unchanged from 2.6.4. Env
variables are replaced after the project's path is joined with a task's path, so a `$` in the
project's path is substituted too. In a `packages/$X` project, an input of `src/**/*` becomes
`packages//src/**/*`, and the run fails with "Failed to create glob from pattern". File paths are
substituted the same way. A fix would replace variables in the path as configured, before joining it
with the project's path.

## Other bugs found while reviewing the fixes

These were found while reviewing the fixes in moonrepo/moon#2820, and also happen on v2.6.4. Some of
them cause failures in sections of the suite that haven't been audited yet.

- **`MOON_AFFECTED_FILES` fails on a path with `:`.** Related to
  [`rqk8s7`](https://vznjs.github.io/vx/conformance/#rqk8s7). Affected files are joined with
  `env::join_paths` (`CommandBuilder::inherit_affected` in `crates/task-runner`), which fails on the
  `PATH` separator, like `PATH` itself did. A task that passes affected files as an environment
  variable fails with "path segment contains separator `:`" for a file like
  `packages/a/src/a:b.txt`, or for any file of a `packages/x:y` project when it runs from the
  workspace root.
- **A requirement check that times out passes.** Related to
  [`zqwwd3`](https://vznjs.github.io/vx/conformance/#zqwwd3). A check that times out has no output
  and no error, and `execute_checks` (`crates/task-runner/src/task_runner.rs`) only fails a
  requirement whose output isn't successful, so the task runs.
- **A fingerprint check that times out is left out of the hash.** Related to
  [`zqwwd3`](https://vznjs.github.io/vx/conformance/#zqwwd3). For the same reason, `hash_checks`
  skips its result, so the task is replayed from the cache when what the check fingerprints has
  changed.
- **A timeout doesn't kill the task's child processes.** Related to
  [`zqwwd3`](https://vznjs.github.io/vx/conformance/#zqwwd3). On a timeout, the command's future is
  dropped, and starbase_process v0.1.3 doesn't kill the process tree, so a `sleep` the command
  started kept running, with a parent of `1`. The Failures cases `y2xi09`, `oxdk18`, `8sy8f6`,
  `h6rv38`, `bxtaeb`, and `aih3s5` fail on this. On 3.0, moonrepo/moon#2819 (starbase_process v0.4)
  runs tasks and their checks in a process group (Unix) or job object (Windows) of their own, and
  dropping the command's future kills that group, so a timeout reaches the whole tree. Interactive
  tasks on Unix, and commands that stream to a terminal, aren't contained, so a timeout still only
  kills their own process. The Failures cases haven't been rerun against it.
- **Values that an `envFile` substitutes from the environment aren't hashed.** Related to
  [`hjbima`](https://vznjs.github.io/vx/conformance/#hjbima). With `OTHER=${MODE-dflt}` in an env
  file, and no `$MODE` input, changing `MODE` replays the cached result, as the hash is the same.
  The same substitution in a task's `env` is hashed.
- **`${VAR-x}` and `${VAR+x}` treat an empty variable as unset.** Related to
  [`hjbima`](https://vznjs.github.io/vx/conformance/#hjbima). Unlike in a POSIX shell, they behave
  like `${VAR:-x}` and `${VAR:+x}` (`crates/env-var/src/env_substitutor.rs:112-127`).
- **Env wildcards in file groups aren't expanded.** With a file group of `['$BAR_*']`, and an input
  of `@envs(group)` or `@group(group)`, the task's env inputs contain the literal `BAR_*`, and the
  hasher looks up a variable with that name. A file group keeps the pattern as is
  (`crates/file-group/src/file_group.rs:85`), and the tokens copy it into the task's env inputs
  (`crates/task-expander/src/token_expander.rs`), while a task's own `$BAR_*` input is expanded to
  the variables that match.
- **A project in a directory that starts with `!` hashes none of its inputs.** Related to
  [`rqk8s7`](https://vznjs.github.io/vx/conformance/#rqk8s7). With `hasher.walkStrategy: glob`, a
  project at `packages/!foo` hashes no inputs, and a task with outputs fails, as none are found. `!`
  isn't a glob character in wax, so it isn't escaped, but when walking, starbase_utils treats the
  pattern after its leading directory, `!foo/...`, as a negation.

## Skipped dependencies hash as a constant

Cases: [`o4zr1e`](https://vznjs.github.io/vx/conformance/#o4zr1e),
[`5j29d1`](https://vznjs.github.io/vx/conformance/#5j29d1), and
[`5hxanr`](https://vznjs.github.io/vx/conformance/#5hxanr), which Turborepo and Nx pass (Vite Task
fails `5j29d1`). The adapter skips dependencies with `--upstream none`.

### Current behavior

The action graph records the dependencies that `--upstream none` leaves out as ignored
(`ActionGraphBuilder`, `crates/action-graph/src/action_graph_builder.rs:1334`), and
`hash_common_task_contents` hashes each one as the constant `"passthrough"`
(`crates/task-hasher/src/task_hashing.rs:55`), instead of its state. So:

- A dependant that the full run built misses the cache, as its hash changed from the dependency's
  hash to the constant (`o4zr1e`). With `app` and `lib` requested and `base` skipped, both miss
  (`5hxanr`).
- A dependant replays a stale result after its dependency was rebuilt in another run, as every run
  that skips the dependency hashes the same constant (`5j29d1`). This one is a correctness bug: the
  replayed `app` was built against the old `lib`.

### Decision

Deferred to 3.0 (2026-11-28): everything about `--upstream` waits for v3, which changes this area a
lot. The plan below is kept as a starting point, but it was written against `master`. In 3.0,
`--no-dependencies` replaced `--upstream none` (moonrepo/moon#2760), and an ignored dependency still
hashes as `"passthrough"` (`hash_common_task_contents`).

### Plan

1. For an ignored dependency, load its last run state (`TaskRunCacheState`, with
   `cache_engine.state.load_target_state`, as `TaskRunner::new` does), and hash its `hash` as a
   passed state with the dependency's `cacheStrategy` (`dep_hash_input`). The dependant is then
   keyed on the dependency output on disk, from whichever run last built it. Computing the
   dependency's hash without running it was rejected: it costs more, and when the dependency's
   sources changed but it wasn't rebuilt, the dependant reruns against the same output.
2. When the dependency has never run, or its last run failed (`exit_code` isn't 0), keep
   `"passthrough"`, so the dependant misses.
3. `TaskRunCacheState` is in `moon_task_runner`, which depends on `moon_task_hasher`, so move it
   down to `moon_task_hasher` and re-export it.
4. On `develop-3.0`, run states are in the local objects storage (moonrepo/moon#2771), so load the
   state from there. Check that a hydrated run, from a local or remote cache, saves its hash too.

Tests: task hasher tests for an ignored dependency with and without a last run, and `moon_cli` run
tests mirroring the three cases.

## Skipping dependencies drops the order between requested tasks

Case: [`edgwlb`](https://vznjs.github.io/vx/conformance/#edgwlb), which Turborepo, Nx, and Vite Task
fail too, and the suite's newer [`uv1h3v`](https://vznjs.github.io/vx/conformance/#uv1h3v), which
isn't in the issue's list.

### Current behavior

With `--upstream none`, a requested task links none of its dependencies, including the ones that are
requested too (`ActionGraphBuilder`, `crates/action-graph/src/action_graph_builder.rs:1329`).
`moon run a:test a:build --upstream none` runs both at once, though `a:test` depends on `a:build`,
and fails as `a:build`'s output isn't there yet (`uv1h3v`). With `base ← lib ← app`,
`moon run app:build base:build --upstream none` starts `app:build` before `base:build` finishes
(`edgwlb`).

### Decision

Deferred to 3.0 (2026-11-28), like [the item above](#skipped-dependencies-hash-as-a-constant). The
plan below was written against `master`. In 3.0, `--no-dependencies` (moonrepo/moon#2760) links a
task's dependencies that are in the graph (`link_present_dependencies` in the action graph builder),
which covers `uv1h3v`. A requested task reached through a skipped one, like `base` from `app` in
`edgwlb`, still isn't linked, which is step 1 of the plan.

### Plan

1. Once every requested task is in the graph (in `ActionGraphBuilder::build`, before
   `ignored_dependencies` moves into the `ActionContext`), walk each task's ignored dependencies
   through the workspace graph. Pass through tasks that aren't in the action graph, and stop at the
   ones that are, linking each as a dependency of every node of the task.
2. A requested direct dependency is no longer ignored, so it hashes with its real state. A requested
   task reached through a skipped one (`base` from `app`) is linked for the order only: the
   dependant's hash still uses its direct dependencies, the skipped `lib` hashed as in
   [the item above](#skipped-dependencies-hash-as-a-constant).

Tests: action graph builder tests for a direct and a transitive requested dependency, and `moon_cli`
run tests mirroring both cases.

## `*` in a query doesn't match the `/` of a scoped ID

Cases: [`129zd9`](https://vznjs.github.io/vx/conformance/#129zd9),
[`9sdepe`](https://vznjs.github.io/vx/conformance/#9sdepe), and
[`819een`](https://vznjs.github.io/vx/conformance/#819een), with projects named like `@acme/core`.
Turborepo passes all three.

### Current behavior

MQL's `~` and `!~` match with a path glob (`Condition::matches`, `crates/query/src/builder.rs:52`),
where `*` doesn't match `/`. That's right for `projectSource`, but project IDs and aliases are often
scoped package names: `project~*` leaves out `@acme/core` (`129zd9`), `project~*core*` matches
nothing, so the run fails with "No tasks found" (`9sdepe`), and `project!~*utils` keeps
`@acme/utils` (`819een`). `moon query projects` on `master` shows the same. Tags and task IDs can
contain `/` too.

### Fix

Fixed on `master` (decided on 2026-11-28), for every ID field, with starbase's globs only.
`Condition::matches` now matches like patterns so that `*` (and `?`) also match `/`: a bare `*`
matches every ID without a glob, and other patterns match as path globs first, so a `**` still
matches zero components (`**/core` matches `core`). Then they match with starbase's `GlobSet`, with
`/` swapped for a character that isn't a separator, in both the pattern and the ID (but not within a
character class, like `[/-0]`, or after an escape), and `**` collapsed into `*`. The rest of the
glob syntax (`?`, `[...]`, `{a,b}`) keeps working. Copilot's review of moonrepo/moon#2828 found the
lost zero-component `**` matches and the widened class ranges. It's used for the ID fields
(`project`, `projectAlias`, `projectId`, `projectTag` or `tag`, `task`, `taskTag`, and
`taskToolchain`). The new `Condition::matches_path` keeps the path glob for `projectSource`.
`project~@acme/*` and `project~*/core` match as before, and `project~*` now includes scoped
projects. The MQL docs say how `*` matches. Tests: `moon_query`, `matches_like::*`, and
`moon_project_graph`, `query::by_project_with_a_scoped_id`.

## Workspace members with parentheses fail every command

Case: [`02etfh`](https://vznjs.github.io/vx/conformance/#02etfh), a project in `apps/my app (1)`,
which Turborepo, Nx, and Vite Task fail too. moonrepo/moon#2820 fixed it for a workspace without
toolchains, and it still passes that way, but the adapter now enables the JavaScript toolchain,
which fails differently.

### Current behavior

Reproduced on `master` with the `javascript` and `bun` toolchains: the toolchain's
`locate_dependencies_root` returns the root `package.json`'s `workspaces` as members, like
`apps/my app (1)`. `ToolchainPlugin::in_dependencies_workspace` compiles them with `GlobSet::new`
(`crates/toolchain-plugin/src/toolchain_plugin.rs:180`), and wax fails on the parentheses, so every
command fails with "Failed to create glob from pattern apps/my app (1)". wax treats
`? * $ : < > ( ) [ ] { } ,` as syntax (`wax::is_meta_character`), while the globs that npm, pnpm,
Yarn, Bun, and Cargo members use treat `$ : < > ( )` and a `,` outside braces as literal characters
(apart from extglobs like `@(a|b)`, which are rare in workspace configs).

### Fix

Fixed on `master` (decided on 2026-11-28). `normalize_member_globs` runs on the members that
`locate_dependencies_root` returns, so both places that compile or walk them
(`in_dependencies_workspace`, and `hash_manifest_contents` in the install action) get the same
globs. A member with no glob syntax (no `*`, `?`, `[`, or `{`), like `apps/my app (1)`, is a literal
path, escaped whole with the existing `starbase_utils::glob::escape`. A member with glob syntax is
kept as is, and one that still doesn't compile, like `apps/(legacy)/*`, stays an error, which names
the toolchain and the member. `LocateDependenciesRootOutput.members` documents it. Tests:
`moon_toolchain_plugin`, `member_globs::*` and
`in_dependencies_workspace::matches_a_literal_member_with_glob_syntax`.

## A package that lists itself fails the project graph

No case in the issue's list. The suite's [`iqehcx`](https://vznjs.github.io/vx/conformance/#iqehcx)
passes in the published results (moon 2.6.5), and fails in this run, where the JavaScript toolchain
adds the edge.

### Current behavior

The JavaScript toolchain's `extend_project_graph` (moonrepo/plugins,
`toolchains/javascript/src/tier2.rs`) looks up each dependency by package name, so a package that
lists itself in its `dependencies` depends on itself, and every command fails with "adding a
relationship from a to a would introduce a cycle". The adapter already leaves self entries out of
`dependsOn`.

### Fix

Fixed on `master` (decided on 2026-11-28), entirely in moon, so the plugin doesn't change.
`ProjectBuilder::build_dependencies` skips a dependency on the project's own ID or one of its
aliases, wherever it comes from (`dependsOn` in `moon.yml`, or a plugin), and logs it at the debug
level. Both workspace builders build projects with it, so neither sees the edge. Tests:
`moon_project_builder`, `graph_extending::skips_*`.

## `^:` stops at a dependency without the task

Cases: [`clhf25`](https://vznjs.github.io/vx/conformance/#clhf25),
[`c8zxlx`](https://vznjs.github.io/vx/conformance/#c8zxlx),
[`wj0sbn`](https://vznjs.github.io/vx/conformance/#wj0sbn), and also
[`hjccqa`](https://vznjs.github.io/vx/conformance/#hjccqa) and
[`u9fs3j`](https://vznjs.github.io/vx/conformance/#u9fs3j), which also need
[package cycles](#package-cycles-fail-the-project-graph). Nx and Nix pass all five, Vite Task fails
all five, and Turborepo fails all but `hjccqa`.

### Current behavior

`^:build` is the `build` task of each direct dependency that has one (`TaskDepsBuilder`,
`crates/task-builder/src/task_deps_builder.rs:61`), and is optional, so a dependency without the
task is skipped, and its own dependencies are never reached. With `app → mid → lib`, where `mid` has
no `build`, `app:build` runs without `lib:build` ("cat: ../lib/dist/out.txt: No such file or
directory", `clhf25`). The docs say it's "expanded to _all_ depended on projects"
(`website/docs/concepts/target.mdx`), meaning the direct ones.

### Decision

Not applicable (2026-11-28): moon won't support passing through a dependency that doesn't declare
the task. `^:` stays the direct dependencies, as documented. The plan that was considered walked the
dependencies breadth first, taking the task from each one that declares it, and passing through the
others.

## Package cycles fail the project graph

Cases: [`2tqi78`](https://vznjs.github.io/vx/conformance/#2tqi78),
[`g0td5n`](https://vznjs.github.io/vx/conformance/#g0td5n),
[`hjccqa`](https://vznjs.github.io/vx/conformance/#hjccqa), and
[`u9fs3j`](https://vznjs.github.io/vx/conformance/#u9fs3j). Turborepo, Nx, and Nix pass `2tqi78`
(Vite Task fails it), and every other tool that runs `g0td5n` passes it.

### Current behavior

By design since 2.5 (`website/docs/how-it-works/project-graph.mdx`, "Scope partitions"): the project
graph has a production and a development partition, each acyclic, so a cycle within one partition,
like `a` and `b` listing each other in `dependencies`, fails every command that loads the project
graph with `project_graph::would_cycle`, before any task runs. That includes a task without
dependencies (`2tqi78`), and a selection of one project in the cycle (`g0td5n`). The errors are in
`WorkspaceProjectsBuilder` (`crates/workspace/src/projects_builder.rs:482`), the sync
`WorkspaceBuilder` (`crates/workspace/src/workspace_builder.rs:504`, which also drops the edge
silently, when the cycle is found while loading), and `ProjectGraph::set_graph`
(`crates/project-graph/src/project_graph.rs:317`). Task cycles are detected separately
(`TaskGraphError::WouldCycle`), and the suite's cases that expect a failure when tasks close a cycle
pass.

### Decision

Decided on 2026-11-28: keep the error on `master`, and make it clearer. Allowing cycles is an option
for 3.0, not yet decided. `hjccqa` and `u9fs3j` keep failing either way, as they also need `^:` to
pass through dependencies without the task, which
[won't be supported](#-stops-at-a-dependency-without-the-task).

### Fix on `master`

`ProjectGraphError::WouldCycle` now names every project in the cycle, like `a → b → c → a`, found
with `find_cycle_in_scope` (a breadth first search in the partition, only when the cycle check
fails), and its help suggests making one of the dependencies a development dependency, or a
production one for a cycle of development dependencies. Each place that raises it does so, but the
sync `WorkspaceBuilder` still drops the edge instead when it finds the cycle while loading, as 3.0
removes it. Tests: `moon_project_graph`, `cycles::async_builder::names_the_whole_cycle` and
`suggests_the_production_scope_for_a_development_cycle`.

### Option for 3.0

The suite's position is that a package cycle only matters when tasks close it. To allow them:

1. Remove the cycle errors in the builders, and keep the edges.
2. Replace the `Dag` partitions with `DiGraph`s, and make `partitioned_toposort` order the strongly
   connected components (petgraph's `condensation`), and the projects within each one by ID. The
   partition APIs are only used by the project graph's own tests, and the union graph already holds
   cycles that cross partitions, so its traversals are cycle-safe.
3. Check the consumers that recurse over project dependencies: sync project actions (which guard
   with a cycle set already), `focus_for` (`moon docker`), the affected tracker, and
   `moon project-graph`.
4. It undoes the partitions' design (moonrepo/moon#2635), and changes documented behavior.

## A `^:` task that no project declares passes

Case: [`45ns7h`](https://vznjs.github.io/vx/conformance/#45ns7h), since removed from the suite.
`^:biuld` is optional by default, so when no dependency has it, the task gets no edge
(`task_deps_builder.rs:126`), and the run passes. A `^:` name that no project in the workspace
declares is likely a typo.

Won't fix (2026-11-28). The idea that was considered: when such a dependency matches no task, and no
project in the workspace declares that task ID, warn. That isn't reliable when only part of the
workspace graph is loaded.

## A task that depends on itself runs

Case: [`j4guwx`](https://vznjs.github.io/vx/conformance/#j4guwx), which Nx also fails. Not
applicable, by design (2026-11-28): `TaskDepsBuilder` skips a required dependency on the task itself
(`task_deps_builder.rs:155`), as an inherited one is common, like `implicitDeps: ['~:codegen']` in
`.moon/tasks`, which `codegen` inherits too. A `cleanup` or `wait` dependency on itself already
fails (`SelfDepRequirement`). Flagging only a self dependency written in the task's own `deps` was
considered, and not chosen.

## A package linked under another name isn't a dependency

Case: [`5q1vzj`](https://vznjs.github.io/vx/conformance/#5q1vzj): `a` depends on `"y": "link:../b"`.
No moon change: the JavaScript toolchain's `extend_project_graph` (moonrepo/plugins,
`toolchains/javascript/src/tier2.rs`) finds a dependency's project by package name first, and only
then compares `file:`, `link:`, and `portal:` paths. No package is named `y`, so `a` gets no edge,
and `a:build` starts beside `b:build`. Turborepo, Nx, and Vite Task fail it too.

Decided on 2026-11-28: a plugin change, for later, on its `master` and `moon-v3`. For `file:`,
`link:`, and `portal:` dependencies, when no package has the dependency's name, take the package
whose root is the resolved path. Aliases (`"y": "workspace:b@*"`, `"y": "npm:b@^1"`) are left out
for now.

## Task names with `:`, `[`, `]`, or spaces

Cases: [`cdkejl`](https://vznjs.github.io/vx/conformance/#cdkejl),
[`mk8gsy`](https://vznjs.github.io/vx/conformance/#mk8gsy), and
[`8vbzr6`](https://vznjs.github.io/vx/conformance/#8vbzr6) (`:`), which the suite now marks as not
applicable to moon, and [`dmrgy4`](https://vznjs.github.io/vx/conformance/#dmrgy4)
(`t--src/app/[id]/page`), plus the suite's newer
[`6yu3nm`](https://vznjs.github.io/vx/conformance/#6yu3nm) (`build all`). Not applicable: a task ID
is an identifier (letters, digits, `/`, `.`, `_`, `-`, and a leading `@`, from starbase_id), and a
target is `project:task`. `dmrgy4` fails to load `moon.yml` ("Invalid target
~:t--src/app/[id]/page"), and `6yu3nm` fails to parse the target argument. Decided on 2026-11-28.
Feedback for the suite: mark both as not applicable, like the `:` cases.

## A bare name doesn't select a scoped project

Case: [`b2d5f9`](https://vznjs.github.io/vx/conformance/#b2d5f9), since removed from the suite. Not
applicable: `project=core` matches a project whose ID or alias is exactly `core`, which is how moon
targets projects everywhere. A scoped project is selected by its full ID or alias, or with
`project~*/core`, which already matches `@acme/core`.

## Cases that pass with moon 2.6.6

[`y2biw5`](https://vznjs.github.io/vx/conformance/#y2biw5),
[`j3e9fc`](https://vznjs.github.io/vx/conformance/#j3e9fc),
[`hy9v5c`](https://vznjs.github.io/vx/conformance/#hy9v5c) (tags), and
[`oubn7u`](https://vznjs.github.io/vx/conformance/#oubn7u) pass with moon 2.6.6 and the suite at
`vznjs/vx@b86b78f`. The published results are from moon 2.6.5 and an older adapter. `oubn7u` passes
since the adapter uses `--query 'project=[docs,app]'`, as we suggested on the issue. What failed the
tag cases before wasn't found, and nothing in moon needs to change for them.

## Other Task graph cases that fail

Newer cases, not in the issue's list, from the same run:

- [`iqehcx`](https://vznjs.github.io/vx/conformance/#iqehcx):
  [a package that lists itself](#a-package-that-lists-itself-fails-the-project-graph).
- [`uv1h3v`](https://vznjs.github.io/vx/conformance/#uv1h3v):
  [the order between requested tasks](#skipping-dependencies-drops-the-order-between-requested-tasks).
- [`6yu3nm`](https://vznjs.github.io/vx/conformance/#6yu3nm):
  [task names with spaces](#task-names-with----or-spaces).
- [`0jnt83`](https://vznjs.github.io/vx/conformance/#0jnt83): by design. Two tasks share a mutex,
  and the first one fails. `moon run` stops at the first failure (`--on-failure bail`), so the task
  waiting for the mutex is skipped, as any other task that hasn't started would be. With
  `moon exec --on-failure continue`, both run, one at a time, so the mutex is released.
- [`wolso6`](https://vznjs.github.io/vx/conformance/#wolso6),
  [`ngum01`](https://vznjs.github.io/vx/conformance/#ngum01),
  [`wsmtgm`](https://vznjs.github.io/vx/conformance/#wsmtgm),
  [`bwvsmk`](https://vznjs.github.io/vx/conformance/#bwvsmk),
  [`3val00`](https://vznjs.github.io/vx/conformance/#3val00),
  [`lh9f3k`](https://vznjs.github.io/vx/conformance/#lh9f3k),
  [`tdpm9n`](https://vznjs.github.io/vx/conformance/#tdpm9n),
  [`pl3io2`](https://vznjs.github.io/vx/conformance/#pl3io2), and
  [`4380t8`](https://vznjs.github.io/vx/conformance/#4380t8): more
  [servers](#servers-behind-wait-dependencies), which time out the same way. Phase A should also
  stop a server after the server that uses it (`3val00`), treat its exit code after a stop as a
  success (`lh9f3k`), and stop servers that closed their output streams (`wolso6`, `ngum01`).
  `4380t8` (a server that quits when its stdin ends) wasn't checked further.

## Feedback for the suite

For a later comment on moonrepo/moon#2818, from the Task graph audit:

- **Not applicable to moon:**
  - `clhf25`, `c8zxlx`, `wj0sbn`, `hjccqa`, and `u9fs3j`: `^:` takes the task from each direct
    dependency only, and doesn't pass through a dependency without the task.
  - `j4guwx`: a required dependency of a task on itself is skipped, as inherited ones are common.
  - `dmrgy4` and `6yu3nm`: a task ID can't hold `[`, `]`, or spaces, like the `:` cases the suite
    already exempts.
- **Pass with moon 2.6.6 and the current adapter:** `y2biw5`, `j3e9fc`, `hy9v5c`, and `oubn7u`, so
  moon's output for the tag cases is no longer needed.
- **`0jnt83`:** `moon run` stops at the first failure, so the task waiting for the mutex is skipped.
  It passes when the run continues past failures (`moon exec --on-failure continue`).
- **Fixed in v2.6.7 (moonrepo/moon#2828):** the scoped ID queries (`129zd9`, `9sdepe`, `819een`),
  `02etfh` with the JavaScript toolchain, and `iqehcx`, plus a clearer error for package cycles.
- **Planned for 3.0:** the servers.
- **Deferred to 3.0:** the cases that skip dependencies (`o4zr1e`, `5j29d1`, `5hxanr`, `edgwlb`,
  `uv1h3v`). 3.0's `--no-dependencies` already covers `uv1h3v`.
