# Changelog

## Unreleased

#### 💥 Breaking

- **CLI**
  - Reworked how `moon run`, `moon exec`, `moon ci`, and `moon check` traverse the graph, by
    splitting the previous `--upstream` and `--downstream` options into 3 independent concepts.
    [Learn more about graph depth](https://moonrepo.dev/docs/concepts/affected#graph-depth).
    - Added an `--affected-depth <DEPTH>` option (`-d`, `MOON_AFFECTED_DEPTH`), that controls how
      far affected state propagates from an affected task to its dependents. Defaults to `deep`.
      This only changes which tasks count as affected, and never adds tasks.
    - Added a `--dependents <DEPTH>` option, that adds the dependents of every selected target as
      primary targets. Defaults to `none`. It replaces the `--downstream` option, which has been
      removed.
    - Added a `--no-dependencies` option, that does not insert dependency tasks that were not
      selected themselves. The ordering between the tasks that are in the graph is still honored.
    - Removed the `--upstream` (and `--dependencies`) option, as dependencies are now always ran.
      Use `--no-dependencies` instead of `--upstream none`.
    - Removed the `-g`/`--include-relations` option (and `MOON_INCLUDE_RELATIONS`), as affected
      state now always propagates through relations, use `--affected-depth` to limit it. The
      "Tracking affected tasks" step now always reports tasks affected through a dependency.
  - `moon ci` no longer runs the direct dependents of affected tasks by default, as affected
    dependents that match the requested targets are already selected through `--affected-depth`.
    Pass `--dependents direct` to restore the previous behavior.
  - `moon action-graph`, `moon project-graph`, and `moon task-graph` `--dependents` now requires a
    depth, like `--dependents deep`. For the project and task graphs, the previous flag included all
    dependents (`deep`).
  - `moon query affected`, `moon query projects`, and `moon query tasks` replaced `--downstream`
    with `--dependents <DEPTH>`. `moon query projects` and `moon query tasks` replaced `--upstream`
    with `--dependencies <DEPTH>`, while `moon query affected` no longer supports it. The
    `--downstream` and `--upstream` options have been removed.
  - The JSON output of `moon query affected` (and the `affected` state in the options of
    `moon query projects|tasks`) replaced the `upstream`, `downstream`, and `projects` fields of an
    affected task, and the `upstream` and `downstream` fields of an affected project, with a single
    `dependencies` field, the affected dependencies that it was reached through. The
    `@moonrepo/types` types have been updated to match.
- **Code generation**
  - Updated the template engine, [Tera](https://keats.github.io/tera/), to v2, which includes
    breaking syntax changes for template files.
    [View the Tera migration guide](https://github.com/Keats/tera/blob/master/MIGRATION.md).
    - Macros have been replaced with components. A `{% macro %}` must be rewritten as a
      `{% component %}`, which no longer needs an `{% import %}`, and is called like
      `{{ <name arg="value" /> }}`.
    - Array items must be accessed with brackets, like `list[0]`, instead of `list.0`.
    - Some built-in filters and functions have been renamed, like `as_str` to `str`, or removed,
      like `date`, `now`, `slugify`, `get_env`, `map`, and `filter`. The `json_encode` filter is
      still available.
    - Includes, parent templates, filters, and functions must now exist when a template is loaded,
      instead of when it's rendered.
    - Objects are now rendered as maps, like `{"key": "value"}`, instead of `[object]`, and strings
      within arrays are now quoted.
- **Configuration**
  - Removed the `remote.cache.verifyIntegrity` setting. Use `cache.cas.verifyIntegrity` instead.
  - Removed the `bitbucket-legacy` provider for the `vcs.provider` setting. Use `bitbucket` instead.
  - Replaced the `allowFailure` and `expectFailure` task options with a single `onFailure` option,
    that accepts `allow` or `expect`. Use `onFailure: allow` instead of `allowFailure: true`, and
    `onFailure: expect` instead of `expectFailure: true`. The old options have been removed, and
    fail validation. A task's `onFailure` overrides an inherited value, instead of conflicting with
    it. The task options in `moon task --json` and the `@moonrepo/types` types have been updated to
    match.
  - Replaced the `mutex` task option with a `lock` option, that accepts an object with a `type` and
    `name`, like `lock: { type: 'mutex', name: 'db' }` instead of `mutex: 'db'`. A `mutex` lock
    allows 1 task at a time within the moon process (the previous behavior), a `file` lock allows 1
    task at a time across all moon processes in the workspace, and a `semaphore` lock allows up to
    `permits` tasks at a time (defaults to 8) within the moon process. Tasks only share a lock when
    its type, name, and permits all match. The old option has been removed, and fails validation.
    `moon migrate v3` replaces it with an equivalent `mutex` lock. The task options in
    `moon task --json`, the `mutex-acquisition` operation in run reports (now `lock-acquisition`),
    and the `@moonrepo/types` types have been updated to match.
  - Renamed the `generator` setting in `.moon/workspace.*` to `codegen`. Use `codegen.templates`
    instead of `generator.templates`. The old setting has been removed, and fails validation. The
    `GeneratorConfig` types in `@moonrepo/types` have been renamed to `CodegenConfig`.
  - The `pipeline.syncProjects` and `pipeline.syncWorkspace` settings now also apply to `moon sync`
    and `moon sync projects`, which previously synced regardless. The `SyncProject` and
    `SyncWorkspace` actions are now always in the action graph, and are skipped when disabled,
    instead of being left out of it.
  - The `InstallDependencies` actions are now always in the action graph, and are skipped when
    disabled with `pipeline.installDependencies`, instead of being left out of it. As a result, when
    disabled, toolchains still locate their dependencies root, so that tasks are hashed with it, and
    still setup their environment in it (`SetupEnvironment`), like when installing is enabled.
  - HCL configuration files now fail to parse when a string contains a `\b`, `\f`, or `\/` escape,
    as they aren't valid HCL escape sequences.
  - A task with only environment variable `inputs`, like `inputs: ['$STAGE']`, now keeps the default
    `**/*` input, instead of no longer hashing any file, excluding root-level tasks in a monorepo. A
    `**/*` input next to environment variables is also treated as the default, so changes to any
    `moon.*` file within the project, nested ones included, don't invalidate the hash, unless the
    file is also an explicit input. The default is added before implicit inputs, so an `@in` index
    that references an implicit input shifts by one. For a task to depend on environment variables
    without the default `**/*` input, reference them through a file group with the `@envs` token
    instead. ([#2894](https://github.com/moonrepo/moon/issues/2894))
- **Execution plans**
  - Replaced the `affected.includeRelations` field with `affected.depth`, the `graph.downstream`
    field with `graph.dependents`, and the `graph.upstream` field with the new
    `graph.noDependencies` field. The old fields have been removed, and plans that use them fail to
    parse.
- **Experiments**
  - Removed the `asyncAffectedTracking` experiment, as the asynchronous affected tracker is now
    always used, and the synchronous tracker has been removed. The setting must be removed from
    `.moon/workspace.*`, as unknown settings fail validation, and the
    `MOON_EXPERIMENT_ASYNC_AFFECTED_TRACKING` environment variable no longer has any effect.
  - Removed the `asyncGraphBuilding` experiment, as the project and task graphs are now always built
    asynchronously, and the synchronous graph builder has been removed. The setting must be removed
    from `.moon/workspace.*`, as unknown settings fail validation, and the
    `MOON_EXPERIMENT_ASYNC_GRAPH_BUILDING` environment variable no longer has any effect. If it was
    disabled to work around a dependency cycle error, the cycle must now be broken, or one of its
    edges moved to a different dependency scope, so that it crosses the production and development
    partitions.
  - Removed the `casOutputsCache` experiment, as task outputs are now always stored in the local
    content-addressable store, and the `.tar.gz` archive cache has been removed. The setting must be
    removed from `.moon/workspace.*`, as unknown settings fail validation, and the
    `MOON_EXPERIMENT_CAS_OUTPUTS_CACHE` environment variable no longer has any effect. The legacy
    `.moon/cache/hashes` and `.moon/cache/outputs` directories are automatically removed.
  - Removed the `explicitTaskOutputStyle` experiment, as a task's `outputStyle` option is now always
    applied, including to primary targets (those passed on the command line), which previously
    ignored it and always displayed their output. The `--output-style` option still overrides it for
    every task. The setting must be removed from `.moon/workspace.*`, as unknown settings fail
    validation, and the `MOON_EXPERIMENT_EXPLICIT_TASK_OUTPUT_STYLE` environment variable no longer
    has any effect.
  - Removed the `nativeFileHashing` experiment, as files are now always hashed natively within
    moon's task pool, and hashing files through the VCS has been removed. The setting must be
    removed from `.moon/workspace.*`, as unknown settings fail validation, and the
    `MOON_EXPERIMENT_NATIVE_FILE_HASHING` environment variable no longer has any effect.
- **Projects and tasks**
  - Fields that are the default value are now omitted when projects and tasks are serialized to
    JSON, like in `moon project --json`, `moon task --json`, and `moon query projects|tasks`. This
    includes most task `options` (like `cache`, `persistent`, and `runInCI`), a project's
    `language`, `layer`, and `stack` when they're `unknown`, and empty file group lists. A missing
    field is its default value, and the `@moonrepo/types` types have been updated to match.
  - A project's `inherited` field, the configs it inherited from `.moon/tasks`, is now only included
    in `moon project --json`. Other output, like `moon projects --json`, `moon query projects`, and
    `moon project-graph --json`, includes the paths of those configs in a new `inheritedFrom` field
    instead.
- **Toolchains**
  - Stabilized the Python (`python`, `pip`, `poetry`, and `uv`), Ruby (`ruby`), and Nub (`nub`)
    toolchains. They must now be configured with their stable identifier, like `python` instead of
    `unstable_python`, as the `unstable_` identifiers no longer resolve to a built-in plugin, and
    fail to load without a `plugin` locator. Run `moon migrate v3` to rename them in
    `.moon/toolchains.*`, and in the `toolchains` settings of projects, tasks, and `inheritedBy`.
  - Removed the `installed` field from `SetupToolchainOutput`, and the `toolchain_workspace_config`
    field from `SyncProjectInput`, in the toolchain plugin API. Use the PDK's
    `load_toolchain_config` function for the workspace-level configuration instead. Plugins built
    with a previous version of the plugin API must be updated, as they fail to read the input of
    `sync_project`. A `SetupToolchain` action that sets up an already installed tool now passes,
    instead of being skipped.
  - The PDK's `MoonContext::get_absolute_path` method now resolves a relative path from the
    workspace root, instead of the current working directory, so that the result no longer depends
    on the directory that moon was run from.
  - Reworked the `define_requirements` function of the toolchain plugin API, so that each required
    toolchain controls how it's ordered. The `requires` field is now a list of
    `ToolchainRequirement`s, each with an `id`, and a `setup_toolchain`, `setup_environment`, and
    `install_dependencies` phase (`before` or `after`), which is when the required toolchain's
    action runs, relative to the same action of the toolchain that requires it. An omitted or `null`
    phase doesn't order that action. The `for_setup_environment` and `for_setup_toolchain` fields
    have been removed, and plugins built with a previous version of the plugin API must be updated.
  - Installing dependencies no longer implicitly waits for the toolchains and environments that a
    toolchain requires to be setup after its own (like Node.js and the package manager after
    JavaScript). A toolchain whose install runs another toolchain must now require it with an
    `install_dependencies` phase of `before`.
  - Added an `inheritable_dependencies` field to `ParseManifestOutput` in the toolchain plugin API,
    for the dependencies that packages in a workspace can inherit, like Cargo's
    `[workspace.dependencies]`, which aren't dependencies of the root package itself. Inherited
    dependencies are now only resolved from this field, of the dependencies root's manifest (or the
    project's own manifest when it's the root), in any scope, instead of from the same scope of the
    root manifest's dependencies. Plugins that return inherited dependencies must return the
    versions they inherit in this field.

#### 🚀 Updates

- **Action graph**
  - Graph depths (`--affected-depth`, `--dependents`, and the query `--dependencies` options) now
    accept a number of hops, in addition to `none`, `direct`, and `deep`. For example,
    `--affected-depth 2` only affects dependents up to 2 hops away from an affected task.
  - The "Building action graph" step now logs the affected depth, dependents depth, and whether
    dependencies are skipped.
  - The `--query` option now also bounds the dependents added by `--dependents`. Dependents in
    projects that don't match the query are no longer added, nor traversed through to reach their
    own dependents. Explicitly selected targets and affected state are not bounded by it.
  - The "Tracking affected tasks" step now reports how many hops away a task that was affected
    through a dependency is, like `(2 hops away)`. Affected projects and tasks in the JSON output of
    `moon query affected` also include a `distance` field, which is `0` when directly affected.
  - When a toolchain's environment is setup, the environments of the toolchains that it requires
    (from `define_requirements`, with a `setup_environment` phase) are now also setup, in the same
    dependencies root, before or after it. For example, the Node.js package manager and Deno
    toolchains implement `setup_environment` (like importing Yarn plugins), which never ran before,
    as they don't locate a dependencies root (the JavaScript toolchain does).
  - Reworked how a toolchain's actions are linked. A task depends on the install dependencies action
    of each of its toolchains, and a toolchain without an action falls through to its next one:
    install dependencies to setup environment (in a dependencies root), setup environment to setup
    toolchain, and setup toolchain (when it's not tier 3) to sync workspace. A toolchain that falls
    through no longer inserts an action of its own, only to order the toolchains it requires, and
    its dependents now wait for those directly. A setup environment action that depends on a setup
    toolchain or another environment no longer also depends on the workspace sync directly.
    [Learn more](https://moonrepo.dev/docs/how-it-works/action-graph#how-toolchain-actions-are-linked).
  - The install dependencies actions of the toolchains that a toolchain requires (from
    `define_requirements`, with an `install_dependencies` phase) now run in the same dependencies
    root, before or after its own, like a package manager installing after its runtime.
  - Rewrote the action graph builder, which now builds the graph in stages, instead of inserting one
    action at a time. Building the graph is 13% to 47% faster in our benchmarks, and the graphs are
    the same, except:
    - Project syncs now depend on the syncs of every project they depend on, instead of only the
      ones synced when the project was first reached. When projects depend on each other across
      scopes (like production one way, and development the other), the production and peer
      dependencies are kept.
    - Errors for actions that would depend on each other now describe the whole cycle.
  - Improved the performance of building the action graph further:
    - Tasks that run in a toolchain no longer resolve the toolchain's setup and dependency install
      actions for every task, only once for each toolchain and project. Building takes 57% less time
      in our benchmarks.
    - Serial dependencies (`runDepsInParallel: false`) no longer walk, and check for cycles and
      existing edges, every task below them again for each ordering edge, which grew cubically with
      the depth of the dependency chain. A chain of 1,000 serial dependencies now builds in 82ms,
      instead of 24s.
    - Projects in a dependencies workspace (like a JavaScript monorepo) no longer compile the
      workspace's member globs again for every project.
    - Dependencies roots are now located concurrently, for every toolchain and project that the
      graph installs dependencies for, before actions are inserted, instead of one at a time while
      inserting them. Building takes up to 18% less time with toolchains in our benchmarks. The
      `SetupEnvironment` and `InstallDependencies` actions of a root are now identified by their
      toolchain and root only.
  - `moon setup` in a repository whose root is a single package (not a workspace) that's also a
    project, now sets up the root's environment with that project's toolchain version and config,
    like running its tasks does, instead of the workspace's.
  - The environment setup and dependency install of a dependencies workspace whose root is also a
    project (the root project) now run with that project's toolchain version and settings, like a
    single project's package, instead of only the workspace's. The root project isn't passed as the
    plugin's `project`, as the actions are for the whole workspace. Members that don't override the
    version still run their tasks with the workspace's, which they set up on their own.
  - The `SetupProto` action now depends on the `SyncWorkspace` action, like the `SetupToolchain`
    action, instead of being a root of the graph.
  - Partitioned CI runs (`--job`, `--job-total`) now balance jobs by the cost of the tasks that each
    job runs, including dependencies, instead of giving each job an equal count of targets. Targets
    that share dependencies are placed in the same job when that doesn't make the run finish later,
    so shared dependencies run in fewer jobs. A job that's empty because other jobs have all the
    targets passes. Weigh tasks with the new `pipeline.jobWeights` setting in execution plans, a map
    of targets or `:task` IDs to whole numbers, such as durations recorded in previous runs. Keys
    that don't match a task log a warning.
  - `moon ci` now runs all tasks when passed an execution plan that doesn't define targets, instead
    of prompting for them.
- **Action pipeline**
  - The `InstallDependencies` action now decides whether dependencies were installed before moon ran
    (for a first install, which isn't deduped, and to skip installing in CI), and which lockfiles to
    hash, from the files of its root as they were when the action graph was built, instead of
    checking the root again when it runs. So an install no longer counts as installed, or is skipped
    in CI, because another toolchain's install in the same root (like a runtime's before its package
    manager's) created the vendor directory first.
  - Reading the states of task dependencies, while hashing and running tasks, no longer takes an
    exclusive lock, which serialized tasks running concurrently.
  - Tasks (and their checks) now run in a process group (Unix) or job object (Windows) of their own,
    so that terminating a task, when the pipeline is aborted, a signal is received, or it times out,
    also terminates the processes it started. Interactive tasks read from the terminal, so they're
    not contained on Unix. Other processes, like those of plugins and VCS, aren't contained.
  - Reworked how a task's `priority` is applied when every concurrency slot is in use.
    [#2801](https://github.com/moonrepo/moon/issues/2801)
    - Tasks no longer queue for a slot as soon as they're ready. Instead, the ready task with the
      highest priority is chosen once a slot is available. A task that becomes ready later, like the
      next task in a chain of high priority tasks, no longer waits for every lower priority task
      that became ready before it.
    - Dependencies now inherit the priority of the tasks that depend on them, directly or
      transitively, when it's higher than their own, so that they don't hold those tasks back.
    - Persistent tasks, and tasks that other tasks only wait on to start, still start without a
      slot.
  - Tasks that print a lot of output now make far fewer system calls, as their output is read and
    written in larger chunks. A task that prints 10 MB makes about half as many.
- **Affected**
  - Added an `affectedOnly` setting to file, glob, file group, and project task inputs (as an object
    field, or a URI query). When enabled, the input is only used to determine whether the task is
    affected, and is excluded from the task's hash and affected files, so a change to it doesn't
    invalidate the task's cache. When a file is also hashed by another input, it's still hashed.
    [Learn more](https://moonrepo.dev/docs/config/project#inputs).
  - Tasks are now affected by changes to the manifests and lockfiles of their toolchains (like
    `package.json` and `yarn.lock`), in the project root, or in any parent directory up to the
    workspace root, like the root of a dependencies workspace. They're inherited as an
    `affectedOnly` parent traversal glob input, like `.../{Cargo.lock,Cargo.toml}`, so they don't
    change the task's hash. Tasks that disable their inputs (`inputs: []`) don't inherit them, and
    toolchains can opt out with `inject_task_inputs`.
  - Improved the performance of affected tracking.
    - Tasks and projects that were checked while tracking, and found to not be affected, are no
      longer checked again when building the action graph. Previously, every unaffected task had its
      inputs matched against the changed files twice.
    - Tasks without glob inputs no longer compile a glob set when matching changed files.
    - Relationships are now walked once from every directly affected task and project, instead of
      once per affected task and project. Previously, a dependency chain shared by many affected
      tasks was re-walked for each of them, which was quadratic for deep graphs.
    - Tasks and projects that have already been expanded are now read from the graph without
      locking, as every relationship walk reads them.
    - Projects are now indexed by their source directory, so that each changed file only looks up
      its ancestor directories, instead of every project scanning every changed file.
    - Changed files that are matched by content (the `content` input setting) are now read once,
      instead of once for every task that matches against them.
    - Changed files are now only matched against each distinct set of globs once, and the matches
      are shared between all tasks with the same globs. Previously, every task compiled its own glob
      set, which was the single largest cost of tracking. The compiled sets are not kept in memory.
- **Cache**
  - The `cache.unstable_sharedWorktreeCache` setting no longer requires the `casOutputsCache`
    experiment, as task outputs are now always stored in the local content-addressable store.
  - Hash fingerprints are now stored in their own local objects store, `.moon/cache/objects`,
    instead of alongside task outputs. The VCS hooks, version check, and workspace graph states have
    also moved there from `.moon/cache/states`. They always stay in the current checkout's cache
    (even when `cache.unstable_sharedWorktreeCache` is enabled), and `moon clean` removes those
    older than the cache lifetime.
  - The cached workspace graph has moved from `.moon/cache/states` into the local
    content-addressable store, `.moon/cache/blobs`, alongside task outputs. Like task outputs, a
    cache hit marks it as used, so `moon clean` only removes graphs that haven't been used within
    the cache lifetime.
  - A task's `lastRun.json` is no longer rewritten when the task reuses the outputs of its previous
    run, as nothing has changed, and cache files are read without first checking that they exist.
  - Projects are no longer locked while syncing when none of their toolchains, or any extension,
    sync projects.
- **CLI**
  - Added an `--exclude-cached` option to `moon query tasks`, which removes tasks that already have
    a confirmed cache hit. Tasks whose cache status cannot be determined without running
    dependencies are kept, so CI can shard only the work that still needs to run. Hashes match a
    run, including resolved toolchain versions, uncached dependencies, and tasks skipped by
    `runInCI`. Dependency outputs are trusted only when a run would reuse the files already on disk.
  - Added a `moon layout-graph` (`moon lg`) command, that serves an interactive graph of the
    dependencies roots (like a package manager workspace) that toolchains locate, and the projects
    that belong to each, with their role. Pass `--info` to print each root's version, files, and
    projects instead, along with diagnostics for placements that may be unexpected: a project that
    isn't a member of the workspace that it located, a nested workspace that an enclosing
    workspace's members also match, and a member that overrides the workspace's version. Also
    supports `--dot` and `--json` output, and placing a single project, like a run would.
  - `moon project` now lists the dependencies roots that the project is a member of, for its
    toolchains and its tasks' toolchains, with its role in each (like
    `node @ . (workspace member)`), derived from the layout graph. With `--json`, they're included
    in a new `dependenciesRoots` field, each with a `toolchain`, `root`, and `role`
    (`workspace-root`, `workspace-member`, or `package-root`).
  - Added a `moon migrate v3` command, that migrates the settings that have been renamed or removed
    in v3, within `.moon/workspace.*`, `.moon/toolchains.*`, `.moon/tasks/**/*`, and `moon.*`
    configuration files. Only files that change are re-written, which strips their comments. Pkl
    files, execution plans, and template files must be migrated manually.
    [Learn more](https://moonrepo.dev/docs/commands/migrate/v3).
  - `moon toolchain add` now also adds the toolchains that the toolchain needs, which aren't
    configured, before it: the toolchain whose dependencies root it inherits, and each toolchain it
    requires, recursively. Like JavaScript for Bun, Deno, or Node.js, as it installs their
    dependencies, which nothing did with only `bun:` configured. A select prompt with the toolchain
    as an option defaults to it, like JavaScript's `packageManager` when it's added for Bun. A
    needed third-party toolchain is reported instead, as it needs a plugin locator.
  - When `moon run`, `moon exec`, `moon ci`, or `moon check` find no tasks to run, they now list the
    tasks that were skipped by their `runInCI` option, instead of only reporting that no tasks were
    found. ([#2497](https://github.com/moonrepo/moon/issues/2497))
- **Configuration**
  - Updated the `onFailure` task option to only allow failures with specific exit codes, by defining
    an object, like `onFailure: { type: 'allow', exitCodes: [2, 4] }`. Any other failure, including
    a timeout, fails the pipeline as normal. The pipeline summary now also shows how many of the
    failed tasks were allowed to, like `3 failed (3 allowed)`.
    ([#2728](https://github.com/moonrepo/moon/issues/2728))
  - Added support for parent traversal globs, with a `...` path segment, like `.../package.json`.
    They match the path after `...` in the directory before it (the project root for project
    relative globs), or in any parent directory up to the workspace root, but never in sibling or
    nested directories. Supported by task inputs, file groups, and other glob settings, but not by
    task outputs or code owners. Token functions that return globs as-is, like `@globs` and
    `@group`, error for them outside of task inputs.
    [Learn more](https://moonrepo.dev/docs/concepts/file-pattern#parent-traversal).
  - Added a `global-file` task lock type, like `lock: { type: 'global-file', name: 'db' }`. It's a
    `file` lock that's shared by all moon processes running in the repository, including its other
    worktrees, while a `file` lock is only shared by the moon processes running in the workspace.
    ([#2802](https://github.com/moonrepo/moon/issues/2802))
  - Stabilized the `cache.unstable_sharedWorktreeCache` setting in `.moon/workspace.config`. Use
    `cache.sharedWorktreeCache` instead.
  - Stabilized the `unstable_daemon` setting in `.moon/workspace.config`. Use `daemon` instead.
- **Daemon**
  - The daemon has been stabilized and is now enabled by default. If you run into any issues, simply
    set `daemon = false` in your `.moon/workspace.config`.
  - The daemon no longer writes its logs twice, to its log file and to a standard error that nothing
    reads, and its console no longer wakes up every 100ms while idle. Running `moon daemon server`
    directly still prints its logs.
- **Docker**
  - `moon docker scaffold` is faster, as it now compiles each set of globs once and reuses it across
    projects. `lib/**/*` no longer copies `lib/node_modules` when no toolchain excludes it, and a
    glob that uses a file as a folder, like `file.txt/*`, is now an error.
  - `moon docker prune` now places the focused projects of the scaffold into the layout graph, and
    prunes each dependencies root that they belong to, instead of locating roots itself. Unfocused
    projects are still matched against each root's members.
  - The `prune_docker` plugin function now receives the root project's merged toolchain config
    (`toolchain_config`) when the dependencies root is a single project's package, instead of the
    workspace's, like the root's other actions.
  - When the only focused project is the root project of a dependencies workspace, the production
    install now receives no project, like the workspace's other actions, while its toolchain config
    is still that project's merged config.
  - `moon docker scaffold` now copies the manifests and lockfiles of dependencies roots that aren't
    a project, like a package manager workspace whose members are projects, into the configs
    skeleton, and calls the `scaffold_docker` plugin function for them, without a project, like the
    workspace root. Previously, only the roots of projects and the workspace were scaffolded, so
    installs within Docker could not locate these roots. The sources skeleton includes the roots of
    the focused projects and their dependencies.
- **Hasher**
  - Improved the performance of file hashing.
    - File hashes are now memoized for the lifetime of the process, and reused while the file's size
      and modification time are unchanged, so tasks that share inputs only read each file once.
      Files modified within the last 2 seconds are never memoized, to protect against file systems
      with coarse timestamps.
    - Files are now hashed by a bounded set of workers that pull from a shared queue, instead of
      spawning a blocking task per file.
    - Each file is now stat-ed once before hashing, instead of twice, and read with a single read
      when it fits within the hashing buffer.
  - Hashing a task's toolchains now reads the dependencies root of each toolchain from where the
    action graph placed it, instead of calling the toolchain's plugin to locate it again for every
    task. Hashes are unchanged.
  - When `hasher.walkStrategy` is `glob`, files matched by a glob input are no longer hashed when
    they're ignored by the root `.gitignore`, like build artifacts. Explicit file inputs, like
    `.env`, are still hashed. The default `vcs` strategy already worked this way.
    [#2517](https://github.com/moonrepo/moon/issues/2517)
  - Compiled glob sets of settings and task outputs are now cached for the lifetime of the process,
    and shared everywhere the same patterns are matched. The sets of task inputs are not cached, as
    a large workspace has thousands of distinct ones, which use too much memory. Compiling a glob
    set takes ~175-280µs, while a cached one takes ~0.1µs, and previously, the
    `hasher.ignorePatterns` and `hasher.ignoreMissingPatterns` settings were compiled for every task
    that was hashed, which cost ~450µs per task. The same applies to a task's outputs when hydrating
    them from the cache, the `affectedFiles.filter` task option, and the project globs that the
    daemon's watcher matches on every file change.
  - The files of a directory covered by a glob input are now listed by reading the git index and
    walking the directory in-process, instead of running `git ls-files` for every project. A cached
    run of 600 tasks in 200 projects no longer starts 200 git processes, and takes 0.66s instead of
    1.25s. Ignored directories are not entered.
  - The `git` binary is now located on `PATH` once per process, instead of up to 4 times per task.
- **Plugins**
  - Improved the performance of calling plugins concurrently, like when building projects and their
    tasks in parallel. Looking up a loaded plugin, and a toolchain's cached tool locations, no
    longer takes an exclusive lock, which serialized concurrent callers, and on a busy machine could
    stall building the workspace graph for multiple seconds.
  - Loading the same plugin concurrently, like when the daemon reloads changed configs, now only
    loads it once. Previously, each caller loaded and compiled its own instance of the plugin, and
    all but one were discarded.
  - The `sync_project` and `sync_workspace` plugin functions can now return `skipped: true`, which
    leaves the plugin's operations and changed files out of the action. Previously, the field was
    ignored.
  - An operation that a plugin returns with an `error` is now marked as failed, and its error is
    recorded on the action's operation (and in the run report), with a new `error` field on the
    `Operation` type in `@moonrepo/types`. Previously, the error was discarded. The error now also
    fails the action (like a sync or a toolchain setup), once the plugin functions have returned and
    their operations have been recorded on it, while a failed operation without an error (like one
    with a fallback) doesn't.
  - Added an `Operation::track_with_fallback` method to the PDK, for an operation that a plugin
    recovers from when it fails, like with a fallback. A failure is recorded without an error, so it
    doesn't fail the action, and the callback's result is returned for the plugin to handle.
  - Added a `dependencies_root` field to `ExtendCommandInput`, `ExtendTaskCommandInput`, and
    `ExtendTaskScriptInput`, with the toolchain's dependencies root from the layout graph: the root
    located for the project (even when it isn't a member of it), or the root that a toolchain's
    command (like an install) runs in. Plugins no longer need to locate it again, which could find
    another root, like a virtual environment in a nested directory.
  - Added a `globals_dir` field to `ExtendCommandInput`, with the toolchain's global executables
    directory, like `ExtendTaskCommandInput` and `ExtendTaskScriptInput` already had.
  - Added a `load_project_or_workspace_toolchain_config` function to the PDK, that loads a
    toolchain's project-level configuration when a project ID is provided, and its workspace-level
    configuration otherwise. `ProjectFragment` and `TaskFragment` now implement `AsRef<str>`, for
    their ID and target.
  - The `contents` field of `HashTaskContentsOutput` can now be omitted, like the fields of the
    other plugin outputs.
- **Toolchains**
  - Added an `inherits_root_from` field to `DefineRequirementsOutput` in the toolchain plugin API,
    which names the toolchain whose dependencies root a toolchain inherits, when it doesn't locate
    one itself (it doesn't implement `locate_dependencies_root`), like Node.js and the package
    manager inheriting the root that the JavaScript toolchain located. Its actions run in that root,
    its manifests are hashed for tasks, and `moon layout-graph --info` shows which toolchain the
    root was inherited from.
  - Added a `name` field to `ParseManifestOutput` in the toolchain plugin API, for the package's
    name, which `moon docker prune` focuses the production install on.
  - Added an optional `locate_dependencies_roots` function to the toolchain plugin API, which
    locates the dependencies roots of many projects in a single call. When a toolchain implements
    it, every project that shares the toolchain's config is located in one call while building the
    layout graph, instead of a call for each project, which is 37% faster for 1000 projects with a
    test plugin. Toolchains that don't implement it still locate one root per call.
  - Added an `inject_task_inputs` field to `RegisterToolchainOutput` in the toolchain plugin API,
    which controls whether the toolchain's manifest and lock file names are injected as an affected
    only input into the tasks that use it. Defaults to `true`.
  - Added a `toolchain_config` field to `InitializeToolchainInput`, `RegisterToolchainInput`,
    `ParseLockInput`, and `ParseManifestInput` in the toolchain plugin API, so that every toolchain
    function receives the toolchain's configuration. A dependencies root's lockfile and manifest are
    parsed with the root's configuration, and a project's manifest with the project's.
    `InitializeToolchainInput` is now its own type, instead of an alias of `InitializePluginInput`.
  - A project's toolchains now also include the toolchains required by those configured in
    `toolchains.default`, and inferred from its language, instead of only those detected from its
    files, and the toolchains that those require, and so on. Like a task's, they also include the
    configured toolchains that require one of them, like `javascript` and its package manager for a
    project that uses `node`. A project can still disable any of these toolchains in its
    `toolchains` settings, with either its stable or `unstable_` identifier, and a disabled
    toolchain doesn't add the toolchains that it requires, or that require it.
  - A task's toolchains now include the toolchains that are required by its required toolchains, and
    so on, and are resolved with the project's toolchain settings, instead of only the workspace's.
    Toolchains that require one of the task's toolchains are still added, but no longer the
    toolchains that only require one of the toolchains it requires. Tasks whose toolchains change
    get a new hash.
  - Required toolchains are now resolved to the identifier they were configured with, so a
    requirement on `unstable_example`, when `example` is configured (or the reverse), sets up the
    configured toolchain, instead of a separate one.
  - Added support for proto v0.63's config trust. As moon already runs the workspace's tasks,
    `.prototools` configs within the workspace are always trusted, while other local configs, like
    one in a parent directory, must be trusted with `proto trust` before their security-sensitive
    settings (like `[env]`, `[plugins]`, and `[tools.*]`) are applied.
  - The `system` toolchain is now built into moon, instead of a WASM plugin that was embedded in the
    binary, which makes the binary 1.4 MB smaller, and no longer compiles the plugin when tasks run.
    As it isn't a plugin, a `plugin` setting for the `system` toolchain is ignored.
- **Workspace graph**
  - Improved the performance of building the workspace graph.
    - Git information (branch, revision, and repository) is now loaded concurrently in the
      background while the graph is built, instead of one command after another once it was built.
    - Git information, and whether the checkout is shallow, is now read from the repository
      directly, instead of running up to 5 `git` commands. The commands are still used when it can't
      be read, like when the repository is owned by another user.
    - Projects and tasks are no longer cloned when finalizing the graph.
    - Project configs are no longer formatted into tracing spans while building.
    - Files that `inheritedBy.files` depends on are no longer checked for existence one at a time
      when hashing the graph's cache, as missing files are already omitted from the hash.
    - A workspace without any projects no longer locates and loads projects twice.
    - Projects now only store the paths of the `.moon/tasks` configs that they inherited from,
      instead of a copy of each config, which was copied again every time a project was expanded.
      The configs are derived from these paths when required, like by `moon project`, and the paths
      are available in a new `inheritedFrom` field.
    - Dependency cycles are now checked once per scope partition, after all project relationships
      have been added, instead of once for every relationship.
    - Project configs are now loaded on a thread pool bounded to the number of CPUs, instead of on a
      thread per project.
    - Task dependencies without a project (`^:build`, `~:build`, etc) no longer create an error that
      is then discarded, each of which queried the size of the terminal.
  - Improved project and task graph build performance, by parsing identical task `command` and
    `args` strings once per graph build, instead of once per task in every project that inherits
    them.
  - Improved project graph build performance, by locating each project's config file once, stopping
    at the first supported extension that exists (in `yml`, `yaml`, `jsonc`, `json`, `pkl`, `hcl`,
    `toml` order), instead of checking for every supported extension. As such, only that file is
    loaded, instead of merging every project config file that exists in the project.
  - Improved project graph build performance, by deriving inherited global task configs once per
    distinct set of matched `.moon/tasks` files and sharing them across projects, instead of cloning
    them for every project.
  - Improved task graph build performance, by detecting dependency cycles once after all task
    dependencies have been linked, instead of on every link, which avoids repeatedly traversing deep
    task dependency chains.
  - Improved project and task expansion performance when every project or task is requested, like by
    `moon ci`, `moon check`, and `moon query`, by expanding them in parallel, with dependencies
    expanded before their dependents. Every project and task is now returned in a deterministic
    order, sorted by ID or target.
  - Improved `moon query projects` performance for the `taskTag`, `taskToolchain`, and `taskType`
    fields, by reading each project's unexpanded tasks, instead of expanding every task in the
    workspace to match the query.
  - Improved `moon project-graph` and `moon task-graph` performance when focused on a project or
    task, by walking the graph by node index with a breadth-first traversal, instead of scanning
    every node for each visited one.
  - The graph's cache now stores a single hash fingerprint, instead of also storing an unused one
    when plugins discovered new input files.
  - The graph's cache file is now less than half the size, as data that's only used while building
    the graph is no longer cached, task options are omitted when they're the default value, and
    projects only store the paths of the configs they inherited from. It's also read without
    stripping comments, and serialized without creating an intermediate string.

#### 🐞 Fixes

- Fixed an issue where environment variables substituted inside `.env` files were not included in
  task hashes. ([#2818](https://github.com/moonrepo/moon/issues/2818))
- Fixed an issue where timed-out task requirement and fingerprint checks succeeded instead of
  failing. ([#2818](https://github.com/moonrepo/moon/issues/2818))
- Fixed an issue where environment variables in `envFile` paths were substituted before joining the
  project source path. ([#2818](https://github.com/moonrepo/moon/issues/2818))
- Fixed an issue where a `moon.*` file wasn't hashed for a task with the default `**/*` input, when
  the file is also an explicit input, like through `implicitInputs`, or is outside of the project.
- Fixed an issue where environment variables in file group glob patterns were not expanded during
  task expansion. ([#2818](https://github.com/moonrepo/moon/issues/2818))
- Fixed an issue where environment variable substitution treated empty variables as unset for
  `${VAR-default}` and `${VAR+alt}` expressions.
  ([#2818](https://github.com/moonrepo/moon/issues/2818))
- Fixed an issue where a `.env` file saved with a UTF-8 byte order mark would fail to parse on its
  first line.
- Fixed an issue where toolchain globals directories came before tool executables in a task's
  `PATH`, so a copy of a tool in a globals directory, like `~/.bun/bin/bun`, ran instead of the
  configured version. The globals of every toolchain now come after the executables of every
  toolchain.
- Fixed an issue where `moon query affected --dependents` skipped dependents of a project when only
  a task input outside the project changed.
- Fixed an issue where a task's `options.cacheLifetime` started again from every cache hit, so a
  task that was cached more often than its lifetime never became stale. The lifetime now starts when
  the outputs were created or restored.
- Fixed an issue where a task would always fail with "Failed to parse JSON" if moon was killed while
  writing its `lastRun.json`, until the file was deleted. An invalid file is now treated as missing,
  and an interrupted write no longer leaves a partial file.
- Fixed an issue where a task could be a cache hit with stale outputs when another task in the same
  run created files that it hashes, like a code generator in the same project that writes untracked
  files. Files covered by glob inputs were listed once per project and process, before the generator
  ran, so they were missing from the hash. They're now listed when each task is hashed.
- Fixed an issue where installing dependencies would run again on the next run when the install (or
  dedupe) rewrote or created the lockfile, like `npm install` after editing a dependency in
  `package.json`. The state that the install leaves behind is now recorded too.
- Fixed an issue where the commands that toolchains return without a project, like the install of a
  dependencies workspace, were extended by plugins (`extend_command`) with the current working
  directory as `current_dir`, instead of the directory that the command runs in.
- Fixed an issue where a task's `MOON_PROJECT_SNAPSHOT` file was not created (or was stale) when
  project syncing was disabled with `pipeline.syncProjects`, as the snapshot is written by the
  project's sync, which was left out of the action graph.
- Fixed an issue where development and build dependencies that inherit their version from the
  workspace, like `serde = { workspace = true }` under `[dev-dependencies]` in Cargo, were not
  included in task hashes, as their version was only looked up in the workspace's dependencies of
  the same scope. Inherited versions are now resolved from the workspace's dependencies (like
  `[workspace.dependencies]`) whichever scope inherits them, including for a project at the root of
  the workspace. Tasks of affected projects will have a new hash, so they will not be cached on
  their first run after upgrading.
- Fixed an issue where `--upstream none` would also remove the ordering edges between selected tasks
  that depend on each other, allowing them to run concurrently or in the wrong order. Use
  `--no-dependencies` instead, which keeps them ordered.
  ([#2685](https://github.com/moonrepo/moon/issues/2685))
- Fixed an issue where affected state propagating to a dependent task would also force the dependent
  to run, even when it was not one of the requested targets. Affected depth now only changes which
  of the requested targets are affected. ([#2686](https://github.com/moonrepo/moon/issues/2686))
- Fixed an issue where project constraints (layers and tags) were only enforced for one of the
  relationships between 2 projects, when a project depended on another multiple times (like by its
  ID and an alias) with different scopes.
- Fixed an issue where task input globs configured with `cache: false` were read back as cached when
  deserialized from JSON, like when WASM plugins load tasks.
- Fixed an issue where dependencies that inherit their version from the workspace (like Cargo's
  `workspace = true`) were hashed with the wrong version, or not at all, when the workspace root is
  also a package that declares or inherits a dependency of the same name. Their versions are now
  hashed with `hasher.optimization: performance` too, and installing dependencies runs again when an
  inheritable version changes.
- Fixed an issue where the workspace graph's cache could be left in an inconsistent state if moon
  was interrupted while saving it, which would load an outdated graph, or fail every command until
  the cache was removed. The graph is now written atomically, and saved before the state that marks
  it as valid, and an unreadable graph is rebuilt instead of failing.
- Fixed an issue where duplicate project ID errors could report the existing and new project sources
  in a different order between runs.
- Fixed an issue where disabling dependency installs (with `pipeline.installDependencies`, or a
  toolchain's `installDependencies` setting) would also stop the toolchain from being setup for
  tasks, so its configured version was not installed, or added to `PATH`, before they ran.
- Fixed an issue where projects that share a dependencies root (like members of a workspace) but
  override a toolchain's version could run tasks before their version of the toolchain was setup,
  when the toolchain also sets up an environment.
- Fixed an issue where building the action graph would overflow the stack for very deep chains of
  task or project dependencies (around 1,000 deep).
- Fixed an issue where `moon ci --job` would run every task in a job whose share of the tasks
  started past the end, like the last jobs when there were fewer (affected) tasks than jobs, instead
  of running nothing.
- Fixed an issue where `--affected --force` would not track which tasks were affected, so they were
  missing from the run report and the affected tasks output, even though affected files were still
  passed to them.
- Fixed an issue where `--dependents` would run internal tasks as dependents, even though internal
  tasks can only run as a dependency of another task. Dependents of internal tasks are still added,
  and they run the internal task as a dependency.
- Fixed an issue where the resolved targets of a CI job (`--job`) were listed in an arbitrary order,
  instead of the order they were selected in.
- Fixed an issue where `--job-total 0` would run every task, instead of erroring for an invalid job
  index.
- Fixed an issue where a toolchain that required an invalid toolchain ID (from its plugin's
  `define_requirements`) would error without naming the toolchain.
- Fixed an issue where the environment setup and dependency install of a dependencies workspace
  (like a Cargo workspace) waited on the toolchain versions that its member projects override, but
  ran with the workspace's version, which wasn't set up when only overriding projects were in the
  run. They now always wait on the version that they run with (the workspace's, or its root
  project's), and a project that overrides it sets up its own version for its tasks.
- Fixed an issue where a member project's override of a required toolchain's version (like Node.js
  for JavaScript) made a dependencies workspace's install wait on that version.
- Fixed an issue where setting up a toolchain version that a project overrides passed the
  workspace's version in the plugin's `toolchain_config` (`SetupToolchainInput`), which conflicted
  with its `configured_version`.
- Fixed an issue where a project's toolchain `version` override, or a toolchain disabled by a
  project, was ignored by a task's command environment when the project referenced the toolchain by
  its stable ID, while the workspace configured its unstable ID (or vice versa). Project toolchain
  versions are now resolved the same way by the action graph, the task hasher, and the command
  environment.
- Fixed an issue where `moon docker file` could pick the default base image of a toolchain that the
  project disabled.
- Fixed an issue where `moon docker file` without a TTY (and without `--defaults`) would use the
  `scratch` image, instead of the configured or toolchain's default image, and use the project's
  first task as both the build and start task, when neither was configured. It now uses the same
  defaults as `--defaults`.
- Fixed some issues where `moon docker prune` focused its production install on the aliases of the
  focused projects, instead of their package names:
  - A project at the dependencies root was passed as a package, which npm rejects as a workspace, so
    it failed in every single-package npm repository ("No workspaces found"). It's now left out, as
    the root's dependencies are always installed.
  - With `inheritAliases: false`, or an alias that conflicts with another project, nothing was
    focused, so every package was installed. The names now come from the projects' manifests, using
    the toolchain's `parse_manifest`. A package without a name still installs every package, as the
    install can't be focused on it.
- Fixed an issue where an invalid toolchain in `.moon/toolchains.yml`, like one without a value
  (`pnpm:`), an invalid version, or an invalid ID, would load no toolchains at all, without an
  error, so tasks ran without them. The file now fails to load, naming the invalid toolchain. The
  same applies to extensions in `.moon/extensions.yml`, and to toolchains in a project's `moon.yml`.
- Fixed an issue where a task's command found the executables of a toolchain's requirement before
  the toolchain's own, as toolchain paths followed the task's toolchain order, like `[node, npm]`.
  In a task that runs `node`, `npm` was the npm that Node.js bundles, not the configured one, and
  with Corepack enabled, `yarn` and `pnpm` were its shims. A toolchain's paths (and its activated
  environment) are now before those of the toolchains it requires.
- Fixed an issue where a task's hash included its toolchain's configured version (like `~22`),
  instead of the version it was resolved to when setting up the toolchain (like `22.22.3`), which
  the task runs with. Machines that resolved different versions shared a hash, and remote cache
  entries. Tasks of toolchains configured with a partial version or an alias get a new hash.
- Fixed an issue where installing dependencies only hashed the first of a toolchain's lockfiles that
  exists, so a change to another lockfile didn't install again, like `pnpm-lock.yaml` next to a
  `package-lock.json` left behind by another package manager, or `requirements.txt` next to a
  `constraints.txt`. Every lockfile that exists is now hashed, which installs once more in every
  dependencies root.
- Fixed some issues where changes that affect installing dependencies didn't install them again:
  - The configs of the toolchains that the installing toolchain requires (and that those require),
    like the package manager's `version` and `installArgs` for JavaScript.
  - The toolchain's (and those it requires) config files in the dependencies root, like `.npmrc`,
    `bunfig.toml`, `pnpm-workspace.yaml`, or `.cargo/config.toml`.
  - Dependencies without a version, like a local path, URL, or Git repository, whose path, URL, or
    reference changed.
- Fixed some issues with detecting a task's toolchains from its command:
  - proto's versioned binaries, like `node-20` or `python-3.12`, were never detected.
  - Relative paths, like `bin/rails` or `./bin/rspec`, weren't detected, as the whole command was
    compared. They're now matched by their file name.
- Fixed some issues with `moon migrate v2`:
  - The `.moon/tasks.yml` file was moved to `.moon/tasks/all.yml` with an `inheritedBy` condition
    for a `tasks` language, so its tasks were no longer inherited by any project.
  - A task's `local: false` setting was migrated to `preset: server`, instead of being removed.
  - A deprecated setting overwrote the setting that replaced it, when both were defined, like
    `platform` and `toolchain.default` in `moon.yml`.
  - Settings were re-ordered, and `moon.yml` files in nested `node_modules` were migrated.
  - Files that didn't require a migration were still re-written, which stripped their comments.
- Fixed an issue where the repository slug was extracted incorrectly from Git remote URLs with
  nested owners (like GitLab subgroups) and no `.git` suffix, or with `.git` in the repository name
  (like `owner/owner.github.io.git`).
- Fixed an issue where unquoting a task argument would remove too many characters when its value
  started or ended with the quote character, like an escaped quote (`"say \"hi\""`), or nested
  parentheses (`%(foo(bar))`).
- Fixed an issue where tasks with `shell: false` were spawned with `fork()` and `exec()` on Unix,
  instead of `posix_spawn()`, as moon extends a task's `PATH`, which could crash on macOS. The
  command is now resolved to an absolute path before it's spawned.
  ([#2834](https://github.com/moonrepo/moon/issues/2834))
- Fixed an issue where the `affectedFiles` task option would pass deleted files to the task, as
  arguments or the `MOON_AFFECTED_FILES` environment variable, which fails commands like linters.
  Deleted files still mark the task as affected, but are no longer passed.
  ([#1865](https://github.com/moonrepo/moon/issues/1865))
- Fixed an issue where the `affectedFiles.passInputsWhenNoMatch` task option would pass files that
  match a glob input, but are ignored by the root `.gitignore`, like build artifacts. Explicit file
  inputs are still passed. ([#2517](https://github.com/moonrepo/moon/issues/2517))
- Fixed an issue where `--affected remote` with an explicit `--base` and `--head` would find no
  changes when the head is behind the base, like when switching from a feature branch back to its
  target branch, as the merge base is the head itself. The base and head are now diffed directly in
  this case. ([#2839](https://github.com/moonrepo/moon/issues/2839))
- Fixed an issue on Linux where a task could fail with "Text file busy" (`ETXTBSY`) when executing
  an output that was just restored from the cache, as a process that was started for another task at
  the same time could still have the file open for writing. Restoring outputs now waits for
  executable files to be closed before dependent tasks run.
  ([#2836](https://github.com/moonrepo/moon/issues/2836))
- Fixed an issue where the daemon did not delete a task's existing outputs before restoring them
  from the cache. This would either fail (and moon would restore the outputs again without the
  daemon), or leave behind outputs of a previous build. If the daemon is not certain that its
  version of the task is up to date, it now lets moon restore the outputs instead.
  ([#2836](https://github.com/moonrepo/moon/issues/2836))
- Fixed an issue where the daemon did not load the workspace graph until a config file was changed.
- Fixed an issue where the `preserve` merge strategy would drop a task's `checks`, `deps`, `env`,
  `inputs`, `outputs`, `tags`, and `toolchains` when the first config in the inheritance chain did
  not define them. The first defined value is now preserved, like `args`.
- Fixed an issue where a comment in a `.env` file that followed a tab became part of the value,
  including the quotes of a quoted value.
- Fixed an issue where VCS hooks were not updated or removed when `vcs.hooks` changed back to a
  previous value, like when switching between branches, as they were only generated for hooks that
  were never generated before. They're now compared with the last generated hooks, and are generated
  once more after upgrading.
- Fixed an issue where the order of a task's arguments was ignored when hashing, so reordering them
  (in `args`, a dependency's `args`, or passed after `--`) would incorrectly hit the cache of the
  previous order.
- Fixed an issue where variables in a `.env` file (the `envFile` task option) couldn't reference the
  task's `env`, variables that moon sets (like `$MOON_TASK_ID`), or variables from `.env` files
  loaded before it, and were substituted with the system's value, or an empty string. When a
  variable is defined in multiple places, moon's variables are used first, then the task's `env`,
  the same file, and lastly previous files.

#### 🧩 Plugins

- Panics now report their message, instead of an `unreachable` WASM trap error.

#### 🧰 Toolchains

- **Bun**
  - Now inherits the JavaScript toolchain's dependencies root, so `moon toolchain add bun` also adds
    the JavaScript toolchain, which installs Bun's dependencies.
  - `.bumrc` and `.bun-version` are now config files, so they're copied into the Docker configs
    skeleton.
  - Fixed the default Docker image for a version bound being the oldest allowed version, like
    `oven/bun:1.2.0` for `>=1.2.0`, or one that doesn't exist, like `oven/bun:2` for `<2`. It's now
    `oven/bun:latest`.
- **Deno**
  - A `deno.json` that can't be parsed is now skipped with a warning, instead of failing every task
    that hashes it.
  - `dx`, which `deno x --install-alias` creates, is now a Deno executable.
  - `deno.bins` installs now always pass `--force`, as `deno install --global` fails on an existing
    install.
  - Now inherits the JavaScript toolchain's dependencies root, so `moon toolchain add deno` also
    adds the JavaScript toolchain, which installs Deno's dependencies. The `bins` are now installed
    for every project that uses both toolchains, not only when Deno is JavaScript's
    `packageManager`.
  - Fixed the default Docker image not existing for a partial version, like `2.9` or `~2.9.0`, an
    alias, `canary`, or a version bound, as Deno only publishes full versions, like `2.9.8`. It's
    now `denoland/deno:latest`.
  - Fixed Deno's bin directory, where `deno install --global` writes, not being on `PATH` for tasks
    without `version`, and `$DENO_INSTALL_ROOT/bin` being left out when it's set. When
    `DENO_INSTALL_ROOT` ends with `bin`, Deno v2.2.11+ uses it as-is, and so does the toolchain.
    `DENO_HOME`, which Deno doesn't read, is no longer used.
  - Fixed `executeArgs` failing every `deno run` and `deno task` task, as they were placed before
    the subcommand. They now follow `run`, `test`, `bench`, `serve`, `eval`, `repl`, `compile` and
    `x`, come before a script, like `deno main.ts`, and are left out for other subcommands, which
    reject them.
  - Fixed `docker scaffold` copying `.ts` files at project roots, like `main.ts`, into the configs
    skeleton, so every source edit rebuilt the dependency layer.
  - Fixed a version that can't be parsed in `deno.json` failing every task hash. The version is now
    skipped.
- **.NET**
  - Added .NET toolchain support!
    - Can be configured with `dotnet.*` settings in `.moon/toolchains.*`. Run
      `moon toolchain info dotnet` for all available settings.
    - Supports tiers 1-3. Tier 3 installs the .NET SDK with proto's `dotnet` plugin, and the
      `version` is inherited from `.prototools` when not configured.
    - Detects projects from `*.csproj`, `*.fsproj`, `*.vbproj`, and solution files, and infers their
      dependencies (from `ProjectReference`s), and `build`, `test`, `run`, and `publish` tasks, from
      an MSBuild evaluation.
    - Installs dependencies with `dotnet restore` (with `--locked-mode` in CI when a
      `packages.lock.json` exists), and restores local .NET tools.
- **Go**
  - Removed the `vendor` vendor directory. moon treated a missing `vendor` as a first install, so in
    repos that don't commit `go mod vendor` output, dependencies were installed on every run, the
    `tidyOnChange` step never ran, and `moon docker scaffold` dropped a committed `vendor`. As a
    result, `tidyOnChange` now runs `go mod tidy` after `go.mod` or `go.sum` changes outside of CI.
  - Go workspaces are now installed with `go mod download` instead of `go work sync`, which rewrote
    the `go.mod` and `go.sum` of each workspace member.
  - Each `bins` entry is now installed with its own `go install`, with `GOBIN` set to the globals
    directory. Entries were previously grouped by their first 3 path segments, but Go requires every
    package in a command to come from the same module, so pairs like `golang.org/x/tools/gopls` and
    `golang.org/x/tools/cmd/goimports` failed.
  - Task hashes now include indirect requires from `go.mod`, as they're part of the build.
  - Tasks of projects without their own `go.mod`, as in single-module monorepos, now hash the `go`,
    `toolchain`, `require` and `replace` lines of the module they belong to. moon only hashes a
    manifest in the project's own directory, so a dependency bump didn't change their hashes.
  - When `version` is configured, tasks and the plugin's `go` commands now run with
    `GOTOOLCHAIN=local`, unless the host sets `GOTOOLCHAIN`. Go would otherwise download and run a
    newer toolchain when `go.mod` requires one, so tasks ran a Go that moon didn't install. A
    `go.mod` that needs a newer Go than `version` now fails with Go's error, and `version` should be
    bumped.
  - Inferred relationships are now direct imports only. With `go list -deps`, a project that
    imported `b`, which imported `c`, also depended on `c`. A project's packages are now matched by
    directory, so a parent project no longer picks up the imports of projects nested in it, and a
    project outside every Go module gets no inferred relationships.
  - `moon docker prune` no longer deletes the `vendor` directory, and the `vendorDir` setting is
    deprecated. It's committed source that Go builds from, and deleting it made the production
    install download every module into the image.
  - A `go.sum` that can't be parsed, or a `go.mod` that can't be read, is now skipped with a
    warning, instead of failing every task that hashes it. An invalid `go.mod`, like one in
    `testdata`, is still only logged at the debug level.
  - `GOPATH` is now used as-is for the globals directory when it already is a `bin` directory,
    instead of appending another `bin`.
  - Projects below a `go.mod` without their own, as in single-module monorepos, now get the module's
    install and setup actions. moon only scheduled them for the module root, so `bins` were only
    installed by `moon setup`. The root now reports every directory below it as a member.
  - An invalid `go.mod`, like one in `testdata`, is now skipped with a warning when moon reads
    manifests, instead of failing.
  - Relationships are now inferred with a single `go list -json` per module, instead of one or two
    per project.
  - Installs are skipped when `vendor/modules.txt` exists, as Go builds from `vendor`.
  - `GOWORK=off` now disables workspace support, as it does for Go.
  - Added `scaffold_docker` support. The configs phase now copies the `go.mod` and `go.sum` of
    `go.work` members and local `replace` targets that aren't projects, which `go mod download`
    requires.
  - `go list` now runs with `-e`, so a single import that can't be resolved no longer drops all of a
    project's inferred relationships. Other failures are logged as a warning.
  - `go.sum`, `go.work.sum` and `go.work` are now parsed with [winnow](https://docs.rs/winnow)
    grammars. A line that can't be parsed is skipped instead of failing the file.
  - Panics now report their message, instead of an `unreachable` WASM trap error.
  - A `go.mod` that can't be parsed is now logged at the debug level, instead of with a warning.
  - Tasks that run `golangci-lint`, `gotestsum`, `govulncheck` or `staticcheck` are now detected as
    Go tasks.
  - Fixed the default Docker image for a version bound being the oldest allowed version, like
    `golang:1.22.0` for `>=1.22.0`, or one outside the range, like `golang:1.25` for `<1.25`. It's
    now `golang:latest`.
  - Fixed inferred relationships going stale when imports changed. moon caches the project graph by
    its configs, manifests and the plugin's input files, which were only `go.mod` and `go.sum`, so a
    new import between projects in one module wasn't seen until `go.mod` changed. The Go files that
    `go list` read are now input files too, so editing one rebuilds the graph. A new file isn't seen
    until another input changes.
  - Fixed the default Docker image for partial versions and requirements, like `1.24` or `^1.22.0`,
    which became invalid tags like `golang:~1.24`.
  - Fixed the default Docker image for pre-releases, like `1.26.0-rc1`, which became tags that don't
    exist, like `golang:1.26.0-rc1`. It now uses Go's form, like `golang:1.26rc1`.
  - Fixed the globals directory not being on `PATH` for tasks when no `version` is configured, so
    binaries from `bins` weren't found.
  - Fixed task hashes ignoring Go's target variables set on the host, like `GOOS=linux` for a cross
    build, so a build for another platform could be restored from the cache. `GOOS`, `GOARCH`,
    `CGO_ENABLED`, `GOFLAGS`, `GOEXPERIMENT` and the per-architecture variables, like `GOAMD64`, are
    now hashed when set. moon already hashed them when set on the task.
  - Fixed a nested module without a `go.sum` resolving to its parent module's dependency root.
  - Fixed `go.work` parsing for quoted paths, `use(`, and indentation other than tabs or 4 spaces.
  - Fixed `go.sum` parsing keeping only the last version of a module.
  - Fixed `go.sum` checksums that contain `//`, like `golang.org/x/net v0.10.0`, being cut off as if
    the rest were a comment.
  - Updated `go_tool` with the fixes below, which the toolchain uses for tier 3.
  - Fixed a version that can't be parsed in `go.sum` or `go.mod` failing every task hash. The
    version is now skipped.
- **JavaScript**
  - A lockfile or `package.json` that can't be parsed, like npm 12's `package-lock.json` without a
    `name`, is now skipped with a warning that names it, instead of failing every task that hashes
    it.
  - Workspace dependencies declared with a version range, like `"b": "^1.0.0"`, are now project
    dependencies for npm, Yarn and Bun when the workspace package's version satisfies the range, as
    those package managers link them. These new edges can expose dependency cycles.
  - `workspace:` ranges like `workspace:^1`, `workspace:>=1.0.0` and `workspace:>=1 <2` are now
    supported.
  - Local path dependencies without a protocol, like `"b": "../b"`, are now project dependencies,
    hashed by their path, like `file:` ones.
  - `syncProjectWorkspaceDependencies` now replaces a synced `version`, `version-caret`,
    `version-tilde` or peer range once the workspace package's version no longer satisfies it.
  - `syncProjectWorkspaceDependencies` now syncs packages without a `version` for the formats that
    don't need one, and syncs their peers as `*`.
  - `rootPackageDependenciesOnly` now allows local workspace dependencies in projects, like the ones
    that `syncProjectWorkspaceDependencies` writes.
  - `docker prune` now also deletes the `node_modules` of the focused projects and their
    dependencies, as moon v1 did, when `deleteVendorDirectories` is enabled.
  - Inferred npm tasks now end with `--`, so passthrough arguments reach the script instead of npm.
    This changes their task hashes once.
  - `npm:` and `jsr:` alias dependencies are now hashed by their range, and dist tags like `latest`
    by the first locked version.
  - Package manager detection now also reads `devEngines.packageManager`.
  - Bun installs in CI now run `bun install --frozen-lockfile` whenever `bun.lock` or `bun.lockb`
    exists, so a stale lockfile now fails CI installs when `bun.version` is unset, an alias, or
    below 1.2.20. Before, only Bun 1.2.20 or later with `bun.lock` ran `bun ci`.
  - For Bun, `syncProjectWorkspaceDependencies` now keeps the `workspace-caret` and
    `workspace-tilde` formats, instead of writing `workspace:*`, and writes `link` as `file:`, as
    Bun before 1.4.4 can't install `link:` paths. Synced specs change once.
  - `docker scaffold` now copies `patches/`, where `bun patch`, `npm patch`, `pnpm patch` and
    patch-package write patches, into the configs skeleton.
  - Deno installs in CI now run `deno install --frozen` whenever `deno.lock` exists, so a stale
    lockfile now fails CI installs when `deno.version` is unset or an alias. Before, Deno 2.8 or
    later ran `deno ci`, which rejected `installArgs` like `--allow-scripts`. Production installs in
    CI now also pass `--prod` on 2.8 or later.
  - With Deno, projects with only a `deno.json` or `deno.jsonc` are now in the project graph,
    aliased by its `name`, with edges from `jsr:` and `npm:` imports that name another project.
    Their tasks are inferred too, and so are `package.json` scripts, as `deno task <name>`, unless
    `deno.json` has a task with the same name.
  - Deno workspaces now use the members of both `deno.json` and the root `package.json`, and
    `package.json`'s catalogs when both define them, as Deno does.
  - Package manager detection now picks Deno from a `deno.json` or `deno.jsonc`, after every
    lockfile.
  - Version-gated behavior now treats a `latest` or `stable` version as the newest release, and a
    prerelease, like `6.0.0-rc.1`, like its release.
  - npm production installs now pass `--omit=dev` instead of `--production`, which is deprecated and
    warns on npm 12.
  - Focused npm installs, like `docker prune`'s, now pass `--include-workspace-root`, so the root
    package's own dependencies are installed too.
  - For pnpm, `syncProjectWorkspaceDependencies` now writes the `star` and `version` formats as
    `workspace:*`, `version-caret` as `workspace:^` and `version-tilde` as `workspace:~`, as pnpm 9+
    only links workspace packages through `workspace:`, and installed others from the registry.
    Synced specs change once.
  - `syncPackageManagerField` now updates the version in `devEngines.packageManager` when it names
    the package manager, and only updates `packageManager` beside it when it already exists, as pnpm
    11+ prefers `devEngines.packageManager` and warns when they differ. Yarn still gets
    `packageManager`, which is all Yarn Switch reads.
  - pnpm and Nub patches are now part of a locked dependency's hash, so editing a patch changes task
    hashes.
  - Nub installs in CI now run `nub install --frozen-lockfile` whenever a lockfile exists,
    production installs included, instead of `nub ci`, which rejected most `installArgs`, like
    `--prefer-offline`. The flag is left out when `installArgs` has one, like
    `--no-frozen-lockfile`.
  - Nub production installs, like `docker prune`'s, now use a store inside `node_modules`, instead
    of one shared by the machine, which a Docker image's later stages don't have.
  - `syncPackageManagerField` no longer pins Nub in a repo that another package manager owns,
    through `packageManager`, `devEngines.packageManager` or its lockfile. nub then switched to its
    own format, which ignores that manager's config, like `pnpm-workspace.yaml`.
  - Inferred Nub tasks now also list the `node` toolchain, so they run on its Node.js version when
    it's enabled, and their task hashes change once. Tasks you write that run `nub` need
    `toolchains: ['node']` for that.
  - For Nub in a repo that npm owns, `syncProjectWorkspaceDependencies` now writes the formats npm
    supports, like `file:` instead of `workspace:*`, as nub writes them into `package-lock.json`,
    which npm can't read. Synced specs change once.
  - Nub workspaces now read `pnpm-workspace.yaml` only in repos that pnpm owns, and `.yarnrc.yml`
    catalogs in repos that Yarn owns, as nub does.
  - `nubr` is now a Nub executable.
  - Yarn installs in CI now freeze `yarn.lock` on Yarn 1 (`--frozen-lockfile`) and Yarn 6
    (`--immutable`), which don't do it themselves, unlike Yarn 2–4. CI installs with a stale
    `yarn.lock` now fail on Yarn 1 and 6. The flag is left out when `installArgs` has one, like
    `--no-immutable`.
  - For Yarn 1, which has no `workspace:` protocol, `syncProjectWorkspaceDependencies` now writes
    the `workspace` format as `*`, `workspace-caret` as `version-caret` and `workspace-tilde` as
    `version-tilde`. Yarn 1 couldn't install the synced `workspace:` dependencies, and the sync only
    adds missing ones, so remove those by hand.
  - Yarn's commands now follow its major version from `yarn.lock` when `yarn.version` is unset or a
    range, instead of taking Yarn 1's commands for Berry and Yarn 2+'s for Yarn 1.
  - Focused and production installs on Yarn 2 and 3 now fail with the command to run when the
    workspace-tools plugin, which `yarn workspaces focus` needs, isn't in `.yarn/plugins`.
  - `docker scaffold` no longer copies Yarn's install state (`.yarn/install-state.gz`,
    `.yarn/build-state.yml` and Yarn 6's `.yarn/ignore`) or `.yarn/unplugged`, which holds packages
    built on the host, over what `docker setup` installed.
  - Fixed Yarn Plug'n'Play repos, and Deno workspaces without a `package.json`, installing
    dependencies on every run. moon took the missing `node_modules` as a first install, which skips
    the change check and dedupe, and installs in `--affected` runs. They're now reported as
    installed once `.pnp.cjs` exists, and outside CI for Deno, which caches dependencies globally.
  - Fixed `package.json` fields that npm accepts but the toolchain couldn't parse failing every moon
    command, like `"version": "1.0"`, `"bundleDependencies": true` or an `engines` array. Those
    fields are now skipped.
  - Fixed `sync_project` rewriting every dependency in a field it changed, which could turn a range
    like `>=1.0.0 <2.0.0` into `>=1.0.0, <2.0.0`, which npm rejects. Only the synced entries are now
    written.
  - Fixed `sync_project` failing every task in a JavaScript project without a `package.json`.
  - Fixed synced peer ranges for 0.x packages being `^0.0.0`. They're now `^<version>`.
  - Fixed `rootPackageDependenciesOnly` failing on empty dependency fields.
  - Fixed inferred tasks failing the project graph for a script that can't be a task ID, like a
    `"//"` comment, or that a shell couldn't split. They're now skipped, or split on whitespace.
  - Fixed inferred tasks being disabled in CI when the script contained `-w` anywhere, like in
    `--max-warnings`, `--write` or `build-web.js`. Watch, help and version options are now matched
    as whole arguments, and `-w` is ignored for package managers, where it selects a workspace.
  - Fixed scripts named like lifecycle hooks, such as `prettier`, `preview` and `postcss`, not being
    inferred. Only `pre<name>` and `post<name>` scripts with a `<name>` script are skipped, and
    `deno.json` tasks, which have no hooks, are no longer filtered by prefix.
  - Fixed root scripts that run `moon` being inferred, which made moon run itself recursively.
  - Fixed scripts whose names clean to the same task ID, like `build:js` and `build-js`, replacing
    each other. The first one is kept.
  - Fixed projects that share a package name, like examples, being left out of the project graph
    except for one. The first one is still the target for dependencies.
  - Fixed a full plugin cache failing `locate_dependencies_root`.
  - Fixed `initialize_toolchain` failing on an unknown `packageManager`, and linking to a page that
    doesn't exist.
  - Fixed lockfile parse errors showing a virtual path instead of the real one.
  - Fixed an empty workspace entry in `bun.lock` panicking while parsing the lockfile.
  - Fixed a `bun.lockb` that `bun` can't read, or a missing `bun`, failing every task hash. It's now
    skipped with a warning.
  - Fixed a version that can't be parsed in `bun.lock`, `deno.lock`, `package-lock.json`,
    `pnpm-lock.yaml`, `yarn.lock` or `package.json` failing every task hash. The version is now
    skipped.
  - Fixed `bun.lock` entries with an unknown shape failing to parse the lockfile. They're now
    skipped.
  - Fixed `bun.lock` packages without an integrity being hashed by an empty string, so their
    upgrades never changed a task hash.
  - Fixed `package-lock.json` files with a `lockfileVersion` above 3 returning no dependencies.
    They're now parsed like version 3.
  - Fixed `bun dedupe` failing every run after an install on Bun 1.4.0 with `bun.lockb`. It now
    requires Bun 1.4.1.
  - Fixed inferred `deno.json` tasks with `dependencies` running them twice, once as moon tasks and
    again in `deno task`. They now run `deno task --eval "<command>"`, and tasks with only
    `dependencies` are `noop`.
  - Fixed `deno.json` tasks named like npm lifecycle scripts, like `install`, not being inferred.
  - Fixed `deno.lock` npm packages being keyed as `npm:<name>`, so task hashes recorded the
    `package.json` requirement instead of the locked version. Deno task hashes change once.
  - Fixed `deno.lock` packages with a `_` in their name, like `string_decoder`, being dropped.
  - Fixed `docker prune` failing with npm for a project at the workspace root, like in a
    single-package repo, as `--workspace` only accepts members. The root package is now left out.
  - Fixed `npm dedupe` failing with `ERESOLVE` when the install needs `installArgs`, like
    `--legacy-peer-deps`. It now gets the npm toolchain's `installArgs` too.
  - Fixed pnpm production installs, like `docker prune`'s, aborting without a TTY when
    `node_modules` has dev dependencies. They now pass `--config.confirmModulesPurge=false`.
  - Fixed pnpm's default catalog being left out of task hashes when it's defined as
    `catalogs.default`, or referenced as `catalog:default`.
  - Fixed pnpm 8 lockfiles (v6), whose keys start with `/`, giving task hashes no locked versions.
    Task hashes change once for them.
  - Fixed pnpm 12's experimental v13 lockfiles giving task hashes versions instead of integrities.
  - Fixed moon setting up Nub twice, as `nub` and `unstable_nub`, which could fail runs with
    `proto::store::shim::create_failed`. The toolchain now requires and loads `unstable_nub`, the ID
    that moon configures.
  - Fixed `nub dedupe` failing installs in Yarn repos, as nub won't write `yarn.lock`. It's now
    skipped there.
  - Fixed Yarn 6's JSON `yarn.lock`, and an empty `yarn.lock`, failing every task hash.
  - Fixed `yarn dedupe` failing every install after the first on Yarn 1 when `yarn.version` is unset
    or an alias like `classic`. Yarn 1 now gets `yarn-deduplicate`.
  - Fixed production installs, like `docker prune`'s, failing on Yarn 2 and later with
    `yarn install --production`, which they removed, when `yarn.version` was unset or an alias, for
    any Yarn 6, and without focused packages. They now run `yarn workspaces focus --production`,
    with `--all` when no packages are focused.
  - Fixed Berry `yarn.lock` entries that merge an alias, like
    `alias@npm:is-number@7.0.0, is-number@npm:^7.0.0`, only being recorded under the alias, so the
    real package's locked version never reached task hashes. Task hashes change once for them.
  - Fixed packages with `root-workspace` in their name being left out of task hashes.
  - Fixed dependencies being installed before Node.js and the package manager were set up, as moon
    v3 no longer waits for them implicitly. They're now required before installing.
- **Node**
  - Brought back the `syncVersionManagerConfig` setting, which writes `version` to `.nvmrc` or
    `.node-version` in the JavaScript toolchain's dependencies root, only when it changes.
  - The default Docker image when `version` isn't set is now `node:lts` instead of `node:latest`,
    which follows Node.js's Current release.
  - `.nvmrc` and `.node-version` are now config files, so `docker scaffold` copies them into the
    configs skeleton.
  - Fixed the default Docker image for a version bound being the oldest allowed version, like
    `node:20` for `>=20`, or one outside the range, like `node:22` for `<22`. It's now
    `node:latest`.
  - Fixed the default Docker image not existing for the `stable`, `lts-<codename>` and
    `lts/<codename>` aliases. They now use `node:lts` and `node:<codename>`. `canary` and
    pre-releases, which have no images, now use `node:latest`.
  - Fixed an entry in nodejs.org's index that can't be parsed failing version loading. It's now
    skipped.
- **npm, pnpm, yarn, nub**
  - Stabilized the `nub` plugin and no longer requires the `unstable_` prefix.
  - `pn` and `pnx`, which pnpm 11 and 12 ship, are now pnpm executables.
  - `nubr`, which nub ships since v0.9.3, is now a Nub executable.
  - Nub now requires the `node` toolchain, like the other package managers.
  - `.yarnrc`, Yarn 1's config file, is now a Yarn config file.
  - Deprecated the Yarn `plugins` setting, which never ran in moon v2. Yarn 4 and later bundle the
    official plugins. For Yarn 2 and 3, commit `.yarn/plugins` and `.yarnrc.yml`.
  - Yarn's `installArgs` now documents that `yarn workspaces focus` doesn't get them.
  - Includes `node_depman_tool`'s Yarn changes: `yarn.version` wins over `yarnPath`, Yarn 1–5 come
    ahead of `~/.yarn/bin` on `PATH`, and Yarn 6 no longer runs Yarn Switch.
  - Fixed `initialize_toolchain` linking to a page that doesn't exist.
  - Fixed the Nub config's docs link.
- **Python**
  - Stabilized the plugin and no longer requires the `unstable_` prefix.
  - `uv sync` at a uv workspace root now passes `--all-packages`. A plain `uv sync` at a root with
    its own `[project]` only synced the root package, and uninstalled the other members.
  - A venv is now recreated when its Python doesn't match `version`, so a version bump takes effect.
    Before, tasks kept running the venv's old Python.
  - Commands and tasks now get `VIRTUAL_ENV` for the venv, so Poetry and `uv pip` use a custom
    `venvName`. uv also gets `UV_PROJECT_ENVIRONMENT` when `venvName` isn't `.venv`, as `uv sync`
    otherwise creates and fills `.venv`.
  - uv commands now always get `--no-progress`, and `--no-managed-python --no-python-downloads` when
    `version` is set, after any configured `syncArgs` or `venvArgs`. Configuring any arg used to
    drop them, so uv could download its own Python. Pass `--managed-python` to use uv's Python.
  - Production installs from `docker prune` now remove what they exclude: uv uses
    `--no-default-groups` instead of `--no-dev`, so every default group is dropped, and Poetry runs
    `poetry sync --only main` (`poetry install --sync --only main` for Poetry 1.x).
  - uv commands and tasks now get `UV_PYTHON` when `version` is a version, or a partial version like
    `3.14`, with `uv` and `uv-pip`. uv used to pick a `.python-version` or `requires-python` over
    moon's Python, so it failed to find it, downloaded its own, or recreated the venv on every
    `uv run`. Requirements with a range, like `^3.12` or `>=3.11`, still leave the choice to uv.
  - `uv sync` now passes `--locked` in CI when `uv.lock` exists, so a stale lockfile fails the
    install, instead of being silently re-locked. It's skipped when `syncArgs` has `--locked` or
    `--frozen`, or `UV_LOCKED` or `UV_FROZEN` is set.
  - pip and `uv pip` now install a project with only a `pyproject.toml`. A project with a
    `[build-system]` is installed with `-e .`, and one without only gets its dependencies, as with
    uv. Nothing is installed when there's nothing to install.
  - `uv.lock` and `poetry.lock` now come first in the toolchain's lockfiles, followed by
    `pylock.toml`, `requirements.txt`, `Pipfile.lock` and `constraints.txt`. moon only hashes the
    first lockfile that exists, so editing `requirements.txt` next to a `constraints.txt`, or
    `uv.lock` next to an exported `requirements.txt`, never re-ran the install. Dependencies are
    reinstalled once.
  - The project graph now includes `[dependency-groups]` and `tool.uv.dev-dependencies` as
    development dependencies, uv sources inherited from the workspace root, uv `path` sources, and
    Poetry `path` dependencies. Poetry 1.x projects, with only `[tool.poetry]`, now get an alias.
  - `moon docker scaffold` no longer copies venvs into the sources skeleton.
  - `moon docker setup` with uv or Poetry now installs only third-party packages, with
    `uv sync --no-install-local` (uv 0.8.14+) or `poetry install --no-root --no-directory` (Poetry
    1.8+), as the configs skeleton has no sources to build local packages from. The next install,
    once the sources are copied, installs them. Requires moon to write the phase to
    `dockerManifest.json`.
  - `moon docker scaffold` now stubs each project's `__init__.py` files, and the readme and license
    files that its `pyproject.toml` points to, in the configs skeleton for pip and `uv pip`, and
    copies `setup.py` and `setup.cfg`. `docker setup` failed to build local packages without them.
  - Task hashes now include every declared dependency, by scope: optional dependencies,
    `[dependency-groups]`, `tool.uv.dev-dependencies`, `[build-system].requires` and the Poetry
    tables. A requirement without a version, or with one that can't be parsed like `~=1.4.2`, now
    uses its locked version, where before it was skipped. Every Python task hash changes once.
  - Package manager detection now checks for `[tool.uv]` and `[tool.poetry]` in `pyproject.toml`,
    and no longer picks pip for a `Pipfile`, which pip can't install.
  - `uv-pip` now installs from `pylock.toml` when it exists, ahead of `requirements.txt`. pip still
    ignores it, as its support is experimental.
  - pip and `uv pip` now install the `dev` dependency group outside production, when there's no
    requirements file, as uv does. pip needs 25.1 or later in the venv, so older pips skip the
    group.
  - Task commands `pip3` and `uvx` are now detected, and so is the `.python-versions` file.
  - Panics now report their message, instead of an `unreachable` WASM trap error.
  - A lockfile or manifest that can't be parsed, like `uv.lock` or `pyproject.toml`, is now skipped
    with a warning that names it, instead of failing every task that hashes it.
  - Dependencies are now reported as installed once the venv has packages besides pip, setuptools
    and wheel. In CI, moon skips the install when they are, like when the venv is restored from a
    cache.
  - Fixed the default Docker image for a version bound being the oldest allowed version, like
    `python:3.10` for `>=3.10`, or one outside the range, like `python:3.13` for `<3.13`. It's now
    `python:latest`.
  - Fixed `uv-pip` requiring a toolchain named `unstable_uv-pip`, so it could never be used. It now
    requires `unstable_uv` for the venv and `unstable_pip` for its install args.
  - Fixed `requirements.txt` files with hashes, continuation lines or comments, like those from
    `uv export` and `pip-compile`, being parsed as empty.
  - Fixed a requirement or field in `pyproject.toml` that can't be parsed failing the whole file,
    which failed the project graph. The requirement is now skipped.
  - Fixed the default Docker image for pre-release versions, like `python:3.15.0rc2`, and aliases.
  - Fixed the config link shown by `moon toolchain add`.
  - Fixed a version that can't be parsed in `poetry.lock`, `uv.lock` or `pylock.toml` failing every
    task hash. The version is now skipped.
  - Fixed commands and tasks activating the closest venv to their directory, like one in a nested
    package, instead of the venv of their dependencies root. The root that moon passes (since moon
    v3) is now used, and only without one is a venv located upwards.
  - Fixed the venv being created, and dependencies installed, before the package manager was set up,
    as moon v3 no longer waits for it implicitly. It's now required before both.
- **Pip**
  - Stabilized the plugin and no longer requires the `unstable_` prefix.
  - `installArgs` now documents that it also applies to `uv pip install`, when the Python
    toolchain's `packageManager` is `uv-pip`.
  - Task commands that run `pip3` are now detected.
  - Deprecated the `version` setting, which never did anything, as the venv uses the pip that ships
    with Python.
- **Poetry**
  - Stabilized the plugin and no longer requires the `unstable_` prefix.
- **uv**
  - Stabilized the plugin and no longer requires the `unstable_` prefix.
  - Task commands that run `uvx` are now detected.
- **Ruby**
  - Stabilized the plugin and no longer requires the `unstable_` prefix.
  - Commands now run `bundle` instead of `bundler`. proto only shims `bundle`, so `bundler` could
    resolve to the system Ruby's Bundler, like `/usr/bin/bundler` on macOS.
  - `frozen` is now applied with `BUNDLE_FROZEN` on the install command, instead of being persisted
    into `.bundle/config`, so it no longer blocks `bundle add` and `bundle update` outside of moon.
    Bundler's local config takes precedence over environment variables, so checkouts set up by 0.1.x
    stay frozen until you run `bundle config unset --local frozen`.
  - The `bin/` binstubs directory is now only added to `PATH` for tasks, and only when it exists. It
    was previously added for all commands, including other toolchains' commands, where binstubs like
    `bin/yarn` or `bin/vite` could shadow their tools.
  - Task hashes no longer include `version` (moon already hashes it), `bundlePath` or `frozen`.
  - Installs in CI are now frozen when a lockfile exists, as Bundler would otherwise rewrite an
    out-of-date lockfile. A lockfile that doesn't list the CI platform now fails the install, which
    `bundle lock --add-platform <platform>` fixes.
  - Task hashes now include the locked version of every gem in the Gemfile, so they change once, and
    then after each `bundle update`.
  - `bundlePath` is now only read from the workspace's toolchain config. moon checks for installed
    gems in it, so a project's override reinstalled them on every run. A project's value is now
    ignored with a warning.
  - A `Gemfile.lock` that can't be parsed is now skipped with a warning, instead of silently, and a
    `Gemfile` or `Gemfile.lock` that can't be read no longer fails every task that hashes it.
  - Local gems in subdirectories of a Gemfile, like `gem "billing", path: "libs/billing"`, are now
    reported as members of its dependency root, so their projects get the root's install. Commands
    also set `PROTO_RUBY_VERSION` when `version` is configured, as moon doesn't set it for a shared
    root's commands.
  - Tasks that run a gem executable which is only installed in the bundle, like `rspec`, now run it
    with `bundle exec`. A binstub of the same name in `bin/` takes precedence.
  - Project graph inference now adds edges from gemspec dependencies, sets the gem name as the
    project alias, and finds `path` block gems by name.
  - Lockfile versions with RubyGems segments, like `7.1.3.4` or `1.0.0.pre`, are now parsed, and git
    gems are hashed by their revision.
  - Task detection now includes `rails`, `rspec` and `rubocop`, and project detection includes
    `Rakefile` and `.rspec`.
  - Added `prune_docker` support. `moon docker prune` now persists the skipped groups with
    `bundle config set --local without`, as `bundle exec` fails on the missing gems otherwise, and
    runs `bundle clean` to remove their gems when `deleteVendorDirectories` is enabled.
  - Docker scaffolding now copies `lib/**/version.rb`, which gemspecs created by `bundle gem`
    require, so `bundle install` no longer fails in the configs phase.
  - Project graph inference now supports `gems.rb`, `path "<dir>" do` blocks, `gem` calls that span
    multiple lines, and `gemspec path:`.
  - Fixed the default Docker image for a version bound being the oldest allowed version, like
    `ruby:3.3` for `>=3.3`, or one outside the range, like `ruby:3.4` for `<3.4`. It's now
    `ruby:latest`.
  - Fixed `bundlePath` changes never being applied once `.bundle/config` exists. The `path` setting
    is now compared against the local config, and updated when it differs.
  - Fixed `moon init` pre-filling an invalid `version` from a `.ruby-version` for another engine,
    like `jruby-9.4.5.0`.
- **Rust**
  - `CARGO_INSTALL_ROOT` and `CARGO_HOME` are now used as-is for the globals directories when they
    already are a `bin` directory, instead of appending another `bin`.
  - **Behavior change:** When `version` is a fully-qualified version or channel, tasks now run with
    that toolchain by setting `RUSTUP_TOOLCHAIN`, as rustup ignores moon's `PROTO_RUST_VERSION`.
    This overrides `rust-toolchain.toml` and `rustup override` for moon tasks; enable
    `syncToolchainConfig` to keep editors and ad-hoc `cargo` in step. A `RUSTUP_TOOLCHAIN` set in
    your shell still takes precedence, but one set in a task's `env` is overwritten.
  - **Behavior change:** Bare task commands are no longer rewritten to `cargo <command>` when the
    command exists on its own. For example, `make` stays `make` when `cargo-make` is installed,
    while `nextest` still becomes `cargo nextest`.
  - `components` and `targets` are now installed for the configured toolchain with `--toolchain`.
  - `syncToolchainConfig` now also merges `components` and `targets` into `rust-toolchain.toml`, so
    rustup installs them for editors and ad-hoc `cargo` too. Existing entries are kept.
  - `cargo-binstall` is now installed from its prebuilt GitHub release instead of being compiled
    with `cargo install`, which took minutes on cold CI runners. It falls back to `cargo install`
    when the download or unpacking (with `tar`) fails, or on hosts other than x64 and arm64 Linux,
    macOS, and Windows. The failure is logged as a warning, and its `install-cargo-binstall`
    operation fails without an error, as moon fails the environment setup for an operation's error.
  - Panics now report their message, instead of an `unreachable` WASM trap error.
  - A `Cargo.lock` or `Cargo.toml` that can't be parsed is now skipped with a warning that names it,
    instead of failing every task that hashes it.
  - Dependencies are now reported as installed when `Cargo.lock` exists, instead of moon checking
    for `target`. With `CARGO_TARGET_DIR` set elsewhere, every run was a first install.
  - Fixed the default Docker image for a version bound being the oldest allowed version, like
    `rust:1.69` for `>=1.69`, or one outside the range, like `rust:2` for `<2`. It's now
    `rust:latest`.
  - Fixed `addMsrvConstraint` and `syncToolchainConfig` writing values that Cargo and rustup reject,
    like `rust-version = "stable"` or `channel = "~1.80"`. Versions that can't be written are now
    skipped with a warning, including partial versions like `1.80` for `syncToolchainConfig`, as
    rustup treats them as a separate toolchain.
  - Fixed `addMsrvConstraint` only setting `package.rust-version` when the root `Cargo.toml` has
    both `[workspace]` and `[package]`.
  - Fixed project relationships not being inferred from `workspace = true`, renamed
    (`package = "..."`), and `[target.*]` path dependencies.
  - Fixed `docker prune` deleting binaries in target triple and custom profile directories, and
    ignoring `CARGO_TARGET_DIR` and `build.target-dir`. A separate `build-dir` is now removed too.
  - Fixed the default Docker image for channels, as `rust:stable` and others don't exist. Stable and
    beta now use `rust:latest`, and nightly uses `rustlang/rust:nightly`.
  - Fixed `.cargo/config` (without an extension) not being detected as a config file.
  - Fixed `CARGO_HOME/bin` not being added to `PATH` when `CARGO_INSTALL_ROOT` is set.
  - Fixed bare dependency requirements (`1.2.3`) being parsed as exact versions instead of caret
    requirements, so task hashes with `hasher.optimization: accuracy` now track the resolved version
    from `Cargo.lock`. `[target.*]` dependencies are now included as well.
  - Fixed `workspace = true` dependencies being hashed with the wrong version, or none, when the
    workspace root is also a package that declares or inherits the same dependency.
    `[workspace.dependencies]` are now returned as `inheritable_dependencies` instead of being
    merged into the root package's `dependencies`, so its tasks no longer hash every workspace
    dependency.
  - Includes `rust_tool` fixes for toolchain file precedence, Windows ARM64, and failed `rustup`
    commands.
  - Fixed a failed `cargo metadata` while pruning for Docker showing a JSON parse error, instead of
    cargo's error.
  - Fixed a package version that can't be parsed in `Cargo.toml` failing every task hash. The
    version is now skipped.

#### 🔌 Extensions

- **Download**
  - Files are now downloaded directly to disk, instead of being loaded into memory.
  - Fixed the URL's query string and fragment being included in the file name.
  - Fixed absolute `--dest` paths failing.
  - Fixed values starting with `http` (without `://`), like `http:file.zip`, being accepted as URLs,
    and crashing.
- **Migrate Nx**
  - Added support for the latest Nx features:
    - `targetDefaults` array entries (unfiltered entries only).
    - `targetDefaults` keyed by executor (applied to project targets with that executor).
    - `targets.*.metadata.description`.
    - `targets.*.dependsOn[].waitFor` (maps to `wait` dependencies).
    - `json` and `workingDirectory` inputs.
    - The `...` spread token.
  - Dependencies on continuous targets are now `wait` dependencies, and continuous targets enable
    `runInCI`, so that they're valid in moon.
  - Fixed `dependsOn[].projects` being mapped to `^` when set to a project name, `{self}`, or
    `{dependencies}`.
  - Fixed `dependsOn` wildcards (`build-*`) and `targetDefaults` globs failing or creating invalid
    tasks.
  - Fixed `dependsOn` not cleaning project and target names (`@scope/name`, `build:prod`) like other
    identifiers.
  - Fixed `cache: false` not disabling the cache.
  - Fixed `fileset` inputs with `dependencies: true` being migrated as project inputs.
  - Fixed input kinds from newer Nx versions failing the migration. They're now skipped.
  - Fixed task `args` from `options` being in a different order on each update of the plugin's
    dependencies. They're now sorted by option name.
- **Migrate Turborepo**
  - Added support for the latest Turborepo v2 features:
    - `turbo.jsonc` files.
    - `global` settings (`futureFlags.globalConfiguration`).
    - `tasks.*.description` and `tasks.*.tags`.
    - `tasks.*.extends: false` (excludes the inherited task).
    - `tasks.*.inputs` structured objects (`startup`, `jit`, `dependencyOutputs` modes).
    - `tasks.*.with` (maps to `wait` dependencies).
    - `$TURBO_ROOT$` and `$TURBO_EXTENDS$` microsyntax.
  - Fixed `globalDependencies` being migrated as project relative inputs, instead of workspace
    relative.
  - Fixed `$TURBO_DEFAULT$` inputs being dropped, instead of mapping to `**/*`.
  - Fixed wildcard and negated `globalEnv` variables not being migrated as env globs.
  - Fixed values from newer Turborepo versions in `inputs`, `outputLogs`, `envMode` and `ui` failing
    the migration. They're now ignored.
  - Fixed tasks being migrated in a different order on each update of the plugin's dependencies,
    like the `inheritedTasks.exclude` list. They're now migrated in name order.
- **Unpack**
  - Replaced `--prefix` (which was ignored) with `--components`, which strips the provided number of
    leading directories from unpacked files.
  - Archives are now downloaded directly to disk, instead of being loaded into memory.
  - Downloaded archives are now removed after unpacking.
  - Fixed failed unpacks (invalid archives, etc) being reported as successful.
  - Fixed existing files not being overwritten when unpacking zip archives.
  - Fixed zip archives not being detected when the URL has a query string, or the extension is
    uppercase.
  - Fixed zip archives requiring `unzip` on Windows. Will now use the built-in `tar` when `unzip` is
    not available.
  - Fixed absolute `--src` and `--dest` paths failing.
  - Fixed local files starting with `http` being treated as URLs.
  - Fixed the source being downloaded before the destination was validated.

#### ⚙️ Internal

- Updated proto to [v0.66.0](https://github.com/moonrepo/proto/releases/tag/v0.66.0).
- Updated Rust to v1.101.0.
- Updated `starbase_process` to v0.4, which reworks how running processes are tracked, and shut down
  when moon receives a signal.
- Updated dependencies.
