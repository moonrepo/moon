# Affected tracking: status and gaps

An audit of how moon determines which projects and tasks are affected by a change, compared with
other build systems and task runners (Nx, Turborepo, Rush, Bazel, Buck2, Pants). Written on
2026-10-06 against `3.0-async-exp` at `4a2b28f854`, after the tracker performance work in
moonrepo/moon#2746. Updated on 2026-12-07 to match the code on `3.0-tc-improvements2`. Code is
referenced by file and function, as line numbers drift.

## Status

As of 2026-12-07, on `3.0-tc-improvements2`.

| Item                                                                                          | Status      | Reasoning                                                                                                                                                                                                                 |
| --------------------------------------------------------------------------------------------- | ----------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [1. Lockfile-only changes select nothing](#1-lockfile-only-changes-select-nothing)            | Partly done | moonrepo/moon#2788 (`50b00887ce`) selects tasks on lockfile changes, coarsely (see below). The precise, per-dependency version isn't built.                                                                               |
| Parse lockfiles at base and head, and mark the tasks whose resolved dependencies differ       | Not done    | Not started. Nothing reads a lockfile at the base revision.                                                                                                                                                               |
| Wire up `ManifestDepsInput`                                                                   | Not done    | Still commented out of the `Input` enum (`crates/config/src/shapes/input.rs`).                                                                                                                                            |
| Mark tasks affected on lockfile changes, until then                                           | Done        | moonrepo/moon#2788 (`50b00887ce`): tasks inherit an `affectedOnly` `.../{manifests,lockfiles}` glob from their toolchains, so a change selects that toolchain's tasks. Toolchains can opt out.                            |
| [2. `moon ci` doesn't run dependents by default](#2-moon-ci-doesnt-run-dependents-by-default) | Done        | moonrepo/moon#2760 (`fe90e9df20`): `--affected-depth` (default `deep`) replaced `-g`, so dependents reached through task `deps` are affected in `moon ci`. `--downstream` became `--dependents` (default `none`).         |
| Promote tasks through project-level relations (moonrepo/moon#2499)                            | Skipped     | Miles skipped project-edge propagation for now, in the graph depth rework (2026-10-10). The docs don't point to `^:build` as the workaround yet.                                                                          |
| [3. Default branch pushes only diff `HEAD~1`](#3-default-branch-pushes-only-diff-head1)       | Not done    | Not started. `ci_env` v0.5.3's GitHub provider still has no base on push events, and the docs have no `MOON_BASE` last-green strategy.                                                                                    |
| [4. Fallbacks are inconsistent](#4-fallbacks-are-inconsistent)                                | Not done    | Not started, none of the three fixes below.                                                                                                                                                                               |
| One missing-history policy for exec and query commands                                        | Not done    | Exec commands still disable affected (`CiNoShallowHistory` is still commented out), while queries still get an empty file list.                                                                                           |
| Catch diff failures (moonrepo/moon#2642)                                                      | Not done    | An `exec_diff` error still aborts the run.                                                                                                                                                                                |
| Choose local vs. remote the same way for every `--affected` spelling                          | Not done    | `AffectedOption::is_local` still uses `moon_common::is_local()`, and the chosen mode isn't printed.                                                                                                                       |
| [5. Task definition edits aren't changes](#5-task-definition-edits-arent-changes)             | Not done    | Not started, needs a design. Edits to `.moon/tasks/**`, or to `moon.*` with explicit inputs, still select nothing. Toolchain bumps already did, as `/.moon/{extensions,toolchains}.*` is an implicit input of every task. |
| [6. Env var inputs are presence-based](#6-env-var-inputs-are-presence-based)                  | Not done    | Not started. `is_task_directly_affected` still checks for a non-empty value, and nothing compares against a previous run.                                                                                                 |
| 7. Larger bets: observed or sandboxed inputs                                                  | Skipped     | Not planned, per the doc.                                                                                                                                                                                                 |
| 7. Larger bets: coverage-based or predictive test selection                                   | Skipped     | Not planned, per the doc. `affectedFiles` remains the hand-off to test runners.                                                                                                                                           |
| 7. Larger bets: VCS other than Git                                                            | Skipped     | Not planned, per the doc.                                                                                                                                                                                                 |
| Docs drift: `concepts/affected.mdx` mentions `git status`, Mercurial, and Subversion          | Not done    | Still there. moonrepo/moon#2841 (on `master` only) clarified `query changed-files` instead.                                                                                                                               |
| Docs drift: `guides/ci.mdx` says dependents run                                               | Done        | moonrepo/moon#2760 (`fe90e9df20`): it now says dependents only run when affected and requested, or with `--dependents`.                                                                                                   |

## Summary

moon is a "git diff → owning task → relations" system, like Nx and Turborepo. It's ahead of them in
three places:

- It selects individual tasks by their inputs, by default. Turborepo only offers this behind the
  `futureFlags.affectedUsingTaskInputs` flag, and Nx selects whole projects.
- Its cache hashes each project's resolved lockfile dependencies.
- It supports opt-in early cutoff, through `cacheStrategy: outputs`.

Its gaps are changes that a diff against HEAD's graph can't see (task definitions) or only sees
coarsely (lockfiles, which select every task of their toolchain), and fallbacks that behave
inconsistently.

## What's supported

### Change detection

- Git only ([crates/vcs/src/git](../../crates/vcs/src/git)).
- Diffs from the merge-base of base and head. When no merge-base can be resolved (shallow clones,
  unfetched bases), it diffs against the base directly, with a warning
  (`Git::get_changed_files_between_revisions` in
  [git_client.rs](../../crates/vcs/src/git/git_client.rs)).
- Base and head come from `--base`/`--head`, `--affected=<base>:<head>`, `MOON_BASE`/`MOON_HEAD`, or
  exec plans. In CI, the PR base and head are detected automatically through `ci_env`
  (`load_changed_files` in [exec.rs](../../crates/app/src/commands/exec.rs)). Otherwise the base
  defaults to `vcs.defaultBranch`.
- In CI on the default branch, it compares `HEAD~1` against `HEAD`
  (`query_changed_files_without_stdin` in
  [changed_files.rs](../../crates/app/src/queries/changed_files.rs)).
- Outside of CI, `--affected` only considers the working tree (staged, unstaged, and untracked
  files). In CI it compares the branch against the base. `--affected=local` and `--affected=remote`
  override this.
- `--status` filters by kind of change (added, deleted, modified, staged, unstaged, untracked).
- `--stdin` accepts a newline-separated list or JSON, so external tools can supply the changed files
  (`query_changed_files_with_stdin` in
  [changed_files.rs](../../crates/app/src/queries/changed_files.rs)).
- Diffs run with `--no-renames`, so a move is a delete plus an add, and both paths count
  (`GitTree::exec_diff` in [tree.rs](../../crates/vcs/src/git/tree.rs)).
- Submodules are diffed between their recorded commits.

### Matching changes

- Tasks are matched individually, by their own inputs:
  - files and globs (output globs act as exclusions)
  - file groups
  - inputs from other projects (`project://dep`, or `^` for dependencies), filterable by group or
    glob
  - file inputs that only match when the file's content matches a regex
  - environment variables, including `$VAR_*` globs
  - `implicitInputs` in `.moon/tasks/*` (`InheritedTasksConfig` in
    [inherited_tasks_config.rs](../../crates/config/src/inherited_tasks_config.rs))
  - `affectedOnly` inputs, which only determine whether the task is affected, and are left out of
    its hash and affected files (moonrepo/moon#2788)
- Tasks inherit an `affectedOnly` parent traversal glob of their toolchains' manifest and lockfile
  names, like `.../{Cargo.lock,Cargo.toml}`, so a change to one in the project, or in any parent
  directory up to the workspace root, affects the task (`TasksBuilder::inherit_toolchain_inputs`,
  moonrepo/moon#2788). Toolchains can opt out with `inject_task_inputs`.
- Every task also has an implicit `/.moon/{extensions,toolchains}.*` input
  (`TasksBuilder::inherit_global_inputs`).
- Tasks without configured inputs default to `**/*` in their project. Root-level tasks in a monorepo
  default to no inputs, and `inputs: []` means never affected. Neither inherits toolchain inputs
  (`TasksBuilder::build_task` in
  [tasks_builder.rs](../../crates/task-builder/src/tasks_builder.rs)).
- Projects are matched by directory, through an index of project sources. A root-level project is
  affected by any file that isn't dot-prefixed.
- `runInCI` (`always`, `only`, `skip`, `false`) bypasses the checks in CI.

### Propagation

Graph depth was split into 3 independent options in moonrepo/moon#2760, which removed the
`--upstream`, `--downstream`, and `--include-relations` (`-g`) options.

- Affected state only flows from an affected task or project to its dependents, never back to its
  dependencies. Tasks propagate through task `deps`, and projects through `dependsOn`. An affected
  task also marks its project.
- `--affected-depth` (`-d`) limits how far it flows: `none`, `direct`, `deep`, or a number of hops.
  It defaults to `deep` for exec-based commands, including `moon ci`. It only changes which of the
  selected tasks count as affected, and never adds tasks.
- `--dependents` adds the dependents of the selected targets, up to a depth. It defaults to `none`,
  and `--query` bounds it.
- The transitive dependencies of a selected task always run, without being marked affected, like in
  other tools. `--no-dependencies` skips the ones that weren't selected themselves, while still
  ordering the tasks that are in the graph.
- Relationships are walked in one breadth-first pass, starting from every directly affected task or
  project, so each dependent is marked at its minimum distance.
- Every mark records its reason (file, env var, dependency and its distance in hops, or always
  affected), which `moon query affected` reports. This is similar to bazel-diff's directly vs.
  indirectly impacted targets.

### Caching

- The task hash covers the command, args, env, input file contents, input env values, outputs,
  toolchains, and dependency hashes
  ([task_fingerprint.rs](../../crates/task-hasher/src/task_fingerprint.rs)).
- Toolchains hash each project's manifest dependencies, plus the resolved lockfile versions when
  `hasher.optimization` is `accuracy` (`apply_toolchain_dependencies` in
  [task_hashing.rs](../../crates/task-hasher/src/task_hashing.rs)).
- Early cutoff is opt-in per dependency. `cacheStrategy: outputs` hashes the dependency's outputs
  instead of its hash, and `ignored` makes the dependency an ordering-only edge
  (`TaskDependencyCacheStrategy` in [task_config.rs](../../crates/config/src/task_config.rs)). The
  default is `hash`, or `ignored` when the dependency has no outputs.

### Hand-off to other tools

- The `affectedFiles` task option passes the matched files to the command as args or env, with glob
  filters, a project boundary toggle, and a fallback to the task's inputs
  (`TaskOptionAffectedFilesConfig` in
  [task_options_config.rs](../../crates/config/src/task_options_config.rs)). Test runners can then
  do their own selection (e.g. `jest --findRelatedTests`).

## Gaps

Ordered by impact.

### 1. Lockfile-only changes select nothing

At the audit, a root lockfile in a monorepo wasn't in any project's default inputs, and toolchains
only used lockfiles for hashing, Docker scaffolding, and toolchain detection. An `npm update` or
`cargo update` that only touched the lockfile marked no tasks as affected, so `moon ci` ran nothing.
This erred in the unsafe direction. Nx and Turborepo mark everything affected on any lockfile change
by default, and Nx can narrow that down with
`pluginsConfig["@nx/js"].projectsAffectedByDependencyUpdates: "auto"`.

Since moonrepo/moon#2788, each task inherits an `affectedOnly` glob of its toolchains' manifest and
lockfile names, like `.../{Cargo.lock,Cargo.toml}`, which matches them in the project or any parent
directory (`TasksBuilder::inherit_toolchain_inputs`). A lockfile change now selects every task of
that toolchain, in every project in or below the lockfile's directory. That's safe, but coarse: a
`cargo update` of one crate selects every Rust task.

The precise version is half built:

- `ManifestDepsInput` (`manifest://<toolchain>?deps=...`, "dependencies to compare against when
  determining affected status") exists with tests, but is commented out of the `Input` enum
  ([input.rs](../../crates/config/src/shapes/input.rs)).
- The hasher already parses each project's manifests and resolved lockfile dependencies, through the
  toolchain plugins.

Fix:

- [ ] Parse the lockfile at both the base (`git show <base>:<path>`) and head, through the
      toolchain's `parse_lock`.
- [ ] Mark the tasks (and projects) whose resolved dependencies differ.
- [ ] Wire up `ManifestDepsInput` for explicit control, or apply it implicitly per toolchain.
- [x] Until then, consider marking everything affected on lockfile changes, like Nx and Turborepo.
      Done in moonrepo/moon#2788, for the tasks of the lockfile's toolchains.

### 2. `moon ci` doesn't run dependents by default

At the audit, `moon ci` set `--downstream=direct` "for regression checks", and the CI guide said
dependents run. But relation marks only counted with `-g`, so a dependent only ran when its own
inputs changed.

moonrepo/moon#2760 fixed this. Affected state now flows through relations by default, as
`--affected-depth` replaced `-g` and defaults to `deep`. The builder's `is_task_affected`
([select.rs](../../crates/action-graph/src/builder/select.rs)) counts relation marks unless the
depth is `none`. `moon ci` selects every task and runs the affected ones, so a task that depends on
an affected task, through `deps`, is affected and runs too. `--downstream` was replaced with
`--dependents`, which defaults to `none`, as affected dependents are already selected. The CI guide
was updated to match.

Related: project-level relations (`dependsOn`, or Cargo path dependencies added by the Rust plugin)
mark dependent projects, but never cause their tasks to run (moonrepo/moon#2499). Only task `deps`
edges propagate to tasks. Propagating through project edges was skipped for now, during the graph
depth rework (2026-10-10).

Fix:

- [x] Turn on relations in `moon ci` whenever downstream isn't `none`, or count scope-derived marks.
      Done in moonrepo/moon#2760, through `--affected-depth`.
- [ ] Decide whether project-level relations should promote tasks, or document task `deps` (e.g.
      `^:build`) and `project://` inputs as the way to propagate.

### 3. Default branch pushes only diff `HEAD~1`

`ci_env`'s GitHub provider returns no base on push events, so moon falls back to comparing `HEAD~1`.
Pushes that contain several commits, and commits whose previous CI run failed, are under-selected.

Prior art: Nx's `nx-set-shas` action uses the SHA of the last successful workflow run, and GitHub's
push event payload (`$GITHUB_EVENT_PATH`) includes the pre-push `before` SHA.

Fix:

- [ ] Read the push event's `before` SHA where the provider exposes it.
- [ ] Document `MOON_BASE` with a last-green-commit strategy for other providers.

### 4. Fallbacks are inconsistent

- A shallow clone without a base makes exec commands disable affected filtering and run everything
  (`load_changed_files` in [exec.rs](../../crates/app/src/commands/exec.rs), where the
  `CiNoShallowHistory` error is commented out). But `moon query affected`, `moon query projects`,
  and `moon query tasks` receive an empty file list and report nothing affected (the
  `check_shallow!` macro in [changed_files.rs](../../crates/app/src/queries/changed_files.rs)), so
  scripts that gate on query output silently skip all work.
- When the base or head commit is missing (GitLab merge trains with shallow fetches), `git diff`
  fails and aborts the whole run, as `exec_diff` has no recovery (moonrepo/moon#2642).
- Bare `--affected` picks local vs. remote mode from CI detection alone, but `--affected=true` and
  `MOON_AFFECTED=true` go through `moon_common::is_local()`, which also treats SSH, devboxes, and
  headless sessions as remote (`AffectedOption::is_local` in
  [app_options.rs](../../crates/app/src/app_options.rs)). In those environments, the two spellings
  compare against different things (working tree vs. base branch).

Fix:

- [ ] Pick one policy for missing history, ideally a loud warning plus treating everything as
      affected, and apply it to both exec and query commands.
- [ ] Catch diff failures and degrade the same way.
- [ ] Make every spelling of `--affected` choose local vs. remote the same way, and print which mode
      was chosen.

### 5. Task definition edits aren't changes

Changing a task's definition changes its hash, but doesn't select it. For example:

- editing an inherited task in `.moon/tasks/*`
- editing a project's `moon.*` when the task has explicit inputs

Dot-prefixed paths don't even trigger the root-level project rule. Toolchain changes aren't a gap,
as every task has an implicit `/.moon/{extensions,toolchains}.*` input, so bumping a toolchain
version selects every task.

Fix:

- [ ] Coarse: treat the config files that define a task as implicit inputs.
- [ ] Precise: compare task definitions between base and head, like bazel-diff and
      target-determinator do with target hashes. For example, record hashes without file inputs on
      the base commit's CI run, and diff against them.

### 6. Env var inputs are presence-based

A `$VAR` input counts as changed whenever the variable is set and non-empty
([concepts/affected.mdx](../../website/docs/concepts/affected.mdx)). A variable that's always set in
CI keeps the task permanently affected, and a change in value is never detected.

Fix:

- [ ] Compare against the input env values recorded on the last run (or on the base commit's run).

### 7. Larger bets (not planned)

- Observed or sandboxed inputs. Inputs are declared only, so an undeclared input goes stale
  silently. Prior art: BuildXL's observed file accesses, tup, and `go test`'s recorded file and env
  reads.
- Coverage-based or predictive test selection. Only possible today by handing files to the test
  runner with `affectedFiles`.
- Any VCS other than Git.

## Docs drift

- [ ] The "Files" section of [concepts/affected.mdx](../../website/docs/concepts/affected.mdx) says
      changes come from `git status`, and mentions Mercurial and Subversion. Only Git is
      implemented, and the diff is merge-base based.
- [x] [guides/ci.mdx](../../website/docs/guides/ci.mdx) says dependents run (see gap 2). Updated in
      moonrepo/moon#2760: dependents only run when they're affected and requested, or with
      `--dependents`.

## Suggested order

1. Gap 4: small. Gap 2, which was first with it, is done.
2. Gap 1: lockfile changes are now selected coarsely, and the precise version is half built.
3. Gap 3: a CI environment change.
4. Gap 5: needs a design discussion.

## Verification

All findings come from reading the code at `4a2b28f854`, and were rechecked by reading the code on
`3.0-tc-improvements2` on 2026-12-07. Gap 2 and the merge-train failure in gap 4 were reproduced
while investigating moonrepo/moon#2198 and moonrepo/moon#2642. Gap 2 has since been fixed, and the
code path of gap 4 hasn't changed. The rest were not reproduced.
