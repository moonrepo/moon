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
    - Compiled glob sets are now cached by their patterns, and shared between all tasks with the
      same globs, which most tasks have through inheritance and defaults. Previously, every task
      compiled its own copy, which was the single largest cost of tracking. Changed files are also
      only matched against each distinct glob set once, instead of once per task.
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
- **CLI**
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
    in a new `dependenciesRoots` field, each with a `toolchain`, `root`, and `role`.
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
- **Configuration**
  - Added support for parent traversal globs, with a `...` path segment, like `.../package.json`.
    They match the path after `...` in the directory before it (the project root for project
    relative globs), or in any parent directory up to the workspace root, but never in sibling or
    nested directories. Supported by task inputs, file groups, and other glob settings, but not by
    task outputs or code owners. Token functions that return globs as-is, like `@globs` and
    `@group`, error for them outside of task inputs.
    [Learn more](https://moonrepo.dev/docs/concepts/file-pattern#parent-traversal).
  - Stabilized the `cache.unstable_sharedWorktreeCache` setting in `.moon/workspace.config`. Use
    `cache.sharedWorktreeCache` instead.
  - Stabilized the `unstable_daemon` setting in `.moon/workspace.config`. Use `daemon` instead.
- **Daemon**
  - The daemon has been stabilized and is now enabled by default. If you run into any issues, simply
    set `daemon = false` in your `.moon/workspace.config`.
- **Docker**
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
  - Compiled glob sets are now cached for the lifetime of the process, and shared everywhere the
    same patterns are matched. Compiling a glob set takes ~175-280µs, while a cached one takes
    ~0.1µs, and previously, the `hasher.ignorePatterns` and `hasher.ignoreMissingPatterns` settings
    were compiled for every task that was hashed, which cost ~450µs per task. The same applies to a
    task's outputs when hydrating them from the cache, the `affectedFiles.filter` task option, and
    the project globs that the daemon's watcher matches on every file change.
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

- Updated proto to [v0.65.0](https://github.com/moonrepo/proto/releases/tag/v0.65.0).
- Updated Rust to v1.100.0.
- Updated `starbase_process` to v0.4, which reworks how running processes are tracked, and shut down
  when moon receives a signal.
- Updated dependencies.

## 2.6.10

#### 🚀 Updates

- Added support for `null` as a value in the `owners.paths` map of `moon.yml`. The path is written
  to `CODEOWNERS` without owners, which removes ownership that a broader path would otherwise grant.

#### 🐞 Fixes

- Fixed an issue where `moon mcp` rejected MCP clients that use protocol `2025-11-25` or earlier,
  like VS Code, with "No handler is implemented for custom requests". The server now supports these
  clients and their `initialize` handshake again, alongside clients that use protocol `2026-07-28`.

## 2.6.9

#### 🐞 Fixes

- Fixed an issue where a remote cache request hung for up to an hour when the connection to the
  cache went dead while the TCP socket stayed open. The client now sends an HTTP/2 ping every 5
  minutes while a request is in flight, and fails that request if the ping is not answered within 20
  seconds.
- Fixed an issue where a task's VCS hash included Git-ignored files matched by an input glob in
  another project or at the workspace root. Tracked files and explicitly named inputs still count.
- Fixed an issue where affected queries (`moon query tasks`, `moon query projects`,
  `moon query affected`) hung indefinitely when stdin was an open pipe that never reached EOF, such
  as in git hooks, CI steps, or agent shells. Stdin reads now time out after 5 seconds and fall back
  to VCS changed files.
- Fixed an issue where setting `MOON_TOOLCHAIN_FORCE_GLOBALS` to a list of toolchains would still
  install proto when the other toolchains don't configure a `version`, though only toolchains with a
  `version` are installed with proto.

## 2.6.8

> This is a re-release of v2.6.7 as it failed to publish.

#### 🐞 Fixes

- Fixed an issue where running moon from a subdirectory of the workspace produced different task
  hashes than running it from the root, so nothing hit the cache, and moon installed dependencies
  for the project alone. Toolchain versions are inherited from the workspace root's `.prototools`
  again, and the proto environment of toolchain plugins is rooted at the workspace instead of the
  working directory, so dependency roots and lockfiles above the working directory are found.
- Fixed an issue where `moon mcp` did not exit when its stdin was closed, which is how an MCP client
  stops a stdio server. When a client exited without stopping the server, like when it was killed,
  the server kept running in the background.
- Fixed an issue where a task that's restricted to other operating systems with the `os` option was
  reported as passed, though its command never ran, and on subsequent runs as cached, as it was
  hashed and archived like a task that ran. It's now reported as skipped (in the terminal and the
  run report), and is not hashed or cached. Tasks that depend on it still run.
- Fixed an issue where a project that depends on itself, like a package that lists itself in its
  `package.json` dependencies, failed every command with "adding a relationship from a to a would
  introduce a cycle". A dependency on the project itself, by its ID or an alias, is now skipped.
- Fixed an issue where the error for a cycle of project dependencies only named the dependency that
  closed it. It now names every project in the cycle, like `a → b → c → a`, and suggests making one
  of its dependencies a development (or production) dependency, as cycles between the two are
  allowed.
- Fixed an issue where a `*` in a like query (`~` or `!~`) didn't match the `/` of a scoped ID, like
  `@acme/core`. So `project~*` left out scoped projects, `project~*core*` matched nothing, and
  `project!~*utils` kept `@acme/utils`. For identifiers (project IDs and aliases, tags, task IDs,
  and toolchain IDs), a `*` now also matches `/`. `projectSource` is a path, so a `*` still doesn't
  match `/` there.
- Fixed an issue where a dependencies workspace member with characters that are glob syntax to moon,
  but not to its ecosystem, like the parentheses of `apps/my app (1)` in the `workspaces` of a
  `package.json`, failed every command with "Failed to create glob from pattern". A member without
  glob syntax (`*`, `?`, `[`, or `{`) is now matched as a literal path. A member that still isn't a
  valid glob fails with an error that names the toolchain and the member.

## 2.6.7

#### 🐞 Fixes

- Fixed an issue where running moon from a subdirectory of the workspace produced different task
  hashes than running it from the root, so nothing hit the cache, and moon installed dependencies
  for the project alone. Toolchain versions are inherited from the workspace root's `.prototools`
  again, and the proto environment of toolchain plugins is rooted at the workspace instead of the
  working directory, so dependency roots and lockfiles above the working directory are found.
- Fixed an issue where `moon mcp` did not exit when its stdin was closed, which is how an MCP client
  stops a stdio server. When a client exited without stopping the server, like when it was killed,
  the server kept running in the background.
- Fixed an issue where a task that's restricted to other operating systems with the `os` option was
  reported as passed, though its command never ran, and on subsequent runs as cached, as it was
  hashed and archived like a task that ran. It's now reported as skipped (in the terminal and the
  run report), and is not hashed or cached. Tasks that depend on it still run.
- Fixed an issue where a project that depends on itself, like a package that lists itself in its
  `package.json` dependencies, failed every command with "adding a relationship from a to a would
  introduce a cycle". A dependency on the project itself, by its ID or an alias, is now skipped.
- Fixed an issue where the error for a cycle of project dependencies only named the dependency that
  closed it. It now names every project in the cycle, like `a → b → c → a`, and suggests making one
  of its dependencies a development (or production) dependency, as cycles between the two are
  allowed.
- Fixed an issue where a `*` in a like query (`~` or `!~`) didn't match the `/` of a scoped ID, like
  `@acme/core`. So `project~*` left out scoped projects, `project~*core*` matched nothing, and
  `project!~*utils` kept `@acme/utils`. For identifiers (project IDs and aliases, tags, task IDs,
  and toolchain IDs), a `*` now also matches `/`. `projectSource` is a path, so a `*` still doesn't
  match `/` there.
- Fixed an issue where a dependencies workspace member with characters that are glob syntax to moon,
  but not to its ecosystem, like the parentheses of `apps/my app (1)` in the `workspaces` of a
  `package.json`, failed every command with "Failed to create glob from pattern". A member without
  glob syntax (`*`, `?`, `[`, or `{`) is now matched as a literal path. A member that still isn't a
  valid glob fails with an error that names the toolchain and the member.

## 2.6.6

#### 🐞 Fixes

- Fixed an issue where development and build dependencies that inherit their version from the
  workspace, like `serde = { workspace = true }` under `[dev-dependencies]` in Cargo, were not
  included in task hashes, as their version was only looked up in the workspace's dependencies of
  the same scope. Inherited versions are now resolved from the workspace's dependencies (like
  `[workspace.dependencies]`) whichever scope inherits them, including for a project at the root of
  the workspace. When an inherited version can't be resolved, its locked versions are hashed
  instead. Tasks of affected projects will have a new hash, so they will not be cached on their
  first run after upgrading.
- Fixed an issue where the `unstable_nub` toolchain failed to load without a `plugin` locator
  ("unstable_nub.plugin: a locator is required for plugins"), unlike every other built-in toolchain.
  This includes the `unstable_nub: {}` that the docs show, and the config that
  `moon toolchain add unstable_nub` writes.
- Fixed an issue where an environment variable input (`$VAR` in `inputs`) that was not set, and the
  same variable set to an empty string, produced the same task hash, so a run with one would replay
  the cached output of the other. The same applied to environment variable inputs of toolchain setup
  and install commands. Tasks with an environment variable input that is not set will have a new
  hash, so they will not be cached on their first run after upgrading. A result cached by an earlier
  version while the variable was not set may still be used when it's set to an empty string, until
  the result expires from the cache.
- Fixed an issue where the task `inputs` docs didn't state that the name of an environment variable
  input must be uppercase. An input with lowercase letters in its name, like `$http_proxy`, is a
  file path.
- Fixed an issue where an environment variable name of only underscores, like `$_` or `$__`, was
  substituted, so a path like `$__proto__.txt` became `proto__.txt`, and one like `$_x` used the
  value of `$_`, which Bash sets to the path of the program it runs. A name must now contain a
  letter or number, and other names are kept as-is.
- Fixed an issue where a command failed to run when a toolchain added a path to `PATH` that can't be
  joined into it, like the `node_modules/.bin` of a project in a `packages/a:b` directory on Unix
  (as `:` is the `PATH` separator), or a path with a `"` on Windows. These paths are now skipped
  with a warning. On Windows, a path with a `;` continues to be quoted and kept.
- Fixed an issue where a project in a directory with glob characters in its path, like
  `packages/x:y` or `packages/app (old)`, failed to run with "Failed to create glob from pattern",
  and one like `packages/[lib]` silently matched the files of other projects instead of its own. The
  project's path is now escaped when moon walks or matches with the task's input and output globs.
  Globs shown by `moon task`, or passed to commands by `@globs`, `@in`, and `@out`, are unchanged.
- Fixed an issue where a binary of a dependency with the same name as the task's shell, like a
  `bash` or `sh` in `node_modules/.bin`, ran instead of the shell, and replaced the task's command.
  The shell is now located using the `PATH` that moon was run with, before toolchain paths are added
  to it, and never within a `node_modules` directory, which a package manager adds to it when
  running moon from a script. Only when it can't be found there is it located using the task's
  `PATH`.
- Fixed an issue where a task that failed would not hydrate from the cache on its next run, even
  though a cached result of a run that passed existed for its hash, and would run again instead.
  This applied to a failure at any hash, not just the current one, and in a read-only cache
  (`--cache read`), it never recovered, as the result of the failed run was never replaced. When
  hydrating from a local archive, existing outputs are now removed first, so outputs left by a run
  that failed, or by a run at another hash, don't remain.
- Fixed an issue where a task's `cacheLifetime` was not applied to results in the local CAS
  (`experiments.casOutputsCache`) or the remote cache, so an expired result was hydrated when the
  task's last run was recent, like after switching to another hash and back, or after a run that
  failed. A result is now checked against the lifetime by when it was stored.
- Fixed an issue where a task's `timeout` greater than 24 hours was never enforced, for the task and
  its checks, and a timeout of `0` cancelled the task immediately. A `timeout` can now be up to 1
  week (`604800`), and a greater value fails to load the configuration. A timeout of `0` disables
  it, which can be used to remove an inherited timeout.

## 2.6.5

#### 🐞 Fixes

- Fixed an issue where the file groups docs stated that a project-level file group overrides an
  inherited file group of the same name. Since v2, they are merged together, with project-level
  inputs appended last, and since v2.5, `workspace.mergeStrategies.fileGroups` can be used to
  replace instead.
- Fixed an issue where every `moon run` and `moon ci` failed in a Git repository without any commits
  (after `git init`), as `HEAD` couldn't be resolved. Until the first commit, the `$vcsRevision`
  token is empty, and there are no revisions to compare, so all uncommitted files are considered
  changed.
- Fixed an issue where the daemon's memory grew without bound on Linux, and it couldn't be stopped
  with `moon daemon stop` or `SIGTERM`. Its file watcher registered a watch for every directory in
  the workspace, including `node_modules` and VCS ignored directories, and followed symlinks, which
  revisits the same directories through every link to them, so in a pnpm workspace the registration
  never finished. The watcher now skips ignored directories and symlinks, and is registered on its
  own thread, so the daemon can shut down at any time. The same symlink walk on macOS and Windows
  has also been removed.
- Fixed an issue where running tasks with `--affected` outside of CI, like in a VCS hook, never
  installed dependencies, so the tasks failed in a fresh clone or worktree. Dependencies are now
  installed when the toolchain's vendor directory (like `node_modules`) is missing or empty, but
  continue to be skipped when it exists.

## 2.6.4

#### 🚀 Updates

- The Pkl modules generated since v2.6.3 type lists and maps as Pkl's amendable `Listing` and
  `Mapping` only, as Pkl recommends for configuration data. A config that amends its module, and
  assigns a `List`, `Set`, or `Map` to a setting, must convert it with `toListing()` or
  `toMapping()`, or create it with `new Listing { ... }` instead. Updated the Pkl docs and examples
  to match.
- moon now handles `SIGHUP`, which is sent when the terminal is closed, like `SIGTERM`. Running
  tasks receive `SIGHUP`, and are force killed after `pipeline.killProcessThreshold`, the pipeline
  is marked as terminated, and moon exits with code 129. Previously moon was killed immediately, so
  a `kill -HUP` left its tasks running. On Windows, closing the console window is handled the same
  way, instead of aborting the pipeline with code 131.

#### 🐞 Fixes

- Fixed an issue where moon exited with code 1 and printed "Failed to flush buffered output to
  console" when the command reading its output exited early (a broken pipe), instead of exiting
  quietly with code 141.
- Fixed an issue where, with the daemon enabled, a task would fail with "Failed to make daemon RPC
  call" when its stdout/stderr, or its list of output files, was larger than 4 MiB. The daemon now
  accepts messages up to 256 MiB, and if archiving or hydrating outputs through the daemon fails,
  it's done in-process instead of failing the task.
- Fixed an issue where the daemon was silently never used in development containers (like VS Code
  Dev Containers), yet was used in CI environments that aren't Docker containers (like Kubernetes
  pods), where it outlived the run. The daemon is now used in development containers, is never used
  in CI, and the reason it was skipped is logged at the debug level.
- Fixed an issue where `hasher.ignorePatterns` and `hasher.ignoreMissingPatterns` were matched
  against absolute file paths instead of workspace relative paths. A pattern that matched a parent
  directory of the workspace, like `**/.worktrees/**` for a git worktree nested in the repository,
  ignored every input, so tasks were always cached and restored stale outputs. Patterns without a
  `**/` prefix, like `docs/**`, now match as well.
- Fixed an issue where `.env` files with multiple trailing comment markers (`#`) would not parse
  correctly.

#### ⚙️ Internal

- Updated the npm release to publish `@moonrepo/cli` after the `@moonrepo/core-*` packages, and to
  skip versions that are already published, so a failed release can be re-ran. Previously a failure
  could publish a `@moonrepo/cli` version whose binaries were never published.

## 2.6.3

#### 🛡️ Security

- Distrusted the 8 compromised eMudhra intermediate CA keys, and removed the "emSign ECC Root CA -
  G3" root from our bundled root certificates. Previously, anyone in a position to intercept a
  connection could use these keys to forge a certificate for any host, and proto would accept it on
  Linux, and on all platforms for plugins that make requests through Extism's built-in HTTP
  functions.
  - Hosts with certificates that chain to "emSign ECC Root CA - G3" will now fail TLS verification.
  - Requests to OCI registries on Linux still rely on the system certificate bundle, so update your
    `ca-certificates` package.

#### 🐞 Fixes

- Fixed an issue where changing any setting in `.moon/workspace.*`, like `codeowners`, invalidated
  the cache of every task. Only `.moon/extensions.*` and `.moon/toolchains.*` are now implicit task
  inputs.
- Fixed an issue where a task that stopped before running its command, because another task failed
  or a requirement check failed, would be cached on the next run, reusing outputs from its previous
  inputs.
- Fixed an issue where deleted `optional: true` file outputs were not restored on a cache hit, when
  the hash matched the task's last run.
- Fixed an issue where outputs partially restored by a failed cache hydration could be reused as a
  cache hit on the next run.

## 2.6.2

#### 🐞 Fixes

- Fixed an issue where `moon run` exited 0 and counted a running task as skipped after `SIGINT` or
  `SIGTERM`. The process now exits 130 or 143, and the summary no longer calls that task skipped.
- Fixed an issue where a `wait` dependency on an interactive task was allowed, instead of failing
  with an error, as an interactive task runs in isolation, so nothing can run alongside it. The
  error was only raised when the `asyncGraphBuilding` experiment was disabled.
- Fixed an issue where the task hasher logged "only files can be hashed" warnings for directories
  (or symlinks to directories) that match `hasher.ignorePatterns`.

#### 🧰 Toolchains

- **Python**
  - Fixed missing project dependencies for versioned requirements using `workspace = true` in the
    project's `[tool.uv.sources]` with uv.
  - Prevented self-dependency cycles from optional requirements.
- **Rust**
  - Fixed `docker prune` failing with "unknown variant `custom-build`" when a crate has a build
    script, example, bench, or other unsupported target kind.
  - Fixed `docker scaffold` leaving an empty `src/main.rs` in library crates, which failed builds
    with "`main` function not found". Only the crate's existing lib and bin targets (including
    `src/bin`) are now stubbed.
- **TypeScript**
  - Fixed `pruneProjectReferences` removing references from the root `tsconfig.json` when a
    root-level project uses it as its project config.

## 2.6.1

#### 🐞 Fixes

- Fixed an MQL issue where a negated condition (`taskTag!=tag`) was not working correctly with a
  list of values.
- Fixed an unresponsive connection for the HTTP remote storage.

## 2.6.0

#### 🚀 Updates

- **Action pipeline**
  - Improved the performance of the action pipeline's job dispatcher by 10-15x. Dependency
    relationships are now extracted from the action graph once up front, and completed jobs unblock
    their dependents incrementally, instead of re-traversing the graph for every dispatch check.
  - Changed persistent tasks to run when they are processed in the action graph, instead of being
    batched and ran last, in parallel, once all other actions have finished. Persistent tasks now
    run alongside other tasks, and a persistent task no longer blocks the persistent tasks that
    depend on it. Non-persistent tasks are still not allowed to depend on persistent tasks, unless
    they only wait for them to start, with the new `wait` dependency type.
  - Interactive tasks now only block the pipeline until they have completed themselves, instead of
    until every task that was already running has completed.
  - Removed the action graph's "transitive reduction", which never removed any edges, as it started
    from the workspace sync action, which has no dependencies to walk. Edges that are implied by a
    longer path don't change the order that actions run in.
- **CLI**
  - Added OpenTelemetry metrics for the action pipeline, which are exported when `--otel` (or
    `MOON_OTEL`) is enabled.
    - Records `moon.task.runs` and `moon.task.duration` for every task that runs, labeled with the
      target, project, task, toolchains, status, and flakiness.
    - Records `moon.action.executions` and `moon.action.duration` for every action that runs,
      labeled with the target, project, or toolchain that it operated on.
    - Records `moon.operation.executions` and `moon.operation.duration` for every operation within
      those actions, labeled with the operation type, status, and plugin.
  - Added a new `--output-style` option to `moon run`, `moon ci`, `moon check`, and `moon exec`,
    which controls how output is displayed for _all_ tasks, overriding their `options.outputStyle`.
    Since it is requested explicitly, it also applies to primary targets. For example,
    `moon ci :test --output-style buffer-only-failure` keeps passing tasks quiet and prints the full
    output of failing ones.
  - Updated the MCP server (`moon mcp`) to the stateless MCP `2026-07-28` protocol. Clients must
    support this protocol version, as older versions (`2025-11-25` and below) and the `initialize`
    handshake are no longer supported.
- **Cache**
  - Hash manifests are now stored as blobs in the local content-addressable cache, instead of as
    individual files in `.moon/cache/hashes`. The local cache backend is now always enabled, as it
    backs these manifests; storing task _outputs_ in it remains gated by the `cas_outputs_cache`
    experiment. Blobs that no task manifest references (like hash manifests) are now garbage
    collected once older than the cache lifetime, instead of after an hour, while blobs of evicted
    task manifests are still removed after an hour.
  - Added request retries to the HTTP remote cache, which retries a request that failed with a
    transient error (connection failure, timeout, `5xx`, `408`, or `429` response) with exponential
    backoff. Previously, a single failed blob download would fail the task with
    `task_runner::missing_outputs` (#2680).
    - Added a new `remote.cache.retryCount` setting, which defaults to `3`, and can be set to `0` to
      disable retries. Can also be set with the `MOON_REMOTE_CACHE_RETRY_COUNT` environment
      variable.
    - The HTTP remote cache is now disabled when its host is unreachable while connecting, instead
      of every request failing, as each request would have exhausted its retries.
- **Configuration**
  - Added Pkl modules for every configuration file, which are generated to `.moon/cache/schemas/pkl`
    when `pkl` is installed. A `.pkl` config that amends (or extends) its module is type checked by
    Pkl itself, and editors with Pkl support provide completion and documentation for each setting.
  - Added an `args` setting to toolchain `bins` entries, which passes additional arguments to the
    install command, like feature flags (`--no-default-features --features postgres`). Support is
    dependent on each toolchain plugin (#2708).
- **Experiments**
  - Added a new `experiments.explicitTaskOutputStyle` setting, which applies a task's
    `options.outputStyle` to all targets, instead of only transitive (non-primary) ones. Can also be
    enabled with the `MOON_EXPERIMENT_EXPLICIT_TASK_OUTPUT_STYLE` environment variable.
- **Tasks**
  - Added a new `type` setting to task `deps`, which controls when a dependency runs in relation to
    the task. Supports the following values:
    - `required` (default) - Runs before the task, and must complete successfully.
    - `cleanup` - Runs after the task has ran its command, even when the task fails, or the failure
      aborts the pipeline. Useful for tearing down resources, like stopping a database. It's skipped
      when there's nothing to clean up (the task was skipped, or hydrated from the cache, without
      having started a `wait` dependency).
    - `wait` - Runs before the task, but the task only waits for it to start running, not to
      complete. Useful for long-running dependencies, like a development server, and allows
      non-persistent tasks to depend on persistent tasks.
    - Since `cleanup` and `wait` dependencies don't complete before the task runs, they don't
      contribute to the task's hash, and they always run their command, instead of being hydrated
      from the cache.
  - Changed `runDepsInParallel` (when disabled) to skip persistent dependencies when ordering the
    dependencies that follow them, as a persistent dependency never completes. Those dependencies
    are now ordered against the previous dependency that does complete.
  - Added a new `options.expectFailure` task setting, which expects the task to fail, and fails the
    pipeline if it passes instead, with an error to remove the setting. Useful for checks that are
    known to be broken, like after enabling a stricter compiler or lint rule during a migration, so
    that future regressions are caught once fixed (#2536).
    - Unlike `allowFailure`, other tasks can depend on the task, as an expected failure is
      successful.
    - Exit codes `126` (command not executable), `127` (command not found), and `129`-`192` (killed
      by a signal) don't satisfy the expectation, nor do timeouts or signals.
    - The task is never cached, and is not retried after failing as expected, or passing.
    - Cannot be combined with `allowFailure` or `persistent`.
  - Added a new `options.envOverride` task setting, which allows the task's `env` (and `deps.*.env`)
    to override system environment variables (those set in the shell or CI), instead of only being
    set when missing. Supports `true` for all variables, or a list of variable names, like
    `['NODE_ENV', 'TZ']`. `PATH` and `envFile` variables are never overridden (#2679).
- **Toolchains**
  - Added support for the proto `activate_environment` plugin function to toolchains. When building
    a command (for tasks and toolchain operations), the environment of each toolchain that has been
    setup is now activated, which may set environment variables (like `JAVA_HOME` for Java) and
    prepend paths to `PATH`. Variables that are already configured, like a task's `env`, are not
    overridden, and the first toolchain configured for a task takes precedence (#2568).

#### 🧰 Toolchains

- **Deno, Go, Rust**
  - Added `bins.*.args` support, which are custom arguments passed their respective install command.
    Bins with args are installed in separate commands.

#### 🐞 Fixes

- Fixed an issue where a task dependency's `env` (`deps.*.env`) would override system environment
  variables, instead of only being set when missing, like the task's `env`.
- Fixed an issue where a task's resolved `toolchains` list was ordered by an internal hash set,
  instead of by what was configured. The toolchains configured for a task (or inherited from the
  project) now come first, followed by any toolchains they require. This also fixes the
  `$taskToolchain` token, which would expand to a required toolchain (like `npm`) instead of the
  configured one (like `node`), and makes the `append`/`prepend` merge strategies apply to
  toolchains as they do to other task fields. Since this list is part of a task's hash, existing
  caches will be invalidated once.
- Fixed an issue where a task's `options.outputStyle` was applied to primary targets (those
  explicitly requested on the command line) when running in CI, or when the task was hydrated from
  the cache. Primary targets now always display their output, as documented, unless the
  `explicitTaskOutputStyle` experiment is enabled.
- Fixed an issue where JSON output containing project configuration (`moon project --json`,
  `moon query projects`, MCP responses, and webhook payloads) serialized renamed settings under the
  wrong keys: `typeOf` instead of `type` (tasks), `runInCi` instead of `runInCI` (task options), and
  `schema` instead of `$schema`. The output now matches the documented JSON schemas and
  `@moonrepo/types`.
- Fixed an issue where environment variables removed through moon's internal environment bag (for
  example `NO_COLOR` when colors are forced) were not removed from the current process, and could be
  inherited back into the bag on a subsequent read.
- Fixed an issue where a task with `options.retryCount` would attempt to run again after the
  pipeline was aborted (because another task failed) or interrupted (like with Ctrl+C), which
  started a new process that was never terminated, and could continue running after moon exited.
- Fixed an issue where a task that had yet to run its command when the pipeline was aborted or
  interrupted (it was still generating its hash, or waiting on a `mutex`) would run it afterwards,
  which started a process that was never terminated.
- Fixed an issue where tasks that depend on a persistent task would still run when the persistent
  task was skipped (because one of its own dependencies failed), when failures don't abort the
  pipeline (like with `moon ci`).
- Fixed an issue where a task dependency would be inserted into the action graph (and ran) more than
  once, when its `env` was defined in a different order by the tasks that depend on it.
- Fixed an issue where a task that is ran more than once in the same pipeline (with different `args`
  or `env`, as a dependency of other tasks) would fail with a missing dependency hash error, or
  ignore its own dependencies, when running with `--upstream direct`. Its dependencies are now
  linked for every instance of the task, once they are in scope for one of them.
- Fixed an issue where the action graph would fail with a cycle error, when the order of
  dependencies for a task with `options.runDepsInParallel` disabled contradicts a dependency between
  them, and that dependency is linked after they were ordered (like when running with
  `--upstream direct`). Dependencies now always take precedence over the configured order.
- Fixed an issue where a persistent task would run in CI by default, when it defined `outputs`, or a
  `type` of `build` or `test`, which keeps the pipeline running. Persistent tasks no longer run in
  CI, unless `options.runInCI` is explicitly enabled.
- Fixed an issue where a persistent task with `options.runInCI` enabled would be ran in CI on its
  own (by `moon ci` when it was affected, or when a task that it depends on was ran), which keeps
  the pipeline running. In CI, persistent tasks are now only ran when another task depends on them,
  or when they're explicitly passed as a target.
- Fixed an issue where `moon check` would run persistent tasks (those that define `outputs`, or a
  `type` of `build` or `test`), so the command would never complete. Persistent tasks are now only
  ran by `moon check` when another task depends on them.
- Fixed an issue where `moon check` would prompt for a list of tasks to run, or fail with an
  identifier error in non-TTY environments, when the projects being checked have no build or test
  tasks. It now reports that there's nothing to check.

#### ⚙️ Internal

- Updated proto to [v0.62.2](https://github.com/moonrepo/proto/releases/tag/v0.62.0) from 0.60.2.
- Updated Rust to v1.99.0.
- Updated dependencies.

## 2.5.6

#### 🐞 Fixes

- Fixed an issue where a dependency using `cacheStrategy: outputs` would produce a different hash
  for the dependent task when the dependency's outputs were hydrated from the content addressable
  storage (`experiments.casOutputsCache`) instead of being executed. The output glob walk was being
  cached before hydration, resulting in an empty file list when the dependent was hashed.
- Fixed an issue where a task with glob `outputs` would delete and restore its output files on every
  cached run, even when the hash matched the previous run and all files still existed. Each file
  received a new inode, causing file watchers to detect a change. We now record the files matched by
  output globs after each run, and reuse them as-is when they still exist, the same as literal file
  and directory outputs.
- Fixed an issue where the workspace graph cache was not invalidated when a file referenced by an
  `inheritedBy.files` condition was added to or removed from a project, resulting in stale task
  inheritance until the cache was cleared.
- Fixed an issue with the Rust toolchain where rustup binaries would shadow cargo binaries,
  resulting in a broken experience.

## 2.5.5

#### 🚀 Updates

- Changed files aggregation is now cached for improved performance.

#### 🐞 Fixes

- Fixed `moon query` commands not respecting the task `options.runInCI` setting, when running in CI.
- Fixed an issue where `.gitignore` was not copied into Dockerfile's.
- Fixed an issue where previously generated task outputs were cleaned when a hydration fails,
  resulting in a broken task run.

## 2.5.4

#### 🐞 Fixes

- Fixed an issue where `SetupEnvironment` (and other plugin driven commands) would attempt to locate
  the executables of every toolchain declared in the workspace, and fail when one of them had not
  been installed. For example, `moon docker setup` for a Python only project would fail on a
  declared but unused Node.js toolchain. Toolchain executable paths are now only inherited for
  toolchains that have actually been setup.
- Fixed an issue where globbing would unnecessarily traverse into directories that were negated,
  resulting in reduced performance. Globbing is now about 10% faster for these cases.
- Fixed an issue where globbing would exhaust the internal thread pool, resulting in no results
  being returned. When the thread pool is now busy, we'll attempt to retry on the main thread.

#### ⚙️ Internal

- Updated Rust to v1.98.0.
- Updated dependencies.

## 2.5.3

#### 🧰 Toolchains

- **Bun**
  - Updated the embedded `bun` tool to support Windows arm64 (Bun v1.3.10+) and musl based Linux
    (Bun v1.1.35+).
- **Go**
  - Test binary pseudo-packages are no longer inferred as relationships. `go list -deps -test`
    reports a synthetic `pkg.test` package for each tested package; its `.test` suffix kept it from
    matching the package under test, so it resolved to whatever ancestor project it nested under
    (typically the module root) as a phantom development edge. It is now reduced to the real package
    path and recognised as ownership.
  - `go.sum` is now reported as a project-graph input alongside the module's `go.mod`. As the lock
    file pinning resolved dependency versions, a change there (a dependency added, upgraded, or
    dropped) can alter what `go list` resolves for relationship inference, so reporting it keeps a
    locally cached graph from going stale. Only reported when present, since a module with no
    dependencies has no `go.sum`.
- **JavaScript**
  - Updated Bun support for the v1.4 release:
    - Dependencies are now installed with `bun ci` in CI when a `bun.lock` exists (v1.2.20+), as Bun
      does not enable frozen lockfiles in CI automatically.
    - Dependencies are now deduped with `bun dedupe` when the `dedupeOnLockfileChange` setting is
      enabled (v1.4+).
    - Focused installs now include workspace dependencies, by passing `...` dependency relations to
      `--filter` (v1.4+).

#### 🐞 Fixes

- Fixed an issue where a task dependency using the task-tag scope (`~:#tag`) was silently dropped
  when the depending task was defined in an inherited `.moon/tasks/*` config. Tag scoped
  dependencies are now preserved, since `workspace.inheritedTasks` exclude/rename filters can only
  match tasks by ID (#2687).

## 2.5.2

#### 🚀 Updates

- Increased the storage upload timeout from 60 seconds to 300 seconds (5 minutes) to allow more time
  for background operations to complete.
- Updated CI task runs to respect the `outputStyle` task option. Locally, we'll still stream the
  output for primary targets, ignoring that option. We will be revisiting this in v2.6.
- Updated `versionConstraint` in `.moon/workspace.*` to use a range instead of a requirement, which
  allows for more flexible version constraints.

#### 🐞 Fixes

- Fixed an issue where commands executed by toolchain plugins at the workspace root would receive a
  `PWD` environment variable with a trailing slash (an artifact of virtual path conversion). Shells
  that validate `PWD` on startup, like nushell, refused to run, failing the command (#2676).
- Fixed an issue where combining `--force` with `--affected` would not pass affected files to the
  `affectedFiles` task option, as arguments or the `MOON_AFFECTED_FILES` environment variable.
  Forcing now only bypasses the affected selection filter (so unaffected tasks still run), while
  affected files continue to be tracked and passed to the command.
- Fixed an issue where a dependent action could be dispatched (and run to completion) after one of
  its required dependencies had failed and aborted the pipeline. For example, `InstallDependencies`
  could still run its install command after `SetupEnvironment` failed. The pipeline now aborts
  before the failed action is marked as completed, and queued actions no longer start once the
  pipeline has been aborted or cancelled.
- Fixed an issue where setting a task's `env` variable to `null` would also prevent that variable
  from being inherited from an env file (`envFile`). A `null` value now only ignores the variable
  from the system/shell environment, while still allowing an env file to provide a value.
- Fixed an issue where default `--summary` for `moon ci` was not being respected.
- Fixed an issue where resolved lockfile versions were not extracted for a toolchain when a
  range/requirement was defined for the toolchain `version`.

## 2.5.1

#### 🐞 Fixes

- Fixed an issue where `--affected` with `--include-relations` (`-g`) would not select a target
  whose dependency (or dependent) was the task actually affected by the changed files. Only the
  requested targets were being tracked, but a target is marked through a relation when the task on
  the other side of it is marked, and that task is quite often not one that was requested.
- Fixed an issue where a project that isn't part of a toolchain's dependencies workspace (not the
  root, and not a member) would provision its own environment. Since the package manager resolves
  upwards to the same root, this would clobber the workspace's environment, and could fail the
  pipeline when both ran at the same time. Such projects now only setup the toolchain, so that its
  binaries are available on `PATH`.

## 2.5.0

#### 💥 Breaking

- **WASM API**
  - Reworked the `VirtualPath` type from the ground up. Is no longer an enum, but instead a newtype
    wrapper around `PathBuf`.
    - This allows for better interoperability with the Rust ecosystem, and makes it easier to work
      with virtual paths in general.
    - Additionally, because of this change, `VirtualPath` now has access to all `PathBuf` methods,
      which was not possible before.
  - Removed the `from_virtual_path` and `to_virtual_path` extism host functions, `into_real_path`
    and `into_virtual_path` wrapper functions, and `real_path!` and `virtual_path!` macros. Use the
    conversion utils instead (below).

#### 🚀 Updates

- **Action graph**
  - Added a new mechanism where toolchains can specify requirements (other toolchains to be setup)
    for the setup environment action.
- **CLI**
  - Added OpenTelemetry (OTEL) support, for exporting traces, metrics, and logs over OTLP.
    - Added a `--otel` global option (`MOON_OTEL`), for exporting traces and metrics.
    - Added a `--otel-logs` global option (`MOON_OTEL_LOGS`), for exporting log events as OTLP logs.
    - Added a `--otel-service-name` global option (`MOON_OTEL_SERVICE_NAME`), for the reported
      service name.
    - The destination and transport are configured with the standard `OTEL_EXPORTER_OTLP_*`
      environment variables.
  - Updated the `moon setup` action to also setup the toolchain environment, if their dependency
    root is the same as the workspace root. Nested dependency roots will not be setup, as they are
    expected to be setup by their parent project.
  - Updated the `moon exec` (and related pipeline commands) to display action failures in the
    summary at the bottom, instead of interleaved within all actions.
- **Config**
  - Added an unstable `cache.unstable_sharedWorktreeCache` setting to `.moon/workspace.*`, which
    shares the CAS cache between all VCS worktrees on the same machine. Only blobs and manifests are
    shared, as they are portable, while hashes, locks, and states remain worktree-specific. The
    cache is stored in the base checkout's `.moon/cache` directory, or `~/.moon/cache/shared` when
    the repository root has no checkout (bare clones). Requires the `casOutputsCache` experiment.
  - Added environment variable support for cache settings: `MOON_CACHE_CAS_MAX_SIZE`,
    `MOON_CACHE_CAS_VERIFY_INTEGRITY`, and `MOON_CACHE_SHARED_WORKTREE_CACHE`.
  - Added an `env` setting to `.moon/tasks/**/*` configs. These environment variables are inherited
    by all matching projects, and are merged into each project's `env` setting, with project-level
    variables taking precedence.
  - Added a `workspace.mergeStrategies` setting to `moon.*` config, which controls how project
    settings are merged with inherited workspace-level settings. Currently supports `env` and
    `fileGroups`, using the same merge strategies as task merging (`append`, `prepend`, `preserve`,
    and `replace`).
  - Project globs can now be configured with a trailing file, allowing more precise project
    matching. For example, `apps/*/package.json` will only find Node.js projects, and
    `src/**/*.csproj` will only find .NET projects. The path without file name will be used as the
    project identifier (if not defined).
    - This change does not apply to root-level projects. Use a `.` glob or target a moon
      configuration file.
- **Daemon**
  - Added task output archiving and hydrating to the daemon. All of these heavy file system
    operations will now be offloaded into the background via the daemon. Because of this, you'll
    need to inspect the daemon server logs to understand when something fails during archiving or
    hydrating, as the main process will no longer block on these operations.
- **Docker**
  - Improved the scaffolding and pruning workflows, by better handling edge cases, and ensuring its
    more reliable.
- **Experiments**
  - The `asyncAffectedTracking`, `asyncGraphBuilding`, and `nativeFileHashing` experiments are now
    enabled by default. If you run into issues, please report it, and then disable the experiment to
    continue.
- **Project graph**
  - Reworked the project graph to validate cycles per dependency scope partition. Production scoped
    dependencies (`production`, `peer`) and development scoped dependencies (`development`, `build`,
    `root`) are now tracked as separate internal graphs, so relationships that cross the boundary no
    longer fail with a cycle error, or silently drop dependency edges.
- **WASM API**
  - Added a `RealPath` type, which is a newtype wrapper around `PathBuf` that represents a real path
    on the host file system. This is a sibling to the `VirtualPath` type, which represents a virtual
    path in the guest WASM environment.
  - Added `convert_to_virtual_path` and `convert_to_real_path` helper functions for converting
    between real and virtual paths, using a list of host-to-guest path mappings.
    - Can also use `VirtualPathExt::to_real_path` and `RealPathExt::to_virtual_path` extension
      traits for the same functionality.
  - Added `DefineRequirementsOutput.for_setup_environment` and `for_setup_toolchain` fields, which
    allow toolchains to specify requirements for the setup environment and setup toolchain actions,
    respectively.
  - Added `PruneDockerInput.project_dependencies` field, which allows the toolchain to know about
    other projects that the focused project(s) depends on, so it can prune their dependencies as
    well.
  - Updated `DefineRequirementsInput.toolchain_config` to inherit the project-level settings when
    applicable.

#### 🧰 Toolchains

- **Go**
  - The `force` option for `bins` entries is now respected, and will always install the binary.
  - Fixed configured `bins` not being reinstalled when their binaries were uninstalled or deleted
    outside of moon.
  - Reworked relationship inference to match package import paths instead of module paths. Each
    project now resolves a canonical import path (nearest `go.mod` module path plus the project's
    relative directory), and `go list -deps` results are matched against those by longest prefix.
    This makes relationships resolvable in repositories that share a single `go.mod` across all
    projects.
  - Sibling modules required by version without a `go.work` no longer create project relationships,
    since those builds consume the published module rather than the local source. When the `go`
    binary is unavailable, projects with their own `go.mod` under a workspace `go.work` fall back to
    resolving relationships from their direct requires.
  - `replace` directives keep their meaning in the new model: a require replaced by a local
    directory always links to the project at that location (it consumes local source even without a
    `go.work`), while a require replaced by another module never links.
  - Imports within a project's own import path are treated as ownership rather than dependencies.
    `go list -deps ./...` enumerates packages belonging to projects nested inside the scanned
    project, which previously inferred an edge from the parent to every nested child — forming a
    cycle whenever a child declared `dependsOn` on its parent.
- **JavaScript**
  - Added unstable support for [Nub](https://nubjs.com/) as a package manager:
    - Natively uses `nub.lock` (pnpm lockfile format), but will locate dependency roots using other
      package manager lockfiles that nub can operate on.
    - Reads workspace members and catalogs from `pnpm-workspace.yaml` when present, otherwise from
      `package.json`.
    - Does not require the Node.js toolchain, as nub is a standalone binary.
  - Fixed `bun.lock` parsing failing on Git/GitHub dependencies that include both package metadata
    (`dependencies`, `bin`, etc) and an integrity hash.
- **Node**
  - Deprecated the `syncVersionManagerConfig` setting (it never worked correctly).
- **Python**
  - Ensures that package manager toolchains are installed before setting up the environment.
  - Added support to the Docker pruning workflow where we remove `.venv` directories for non-focused
    projects (those that were not explicitly scaffolded).
- **Rust**
  - Fixed an issue where Docker scaffolding would leave behind empty `lib.rs` or `main.rs` files.
  - Fixed configured `bins` not being reinstalled when their binaries were uninstalled or deleted
    outside of moon. Only missing binaries are now installed.

#### 🐞 Fixes

- Fixed an issue where the `--stack` and `--source` options of `moon query projects` displayed each
  other's help text. The filtering behavior itself was correct.
- Fixed an issue where toolchain executable paths were not properly applied to all child processes.
- Fixed an issue where project and task graph node lookups could resolve the wrong entry, or fail
  entirely, after building a partial graph (a subset of projects), as internal node identifiers were
  not re-synced when placeholder nodes were removed.
- Fixed an issue where the async graph builder would fail with "unknown target" when a task
  dependency referenced a project by its alias.
- Fixed an issue where the async graph builder would produce differently ordered graphs across runs,
  as projects were inserted in completion order instead of a stable order. This could cause unstable
  hashes and `--dot`/`--json` output.
- Fixed an issue where a task with `runDepsInParallel: false` would not be linked to all of its
  dependencies when a serial ordering edge was skipped to avoid a cycle, allowing the task to run
  before a dependency had finished.
- Fixed an issue where moon would abort on startup with "Failed to load Git submodules" in
  repositories without a `.gitmodules` file, when the git object database was incomplete or
  unreachable (e.g. partial clones, or `--reference` clones whose alternates are inaccessible).
  Submodule detection is now skipped entirely when no `.gitmodules` file exists.
- Fixed an issue where the synchronous affected tracker (`experiments.asyncAffectedTracking`
  disabled) would silently skip transitive dependent tasks when running with `--downstream` and
  `--include-relations`, and could even schedule fewer tasks when the change set grew, as affected
  marks were accumulated lazily in target iteration order. Affected status is now tracked up front,
  mirroring the asynchronous tracker.
- Fixed an issue on Windows where path variables (`$workspaceRoot`, `$workingDir`, `$projectRoot`)
  expanded using the Windows path format (`C:\path`) based on the shell moon was executed from,
  instead of the shell the task runs in. When the `windowsShell` task option is `bash`, they now
  expand using the Unix path format (`/c/path`) that bash expects.
- Fixed an issue where `--downstream deep` would also expand the dependents of upstream
  dependencies, running tasks that are not dependents of the requested targets (with a deep enough
  graph, the entire connected component). Downstream expansion now only flows from the requested
  targets through their dependent chains, matching how `--downstream direct` already behaved.
- Fixed an issue where a failed proto installation would not abort the pipeline nor surface its
  error. Dependent toolchain actions would run in the broken environment and fail with misleading
  errors (like a missing `proto-shim` binary) that masked the root cause. Setup proto and setup
  environment failures now abort the pipeline immediately, and when multiple actions fail, the first
  failure is reported instead of the last.

#### ⚙️ Internal

- Renamed the `TaskMergeStrategy` type to `MergeStrategy` in `@moonrepo/types`, as it's no longer
  exclusive to tasks.
- Updated proto to [v0.60.2](https://github.com/moonrepo/proto/releases/tag/v0.60.1) from 0.58.2.
- Updated Rust to v1.97.0.
- Updated dependencies.

## 2.4.6

#### 🚀 Updates

- Updated `MOON_BASE` and `MOON_HEAD` to no longer require also passing `--affected`.

#### 🐞 Fixes

- Fixed an issue in GitLab CI where the wrong `HEAD` would be used for merge request pipelines.

## 2.4.5

#### 🐞 Fixes

- Fixed an issue where HTTP remote cache would deserialize manifests into the wrong shape, resulting
  in failed caching.
- Fixed an issue where dependency deduping would run on fresh/initial installs.

## 2.4.4

#### 🐞 Fixes

- Fixed remote caching against backends that validate the Bazel RE contract (like Depot), where
  every upload was rejected with "client should not populate stdout_raw during upload" or "action
  digest not found in CAS", leaving the cache permanently empty.
- Fixed cache hits replaying no task output when a remote server returns a stdout/stderr digest
  without also inlining the raw bytes.
- Fixed an issue where gRPC remote cache uploads would fail with "Failed to store blob" when the
  server returned a `RESOURCE_EXHAUSTED` error, because a blob was too large. We now set the max
  size to 4MB (the gRPC limit).
- Fixed an issue where HTTP remote cache was not respecting the
  `unstable_remote.cache.localReadOnly` setting.

## 2.4.3

#### 🚀 Updates

- Added [Renovate](https://www.mend.io/renovate/) support. View the official guide for more
  information.
- Updated BitBucket codeowners to use the
  [new syntax & file location](https://support.atlassian.com/bitbucket-cloud/docs/set-up-and-use-code-owners/).
  If you are using the old syntax, you can use `bitbucket-legacy` instead.

#### 🐞 Fixes

- Fixed an issue where `runDepsInParallel: false` would only serialize direct dependencies, allowing
  a dependency's own dependencies (grandchildren) to run in parallel with earlier serial
  dependencies. The entire dependency subtree is now ordered.
- Fixed `moon ci` failing in certain CI provider pull request builds, where the base branch is
  provided as a fully-qualified `refs/heads/<branch>` ref that couldn't be resolved in a detached
  `HEAD` checkout.
- Fixed task binaries failing with "command not found" in CI providers like CircleCI, where an
  `export PATH=...` in the `$BASH_ENV` file would overwrite the `PATH` that moon injects for tasks.
  `BASH_ENV` is no longer passed to `bash` wrapped child processes, unless explicitly set with the
  task `env` option.
- Fixed an issue where task `outputStyle` was being applied to the primary target. It will only
  apply to transitive targets.
- Fixed an issue where captured task output containing non-UTF-8 bytes (for example, Windows
  codepage output from Python) was discarded entirely, resulting in empty `stdout.log`/`stderr.log`
  state files, cache hits replaying no output, and missing output in run reports. Invalid bytes are
  now replaced with `�` instead.
- Fixed an issue where a task's dependents would not run when requested with a downstream scope
  (`moon ci`, `--dependents`, `--downstream`), if the task was first added to the action graph as a
  dependency of another target. For example, `moon run app:build lib:build --dependents` would skip
  the dependents of `lib:build` when `app:build` depends on it.
- Fixed tasks that emit read-only outputs (e.g. `0444` files) failing on every cache hit with a
  "Permission denied" error when the `casOutputsCache` experiment is enabled. Caches that already
  contain read-only objects are healed automatically.
- Fixed an issue where `moon query changed-files` would include uncommitted changes from the local
  index (`git status`) even when an explicit `--head` revision was provided, causing false positives
  when comparing 2 revisions. This also applies to affected detection with an explicit head, e.g.
  the `MOON_HEAD` environment variable or `--affected base:head`. Additionally, `MOON_BASE` and
  `MOON_HEAD` environment variables that are set but empty are now ignored.
- Fixed an issue where synced VCS hooks were always written to `.moon/hooks`, even when the
  workspace configuration lived in `.config/moon`. Hooks are now placed alongside the config, in
  `.config/moon/hooks`.
- Fixed an issue where a failing task would always exit moon with code `1`, instead of propagating
  the task's actual exit code.

## 2.4.2

#### 🚀 Updates

- Reworked the workspace graph caching to avoid plugin calls on cache hits, which can improve
  performance in large workspaces.

#### 🧰 Toolchains

- **Go**
  - Fixed `go list -deps` running on non-Go projects.

## 2.4.1

#### 🐞 Fixes

- Fixed an issue where the daemon wouldn't start if the cache directory did not exist.
- Fixed some error messages being swallowed in the logs.

## 2.4.0

#### 🚀 Updates

- **CLI**
  - Added a `--update-constraint` option to `moon upgrade` that will update the workspace config
    version constraint to the latest version.
  - Updated `--log` level handling. `debug` should be used for the most part, as it includes most
    debug information. `trace` now includes a ton of information, which may be too spammy for normal
    debugging (is meant for agents and deep diagnostics).
- **CAS**
  - Further improvements to the content-addressable storage (CAS) cache, including better error
    handling and performance improvements.
  - Added a new storage API for local/remote cache interoperability. This will unlock many
    improvements in the future, including better cache hit rates and more efficient storage.
  - When copying files to/from the CAS, we now use OS reflink's when available, which can improve
    performance and reduce disk space usage.
  - When the local/remote cache is missing a blob, we'll attempt to retrieve it from the other
    cache, which can improve cache hit rates in some scenarios.
  - When a remote cache hit, we'll now warm the local cache with the hydrated manifest and its
    blobs, so the next run resolves locally instead of round-tripping to the remote.
- **Daemon**
  - Server log files will now rotate up to 7 times. Older log files will be automatically deleted.
  - Webhook delivery and task output archiving are now acknowledged immediately and run in the
    background on the daemon, so a client exiting or hitting a deadline no longer cancels the work
    mid-flight.
  - The daemon now takes exclusive ownership of its workspace through an advisory file lock held for
    its entire lifetime, replacing PID-liveness checks that could be fooled by zombie processes,
    reused PIDs, or processes owned by another user. A crashed daemon releases the lock
    automatically, so a stale socket or state file can no longer block or misdirect the next start.
  - Whether the daemon is running is now determined by connecting to it rather than probing a PID,
    and its metadata is recorded in a `daemon.json` state file (replacing `moond.pid`).
  - Connecting to the daemon and starting it are now a single operation, so a command that needs the
    daemon will start one itself if the background pre-warm hasn't yet, instead of silently running
    without it. Concurrent starts still coordinate so only one daemon is spawned.
  - When connecting, the client now checks the running daemon's moon and protocol version against
    its own and, on a mismatch, restarts it — so a daemon left over from before a `moon upgrade` is
    replaced instead of serving the old binary indefinitely.
  - The daemon now retires itself after a long idle period (no requests), and exits immediately if
    its workspace is deleted, so an abandoned workspace no longer leaves a daemon running forever.
- **Processes**
  - Improved our "stream and capture output" child process handling to operate on bytes instead of
    lines, which should resolve some edge cases with output not being written to the console, or
    being written out of order.
- **Remote cache**
  - Added compression support for streamed read/writes of blobs (large files).
  - Added extensive testing to account for edge cases.
  - When the server doesn't support the configured compression, it will now default to "identity"
    (uncompressed) instead of disabling the cache entirely.
- **Tasks**
  - Added a `checks` setting to tasks that allows you to define shell scripts that execute before
    the task runs, and depending on their type, different outcomes can be achieved. The following
    types are supported:
    - `fingerprint` - if the check fails, the task will fail and not run, otherwise the process
      output will be included in the task hash.
    - `requirement` — if the check fails, the task will fail and not run.
    - `condition` - if all conditions pass, the task will be skipped, otherwise it will run as
      normal.
  - Added a `mergeChecks` option to tasks to control the merge behavior of checks when extending
    tasks.
  - Added a top-level `taskOptions` setting to `moon.*` that allows you to configure default task
    options for all tasks within the current project, which can be overridden per task.
- **Toolchains**
  - Added caching around executable location lookups to improve performance. Previously, these were
    running over and over again for each task.
- **VCS**
  - Hardened all executed Git commands: revisions are validated against argument injection,
    credential prompts now fail immediately instead of hanging, and the fsmonitor daemon is now
    disabled to avoid it blocking process pipes.
  - Reworked merge base resolution to be more accurate and performant. The most recent divergence
    point is now preferred when local and remote branches are out of sync, and a warning is now
    logged when a merge base could not be resolved, as diffs may be inaccurate without one.
  - Reworked how renames are handled. When diffing between revisions, the old path is now reported
    as "deleted" and the new path as "added", instead of both being "modified". For statuses, the
    old path is now reported as "deleted", instead of being omitted entirely. Additionally, type
    changes and unmerged files are now reported, instead of being omitted.

#### 🧰 Toolchains

- **Python**
  - Added Poetry package manager support.
    - Can be enabled with `unstable_python.packageManager: 'poetry'` in `.moon/toolchains.*`.
    - Can be configured with `unstable_poetry.*` settings in `.moon/toolchains.*`.
    - Supports tiers 1-3.
- **Ruby**
  - Added unstable Ruby toolchain support!
    - Can be configured with `unstable_ruby.*` settings in `.moon/toolchains.*`.
    - Supports tiers 1-3. Tier 3 requires building from source (which may not be desirable).
    - Will use Bundler as the package manager.

#### 🐞 Fixes

- **CLI**
  - Fixed an issue where moon would silently exit with code 141 (SIGPIPE) when a child process
    exited before consuming its stdin. Broken pipes are now handled explicitly instead of resetting
    the SIGPIPE disposition, while piping moon's output to a consumer that closes early still exits
    quietly with the conventional code.
- **Daemon**
  - Fixed an issue where every daemon RPC was capped by a 1 second client-side timeout, causing slow
    procedures (webhook delivery, cache cleaning) to be cancelled even though the daemon was
    healthy. Connection establishment is now bounded separately, and each procedure has an
    appropriate deadline that is also enforced by the server.
  - Fixed an issue where connecting to the daemon while it was still starting up — or being started
    by another process — would fail immediately with "connection refused", and the run would
    continue without the daemon. Connection attempts are now retried with a bounded backoff.
  - Fixed an issue on Windows where the daemon briefly had no listening pipe instance between client
    connections, causing sporadic connection failures, and where busy pipe instances were not
    retried.
- **VCS**
  - Fixed an issue where an explicit head revision was ignored when diffing between revisions, and
    the current working tree was compared against instead.
  - Fixed an issue where diffing against the previous revision would fail in repositories with a
    single commit.
  - Fixed an issue where file names with spaces or special characters were excluded from file tree
    results.
  - Fixed an issue where Git submodules added between 2 revisions were not included when diffing.
  - Fixed an issue where Git hooks could not be set up from the primary working tree when other
    worktrees exist.
  - Fixed an issue where moon would take over a hooks directory managed by another tool (husky,
    lefthook, etc) when `core.hooksPath` was already configured, overwriting its hook files, and
    deleting the entire directory when hooks were disabled.
  - Fixed an issue where Windows hook wrappers would not forward arguments containing spaces
    correctly, and would arbitrarily cap forwarding at 5 arguments.
  - Fixed an issue where PowerShell hooks would mangle user variables that start with `$ARG`, like
    `$ARGS`.

#### ⚙️ Internal

- Updated proto to [v0.58.2](https://github.com/moonrepo/proto/releases/tag/v0.58.0) from 0.57.4.
- Updated dependencies.

## 2.3.5

#### 🐞 Fixes

- Fixed an issue where Git hooks would not work correctly in submodules.
- Fixed an issue where `moon docker` commands may generate non-deterministic output, resulting in
  invalid Docker layer caching.

#### 🧰 Toolchains

- **Go**
  - Fixed `go list -deps` relationship inference not detecting sibling workspace modules imported
    via subpackages (e.g. `example.com/org/a/pkg`).
- **JavaScript**
  - Added Deno v2.9 support.

## 2.3.4

#### 🐞 Fixes

- Fixed an issue where projects with the same name/ID as their underlying toolchain package would
  cause issues when pruning within Docker.
- Fixed an issue where remote caching wasn't being updated unless the `casOutputsCache` experiment
  was enabled.

#### 🧰 Toolchains

- **Python**
  - Updated `uv sync` to use `--no-dev` when installing production only dependencies.
- **Rust**
  - Updated `cargo-binstall` installation to use `--locked`.

## 2.3.3

#### 🛡️ Security

- Fixed a security issue where task outputs being hydrated from the remote cache can overwrite files
  outside the output list, if the manifest in the remote cache has been compromised.

#### 🧰 Toolchains

- **Go**
  - Fixed a `go.mod` parsing regression that failed to parse `tool ()`.

## 2.3.2

#### 🚀 Updates

- Added panic handling to the daemon server, to capture and log unexpected panics.
- Updated the pipeline to continue if the daemon client cannot connect, instead of failing the whole
  pipeline.

#### 🐞 Fixes

- Potential fix for the daemon client connection refused error. If this problem persists,
  temporarily disable the daemon and report an issue.
- Fixed an issue with `project:^` inputs where resolved files would be excluded when project sources
  overlap.

#### 🧰 Toolchains

- **Go**
  - Added an `inferRelationshipsPackages` setting to customize the package patterns passed to
    `go list --deps`.
  - Updated `go list --deps` relationship inference to scan all packages (`./...`) by default, so
    dependencies imported only from subdirectories (`internal/`, `pkg/`, ...) are now inferred.

## 2.3.1

#### 🚀 Updates

- Added in-memory caching to certain toolchain operations, primarily around locating executables.
- Improved daemon startup performance by loading the workspace graph in the background after the
  server is ready.
- Updated plugin distribution to use ghcr.io instead of raw URLs, which should improve reliability
  and performance of plugin downloads.

#### 🐞 Fixes

- Reworked the daemon connect/ready logic to possibly fix some Windows connection issues.
- Fixed an issue where the task dependency `cacheStrategy` inferrence was not working correctly
  based on what experiments are enabled.
- Fixed an issue where locks created at `.moon/cache/locks` would not be cleaned up.

#### ⚙️ Internal

- Updated proto to [v0.57.4](https://github.com/moonrepo/proto/releases/tag/v0.57.4) from 0.57.3.

## 2.3.0

#### 🚀 Updates

- **Cache**
  - Added a new experiment that stores task outputs in a local content-addressable storage (CAS)
    cache, sharing the same format used by the remote cache. Enables deduplicated storage across
    tasks and a unified cache shape locally and remotely.
    - Enable with the `experiments.casOutputsCache` setting in `.moon/workspace.*`.
  - Added a new top-level `cache` setting in `.moon/workspace.*` for tuning the content-addressable
    storage (CAS) cache.
- **Daemon**
  - When `pipeline.autoCleanCache` is enabled (by default), the auto-clean will now run in the
    daemon, instead of at the tail-end of the main process.
  - When utilizing webhooks, the requests will now be made from the daemon, instead of the main
    process.
- **Git**
  - Added SHA256 support for commit hashes. This is in preparation for Git's transition to SHA256 as
    the default hash algorithm.
- **Hash**
  - Added a new experiment that replaces the VCS/Git based file hashing mechanism with a custom
    native implementation that runs within our task pool. This can improve performance by 10-50%.
    - Enable with the `experiments.nativeFileHashing` setting in `.moon/workspace.*`.
- **MCP**
  - Added `get_template` and `get_templates` tools so AI coding assistants can discover templates
    and inspect their variable schemas before calling `generate`.
- **Tasks**
  - Added tags support to tasks through new `tags` and `options.mergeTags` settings.
    - Added `taskTag` field support to MQL.
    - Added `--tags` option support to `moon query tasks`.
    - Updated targets to support the `#` tag syntax in the task scope, allowing you to reference
      tasks by their tags. For example: `app:#quality`.
  - Added a `cacheStrategy` field to task dependencies that controls how a dependency's changes
    invalidate the current task's cache. Supports `hash`, `ignored`, and `outputs` — the latter
    mixes in the dependency's output files instead of its hash, so build tasks are only invalidated
    when upstream outputs change, not when upstream inputs change.
    - **Behavior change:** when `cacheStrategy` is omitted, the default is now `hash` if the
      dependency declares outputs and `ignored` if it doesn't, instead of always `hash`. Tasks that
      depend on output-less tasks (e.g. lint, test) will see fewer cache invalidations. Set
      `cacheStrategy: 'hash'` explicitly to restore the previous behavior for a given dependency.
- **Performance**
  - Reduced task target memory footprint by 50-100%.

#### 🧰 Toolchains

- **JavaScript**
  - Added support for [Deno v2.8](https://deno.com/blog/v2.8).
    - Will use `deno ci` for installs in CI when `deno.lock` exists and the configured Deno version
      is >= v2.8.
    - Will pass `--prod` to `deno install` for production installs when the configured Deno version
      is >= v2.8.
    - Will resolve `catalog:` references in `package.json` files using catalogs declared in a root
      `deno.json`.
- **Python**
  - Added unstable support for `uv pip`.
    - Can be configured using `unstable_python.packageManager: 'uv-pip'` in `.moon/toolchains.*`.
    - Will inherit install arguments from `unstable_pip.installArgs`.
    - Will inherit sync arguments from `unstable_uv.syncArgs`.
    - Will inherit venv arguments from `unstable_uv.venvArgs`.

#### 🐞 Fixes

- Fixed a glob regression where unbounded walks could be up to 10x slower.

#### ⚙️ Internal

- Updated proto to [v0.57.3](https://github.com/moonrepo/proto/releases/tag/v0.57.0) from 0.56.4.
- Updated Rust to v1.96.0.
- Updated dependencies.

## 2.2.6

#### 🐞 Fixes

- Fixed an issue where the `InstallDependencies` action would scan manifests within the vendor
  directory, which could cause issues with some package managers.

#### 🧰 Toolchains

- **Go**
  - Added support for Go v1.24 `ignore` in `go.mod` and `go.work`.

## 2.2.5

#### 🐞 Fixes

- Fixed an issue where dot folders would be ignored during globs. The `.git` folder is still always
  ignored.
- Fixed an issue where nested `node_modules` folders would be ignored during globs. The
  `node_modules` folder at the glob target root is still always ignored.
- Fixed an issue where toolchain specific fields, like `versionFromPrototools`, were missing from
  the generated JSON schemas.
- Fixed an issue where commands executed during toolchain actions (like setup environment) may
  trigger a file system deadlock.

#### 🧰 Toolchains

- **Python**
  - Updated venv commands to be skipped during environment setup if the directory already exists.
    Configure `--clear` to force re-initializing.

## 2.2.4

#### 🐞 Fixes

- Fixed an issue where proto's `auto-clean` would remove tools installed by moon as they weren't
  marked as used.
- Fixed a regression where moon would fail with `Failed to execute git and capture output` when
  `.gitmodules` referenced a submodule that hadn't been checked out (e.g. `update = none`).
  Uninitialized submodules are now skipped, matching the v1 behavior.
- Fixed an issue where toolchain dependency installation would be skipped even when the vendor
  directory does not exist.
- Fixed an issue where failing actions would not re-run again because their hash would be persisted,
  even on failure.
- Fixed an issue where `WouldBlock` errors would trigger when attempting to flush buffered output to
  the console.
- Fixed an issue where `--upstream=none` would error for missing dependencies.

#### 🧰 Toolchains

- **Python**
  - Fixed an issue where the wrong arguments were passed to `uv sync` depending on whether proto is
    managing the Python version.
  - Fixed an issue where venv paths were not available to commands run through the toolchain, like
    `uv sync`.

#### ⚙️ Internal

- Updated dependencies.

## 2.2.3

#### 🐞 Fixes

- Fixed a potential deadlock in the action pipeline when running many sync heavy operations.

## 2.2.2

#### 🚀 Updates

- Updated the VS Code extension to point to the v2 JSON schemas. If you are still using moon v1,
  you'll need to pin to an older VS Code extension version until you upgrade to moon v2.

#### 🐞 Fixes

- Fixed a regression in plugin loading that reduced performance of graph operations.
- Fixed an issue where the `unpack` extension would trigger a missing plugin locator error.

#### 🧰 Toolchains

- **Python**
  - Fixed the Python toolchain depending on pip/uv, when it should be reversed.

#### ⚙️ Internal

- Updated proto to [v0.56.4](https://github.com/moonrepo/proto/releases/tag/v0.56.4) from 0.56.3.
- Updated dependencies.

## 2.2.1

#### 🚀 Updates

- Added request retry support (via proto), that will retry up to 3 times with exponential backoff
  for transient errors (network issues, rate limits, etc).
- Improved async affected tracking by another 5-10%.
- Updated PowerShell commands to use `-EncodedCommand` instead of `-Command` to avoid
  quoting/escaping issues. Let us know if you run into any issues with this change.

#### 🐞 Fixes

- Fixed `--summary` not being respected in `moon ci`.
- Fixed issues with graph visualizer commands failing with a JavaScript error after the v2.2 graph
  changes.
- Fixed an issue where checking the remote cache for an entry _before the task execution_ could
  cause the task to fail if the remote cache check errored. We now treat remote cache errors as
  cache misses, and allow the task to execute.
- Fixed an issue where filtered graphs would point to the wrong data because indexes changed.

#### 🧰 Toolchains

- **JavaScript**
  - Fixed `pnpm-lock.yaml` parsing for pnpm v10's multi-document lockfiles, which are written when
    `managePackageManagerVersions` is enabled (the default).
- **TypeScript**
  - Updated project references to start with `./` in preparation for the removal of `baseUrl` in
    TypeScript v7.

#### ⚙️ Internal

- Updated proto to [v0.56.3](https://github.com/moonrepo/proto/releases/tag/v0.56.3) from 0.56.1.
- Updated Rust to v1.95.0.
- Updated dependencies.

## 2.2.0

#### 💥 Breaking

- The `--json` output for `moon action-graph`, `moon project-graph`, and `moon task-graph` commands
  has changed. The `graph` nodes are now integers instead of objects, and the node data is instead
  stored in a separate `data` object.

#### 🚀 Updates

- Temporarily brought back `x86_64-apple-darwin` (Apple Intel) as a supported operating system.
- **Affected**
  - Added an experimental asynchronous version of the affected tracker, that is 100-150% faster.
    - Enable with the `experiments.asyncAffectedTracking` setting in `.moon/workspace.*`.
- **Config**
  - Added `MOON_PIPELINE_AUTO_CLEAN_CACHE` environment variable support for the
    `pipeline.autoCleanCache` setting.
  - Added `MOON_PIPELINE_CACHE_LIFETIME` environment variable support for the
    `pipeline.cacheLifetime` setting.
  - Added `MOON_PIPELINE_KILL_PROCESS_THRESHOLD` environment variable support for the
    `pipeline.killProcessThreshold` setting.
- 🆕 **Daemon**
  - Added an unstable daemon that will run in the background and process heavy operations. To start,
    it runs a file watcher on the workspace and invalidates caches.
  - Added a `moon daemon` command with `start`, `stop`, and more subcommands to manage the daemon.
  - Added an `unstable_daemon` setting to `.moon/workspace.*`.
- **Graphs**
  - Improved performance of `taskToolchains` and `taskType` fields when querying the project graph.
  - Greatly reduced memory footprint of the action, project, and task graphs. Nodes in the graph are
    now integers instead of objects.
- **Plugin registry**
  - Improved performance and memory consumption when loading plugins.
- **Task runner**
  - Improved performance of task output archiving, by no longer blocking the main thread pool.
- **Toolchains**
  - Updated the system toolchain to be built-in instead of an external WASM plugin that needs to be
    downloaded.
- 🆕 **Workspace**
  - Added an experimental asynchronous version of the project and task graph builders, that utilizes
    a background thread pool per project to build the graph. This can improve performance by
    100-170% in large workspaces.
    - Enable with the `experiments.asyncGraphBuilding` setting in `.moon/workspace.*`.
    - Unlike the sync version, the async version does not support cycles, and will not cut edges
      automatically to avoid cycles.

#### 🐞 Fixes

- Fixed an issue with VCS hooks generation that could leave around stale hooks.
- Fixed an issue where toolchains not managed by proto directly (like Rust) would consistently
  re-install itself.
- Fixed an issue where OS based tasks would error while executing if they defined `outputs`, and
  you're on a different OS.
- Fixed an issue where proto would be installed even when toolchains were disabled with
  `MOON_TOOLCHAIN_FORCE_GLOBALS`.

#### ⚙️ Internal

- Updated proto to [v0.56.1](https://github.com/moonrepo/proto/releases/tag/v0.56.0) from 0.55.4.
- Updated dependencies.

## 2.1.4

#### 🚀 Updates

- Added `moon toolchain download` and `moon extension download` commands that will download all
  configured toolchain/extension plugins. This allows you to prime the download cache.

#### 🐞 Fixes

- Fixed an "unrecognized subcommand moon" error that can occur when global and local moon binaries
  exist.
- Fixed an EPIPE error in streaming child processes.
- Fixed trailing `--` in task commands being stripped.
- Potential fix for graph visualizer commands failing with a JavaScript error.

#### 🧰 Toolchains

- **Go**
  - Updated `go list` to not require `go.mod` file to run.

## 2.1.3

#### 🧰 Toolchains

- **Go**
  - Fixed an issue where `go list` was not running in the project root.
  - Fixed an issue where `go list` would add a project dependency to itself.
- **JavaScript**
  - Will now remove `node_modules` during Docker prune, as some package managers don't do this
    automatically.
  - Removed `*.config.*` files from the Docker scaffold process.
- **npm/pnpm/yarn**
  - Updated to always include the "shared globals" directory.
- **Python**
  - Fixed install/venv args being passed incorrectly in some situations.

## 2.1.2

#### 🚀 Updates

- Updated the affected tracker to mark project/tasks as affected on-demand, instead of everything up
  front. This allows us to short-circuit early, improving performance for very large repos.
- Updated many commands and call sites to load projects/tasks without expansion, slightly improving
  performance and memory usage.

#### 🧰 Toolchains

- **Go**
  - Added `inferRelationships` and `inferRelationshipsFromTests` settings to control
    `go list --deps` usage.
- **JavaScript**
  - Updated `deno.lock` and `yarn.lock` parsing dependencies.
- **Python**
  - Fixed an issue where install commands didn't have access to venv bins.
  - Fixed an issue where project dependencies were not being inferred correctly when the dependency
    contains extras metadata.
- **Rust**
  - Updated `Cargo.lock` parsing dependencies.
- **TypeScript**
  - Added TypeScript v6 support.

#### ⚙️ Internal

- Updated dependencies.

## 2.1.1

#### 🐞 Fixes

- Fixed an issue with remote caching where the batching max size and limit were not being applied
  correctly.
- Fixed an issue where exclude/rename for task inheritance applied to tasks other than those in the
  current project.
- Fixed an issue where toolchains that loaded project/workspace toolchain configuration would not be
  merged correctly.
- Fixed an issue where task console output may appear out of order.
- Fixed an issue with Git file hashing by temporarily re-enabling Git locks.

## 2.1.0

#### 🚀 Updates

- **Environment**
  - Improved our local and remote detection logic. We now also check for common remote devboxes
    (GitHub Codespaces, Gitpod, etc) in addition to CI environments.
- **Projects**
  - Updated duplicate aliases to no longer be a hard error, and instead will apply to the first
    encountered project. Duplicates are possible when multiple toolchains all use the same package
    name (Go, Rust, Node, etc).
- **Tasks**
  - Added 3 new settings to the `affectedFiles` option when using the object syntax:
    - `filter` - A list of glob patterns to filter the affected files list before passing to the
      task.
    - `ignoreProjectBoundary` - When matching affected files, ignore the project boundary and
      include workspace relative files. Otherwise, only files within the project are matched.
    - `passDotWhenNoResults` - When there are no affected files after matching and filtering, use
      `.` instead of an empty value.
  - Added a new option, `runInSyncPhase`, that will run the task during `moon sync` commands.
- **Toolchains**
  - Added `inheritAliases` (default `true`) setting for each toolchain. Can toggle whether to
    inherit aliases for projects while extending the project graph.
  - Added `installDependencies` (default `true`) setting for each toolchain. Can toggle whether to
    install dependencies (via the `InstallDependencies` action) when running a task.

#### 🧰 Toolchains

- **Go**
  - Will now run `go list --deps` to determine project relationships while extending the project
    graph.
- **Python**
  - Normalized package/dependency names to PEP 503 during graph extending.
  - Fixed an issue where package manager toolchain settings were not being inherited correctly.
- **TypeScript**
  - Added a `pruneProjectReferences` setting that prunes non-moon managed project references when
    syncing.

#### 🐞 Fixes

- Fixed invalid JSON schema in MCP `generate` tool.
- Fixed `$projectTitle` and `$projectAliases` tokens not being substituted.
- Fixed an issue where `bash` may not be available (falls back to `sh`).
- Fixed an issue where a task `command` could not end with `--`.
- Fixed some issues where `.config/moon` was not respected.
- Potential fix for tail-end console output not being written.

#### ⚙️ Internal

- Updated dependencies.

## 2.0.4

#### 🧰 Toolchains

- **JavaScript**
  - Added support for `*` versions when determining project relationships.
  - Reworked `pnpm dedupe` and `yarn dedupe` detection logic.
- **Python**
  - Will now read `pyproject.toml` dependencies to determine project relationships.

#### ⚙️ Internal

- Updated proto to [v0.55.4](https://github.com/moonrepo/proto/releases/tag/v0.55.4) from 0.55.2.
- Updated Rust to v1.94.0.
- Updated dependencies.

## 2.0.3

This is a re-release as the v2.0.0 release workflow failed.

## 2.0.2

#### 🚀 Updates

- Temporarily disabled shallow checkouts triggering a hard error in CI until we can implement a
  better solution. This means that if you have a shallow checkout, you may see incorrect affected
  results, or Git commands may fail.
- Added more logs to `moon docker prune` to help debug edge cases.
- Added `MOON_INCLUDE_RELATIONS` environment variable support for the `--include-relations` CLI
  option.
- Added `.env` and `.env.*` as defaults to the `hasher.ignoreMissingPatterns` setting.

#### 🐞 Fixes

- Fixed an issue where the graph visualizers would not render correctly in the VS Code extension.
- Fixed an issue where a task with `shell: false` would be force enabled when a glob/env was
  detected. We now respect the configured value.
- Fixed an issue where "run" type based tasks would not run in CI.

## 2.0.1

#### 🚀 Updates

- Updated `moon upgrade` to upgrade via proto if we detect that moon is managed by proto. This will
  run `proto install moon latest`.

#### 🐞 Fixes

- Fixed some WASM serialization errors.
- Fixed the `moon upgrade` command not handling the new v2 distribution format correctly. If you are
  on moon v2.0.0, the upgrade command will still be broken until you upgrade to this patch.

## 2.0.0

#### 💥 Breaking

View the [migration guide](https://moonrepo.dev/docs/migrate/2.0) for a full list of breaking
changes and how to easily migrate!

- Renamed "touched files" to "changed files".

- **CLI**
  - Removed canary and nightly releases.
  - Removed commands: `moon node`, `moon migrate from-package-json`, `moon query hash`,
    `moon query hash-diff`
  - Renamed all options and flags to kebab-case instead of camelCase.
  - Reworked many commands and their arguments. Refer to the migration guide for details.
  - Reworked console output handling. Updated `--summary` with different levels.
  - Reworked release distribution to use archives instead of direct executables.
- **Configuration**
  - Renamed, removed, or changed _many_ settings. Refer to the migration guide for details.
  - Renamed `.moon/toolchain.yml` to `.moon/toolchains.yml` (plural).
- **MCP**
  - Updated protocol version to 2025-11-25.
  - Updated `get_projects` and `get_tasks` to return fragments, to reduce the payload size.
- **Projects**
  - Reworked how the `language` is detected.
  - Flattened `project` metadata structure.
- **Tasks**
  - Task inheritance now deep merges instead of shallow merges when dealing with extends and
    multi-global.
  - Task `command` and `args` only support simple commands now. Use `script` for compound commands
    (pipes, redirects, multiple commands, etc).
  - Removed "watcher" task `preset`.
  - Reworked env var merge order, substitution, and more. Refer to the migration guide for details.
  - Reworked `.env` handling.
    - Moved loading to occur before task execution, instead of creation.
    - Can _no longer_ reference task `env` vars for substitution.
- **Toolchain**
  - Removed the old platform system, and replaced it with the new WASM plugin system.
    - All old "stable" toolchains have been replaced with the new "unstable" toolchains.
- **VCS**
  - Reworked the hooks layer for better interoperability.
- **WASM API**
  - Removed the `/cwd` virtual path.
  - Renamed `ProjectFragment.alias` to `ProjectFragment.aliases` and changed its type from
    `Option<String>` to `Vec<String>`.
  - Removed `RegisterExtensionOutput.config_schema` field. Use the new `define_extension_config`
    plugin function instead.

#### 🚀 Updates

View the [announcement blog post](https://moonrepo.dev/blog/moon-v2.0) for all updates, new
features, improvements, and much more!

- **Action pipeline**
  - Will now always generate a hash for a task, even if caching is disabled.
  - Applies "transitive reduction" to the graph, removing unnecessary edges for better performance.
  - Improved console output, logging, and error handling.
  - Improved parallelism when running tasks.
    - Now resolves and expands targets _before_ partitioning.
    - Now partitions _after_ filtering based on affected state.
- **CLI**
  - New commands: `moon exec`, `moon extension`, `moon hash`, `moon projects`, `moon tasks`,
    `moon query affected`, `moon template`
  - Updated commands `moon check`, `moon ci`, and `moon run`:
    - Now uses `moon exec` under the hood.
    - Added levels to `--summary`.
  - Updated commands that require an identifier to prompt for it if not provided.
  - Stabilized the `moonx` binary (which uses `moon exec` under the hood).
  - Added support for `.config/moon` instead of `.moon`.
  - Added support for `...` in task targets, which is an alias for `**/*`. This is similar to how
    Bazel targets work.
  - Improved stack memory usage by pushing thread data to the heap. This resolves spurious stack
    overflow issues.
- **Configuration**
  - Added support for more formats: JSON, TOML, and HCL.
  - Improved error messages for union based settings.
  - `.moon/extensions.*`
    - New file for configuring extensions (formerly in `workspace.extensions`).
  - `.moon/tasks.*`
    - Added `inheritedBy` setting for configuration based task inheritance.
  - `.moon/workspace.*`
    - Added `projects.globFormat` setting.
    - Added `defaultProject` setting.
    - Stabilized remote caching.
  - `moon.*`
    - Added `mergeToolchains` task option.
    - Added "utility" task `preset`.
    - Added "data" `stack`.
- **Docker**
  - Better toolchain integration.
  - Added `--no-setup` and `--template` support to `moon docker file`.
  - Updated project configs to override workspace configs.
- **Extensions**
  - Added a new extension, `unpack`, for unpacking archive files.
  - Added `.moon/extensions.*` configuration file.
  - Added support for new plugin APIs: `define_extension_config`, `extend_command`,
    `extend_project_graph`, `extend_task_command`, `extend_task_script`, `sync_project`, and
    `sync_workspace`.
- **MCP**
  - Added a `generate` tool for running the code generator.
- **Projects**
  - Added a default project concept.
  - Added path based IDs instead of dir name IDs.
  - Updated projects to support multiple aliases (one from each applicable toolchain).
- **Remote cache**
  - Stabilized all settings.
  - Enabled gzip/zstd compression for HTTP requests.
- **Tasks**
  - Added deep merging support for task inheritance.
  - Updated `command` and `args` with better syntax parsing and error handling.
    - Better handling of quotes, escapes, and spaces.
    - Extracts env vars into the task.
  - Updated `env` values to support `null`, which would remove an inherited system env var.
  - Updated `envFile` option to support token/var substitution.
  - Improved `.env` handling:
    - Updated the parser to support more syntax.
    - Updated loading to occur before task execution, instead of creation.
    - Can now reference system/moon/task env vars for substitution.
- **Toolchains**
  - Stabilized the new WASM plugin system.
  - Improved how toolchains extend env vars and paths for commands and scripts.
- **Tokens**
  - Added new tokens: `$projectTitle`, `$projectAliases`, `$taskToolchains`
- **VCS**
  - Replaced the old v1 Git implementation with a new v2 implementation.
  - Improved support for worktrees, submodules, and more.
- **WASM API**
  - Added a `load_extension_config_by_id` host function.
  - Added `define_extension_config`, `initialize_extension`, and `extend_command` plugin functions.
  - Added `load_extension_config`, `parse_extension_config` and `parse_extension_config_schema`
    utility functions.
  - Added `DefineExtensionConfigOutput`, `InitializeExtensionInput`, `InitializeExtensionOutput`,
    `ExtendCommandInput`, and `ExtendCommandOutput` types.
  - Added `ExtendProjectGraphInput.extension_config`, `ExtendTaskCommandInput.extension_config`,
    `ExtendTaskScriptInput.extension_config`, `SyncProjectInput.extension_config`, and
    `SyncWorkspaceInput.extension_config` fields.
  - Added `RegisterToolchainOutput.language` field.

#### 🧩 Extensions

- **Migrate Nx**
  - Added support for the following `project.json` fields: `targets.*.continuous`
- **Migrate Turborepo**
  - Added support for the following `turbo.json` fields: `tags`, `tasks.*.env` (wildcards and
    negation)
- **Unpack**
  - Updated to use `unzip` and `tar` commands.

#### 🧰 Toolchains

- **JavaScript**
  - Added support for Yarn v4.10 catalogs.
  - Fixed an issue where implicit dependencies would sometimes not resolve.

#### 🐞 Fixes

- Fixed local executables in `@moonrepo` packages not being detected correctly.
- Fixed task job parallelism to partition _after_ tasks have been filtered based on affected state.
- Fixed an issue where env var substitution would not process in the order they were defined.
- Fixed an issue where ctrl+c wouldn't exit when a prompt was waiting for input.
- Fixed an issue where `project` based task inputs would not be reflected internally in the input
  files/globs list.
- Fixed an issue where running a task that triggers a system/moon error wouldn't output the error
  message. This also aborts the action pipeline correctly now.
- Fixed an issue where errors during project graph building would not be reported correctly.
- Fixed an issue where a negated glob in a file group would not expand properly when used as an
  argument.

#### ⚙️ Internal

- Updated proto to [v0.55.2](https://github.com/moonrepo/proto/releases/tag/v0.55.0) from 0.53.2
  (view [v0.54](https://github.com/moonrepo/proto/releases/tag/v0.54.0) changes).
- Updated wasmtime to v37.
- Updated Rust to v1.93.0.
- Updated dependencies.
