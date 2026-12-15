# Operations

Operations represent discrete work units that were executed as part of an action. They are the
building blocks of actions and are used to perform specific synchronization or updates. They are
most commonly executed as child processes, but are sometimes self contained blocks of logic within
the action or WASM plugin itself.

An operation is represented by the `Operation` struct. On the moon/Rust side this is defined in
`crates/action/src/operation.rs`, but for WASM plugins it is defined in
`crates/pdk-api/src/context.rs` (which is then converted to the Rust definition).

All operations that occur within an action are tracked through the `Action.operations` collection.

# Actions

## Shared across all actions

- Skipping logic should be evaluated at the start of the action, but is not a requirement.
- Applicable actions must acquire a lock on the cache engine using the action's prefix (plus any
  identifiers). This ensures that concurrent actions and processes do not interfere with each
  other's cache operations.
  - The lock should be acquired after any skipping logic, but is not a hard requirement.
- When depending on another action, and that action's node will not be inserted based on certain
  conditions, the current action should instead depend on the next action in the dependency chain.
- `MOON_SKIP_*` environment variables support a comma-separated list of actions/ids/targets to skip,
  or simply a boolean value to skip all actions. Refer to the action itself for any specifics.
- An action runs once all of its dependencies have completed, whether they passed or failed, as
  dependencies only order actions. Only `RunTask` checks the outcome of its task dependencies.
- An action that errors is marked as `Failed`. A failed plugin operation with an error
  (`Operation.error`) also fails the action, even if the plugin function itself passed, while a
  failed operation without an error does not.
- When a setup action (`SetupProto`, `SetupToolchain`, `SetupEnvironment`, or `InstallDependencies`)
  fails, it's marked as `Aborted` instead, and the pipeline is aborted, as its dependents would run
  in a broken environment.
- When any other action fails, and failures are not allowed, the pipeline is aborted when bailing
  (`--on-failure bail`, the default for all commands except `moon ci`).

## Run task

The `RunTask` action is responsible for running a task's command as a child process, and caching its
outputs. The action itself delegates to the `TaskRunner` (`crates/task-runner`).

When in affected tracking mode, only affected tasks (and their dependencies) will create an action
node in the graph. Tasks that are configured not to run in CI (`options.runInCI`), and persistent
tasks that were not requested and that no other task depends on, will also not create a node.

### Functionality

- Sets `Action.allow_failure` and `Action.expect_failure` from the task's `options.onFailure`,
  before running, so that they apply even if the task errors. When limited to specific exit codes,
  `allow_failure` is set once the command has failed with one of them.
- Generates a hash of the task (its contents, toolchains, and fingerprint checks), and stores the
  hash fingerprint.
- If caching is enabled (`options.cache`, and a VCS is available):
  - Hydrates the outputs from the previous run (when the hash matches and the outputs exist), or
    from the local or remote cache, and returns early. Respects `options.cacheLifetime`.
    - Not when another task depends on this task running (cleanup and wait dependencies).
  - Otherwise executes the task, and then archives its outputs into the cache.
- When executing the task:
  - Runs the condition and requirement checks, if any.
  - Builds the command (`CommandBuilder`) and executes it (`TaskExecutor`), with any retries
    (`options.retryCount`) and timeout (`options.timeout`).
    - While holding the task's lock (a file, mutex, or semaphore), if `options.lock` is configured.
  - Persists the state of the last attempt (exit code, stdout, stderr) to the local state cache.
- Sets the task's target state in the action context, which dependents check before running.

### Result

Unlike other actions, the status is the status of the last process operation
(`OperationList::get_final_status`), like the command's execution or the outputs' hydration.

Returns `Passed` if the command passed, or the task is a no-operation.

Returns `Cached` or `CachedFromRemote` if the outputs were hydrated.

Returns `Skipped` if the task was skipped.

Returns `TimedOut` if the last attempt exceeded the timeout (`options.timeout`).

Returns `Failed` if the command failed, or the task errored, with the error bubbled up. The pipeline
continues when `options.onFailure` is `allow`, and the command failed with one of its `exitCodes`,
if defined. If the task errored before its command was ran, an aborted execution operation is
recorded instead, which aborts the pipeline.

When `options.onFailure` is `expect`, the command must fail instead: it passes if the command failed
with an exit code from 1 to 255 (but not 126 or 127, nor a signal's), and fails if the command
passed.

The action is marked as flaky (`Action.flaky`) if an attempt failed, but a later retry passed.

### Depends on

- `SyncProject` action for the task's project
- `InstallDependencies` action for each toolchain of the task
- `SyncWorkspace` action
  - Only when none of the above actions exist
- `RunTask` action for each task dependency (`deps`)
  - Required dependencies run before, cleanup dependencies run after, and wait dependencies run
    alongside (they only need to have started).
  - Ran serially when `options.runDepsInParallel` is disabled.

### Skipped by

- When a task dependency has failed or has been skipped
- When the task is configured for other operating systems (`options.os`), before it's hashed
  - Unlike other skips, the task counts as complete, so that its dependents still run
- When all condition checks pass
- When the pipeline was aborted or interrupted before the command was ran

## Install dependencies

The `InstallDependencies` action is responsible for installing a toolchain's dependencies (like
`npm install`) in a dependencies root (a workspace or package root). The action is keyed by the
toolchain and root, so all projects within the root share it.

The action node is only created when the toolchain implements the `install_dependencies` plugin
function, a dependencies root has been located, and installing is enabled with the toolchain's
`installDependencies` setting.

### Functionality

- Builds the plugin input using the toolchain's configuration, merged with the project's
  configuration (or the owner project's for a dependencies workspace).
- Reads the root's files from the layout graph (`RootFiles`), which probed them when the action
  graph was built, before any action ran: its lockfiles, and whether dependencies were installed in
  its vendor directory. A graph without a layout probes the root instead.
- Generates a fingerprint from the node, the toolchain configurations (including those of required
  toolchains), configuration files in the root, lockfiles, and the dependencies of each manifest in
  the root (only when a manifest has changed).
- Acquires a lock using the fingerprint, and skips if the fingerprint already exists (it has been
  installed before), unless it's the first install (dependencies were not installed in the vendor
  directory before the run).
- Calls the `install_dependencies` plugin function, and tracks all
  `InstallDependenciesOutput.operations`.
  - Executes the `install_command`, which streams its output, and is never cached.
  - Then executes the `dedupe_command`, but not in CI, nor on the first install.
- Stores the fingerprint once everything has passed.

### Result

Returns `Skipped` if the action was skipped, or the plugin returned no commands and no operations.

Returns `Aborted` if the action failed, which aborts the pipeline.

Otherwise returns `Passed`.

### Depends on

- `SetupEnvironment` action for the toolchain, in the same root
- `InstallDependencies` action for each toolchain dependency of the current toolchain, in the same
  root
  - If `ToolchainRequirement.install_dependencies` is BEFORE, then the toolchain is linked as a
    dependency, otherwise as a dependent if AFTER
- `SyncWorkspace` action
  - Only when none of the above actions exist

### Skipped by

- When the toolchain does not implement `install_dependencies`
- When there is no internet connection (offline)
- When the cache is write-only
- When running against affected files (not in CI), unless it's the first install
- When in CI and dependencies were installed in the vendor directory before the run
- When nothing has changed since the last install (the fingerprint exists)
- `MOON_SKIP_INSTALL_DEPS` environment variable
- `pipeline.installDependencies` workspace configuration setting

## Setup environment

The `SetupEnvironment` action is responsible for preparing a toolchain's environment in a
dependencies root, before dependencies are installed, like installing global binaries or package
manager plugins. The action is keyed by the toolchain and root.

The action node is only created when the toolchain implements the `setup_environment` plugin
function, and a dependencies root has been located.

### Functionality

- Builds the plugin input using the toolchain's configuration, merged with the project's
  configuration (or the owner project's for a dependencies workspace).
- Calls the `setup_environment` plugin function.
- Generates a fingerprint from the node, the project, the toolchain configuration, and the plugin's
  commands and operations.
- Acquires a lock using the fingerprint, and skips if the fingerprint already exists (it has been
  setup before).
- Executes all `SetupEnvironmentOutput.commands` in the root, serial commands first, then parallel
  commands. Each command acquires its own lock, and may be retried or cached.
- Tracks all `SetupEnvironmentOutput.operations`.
- Stores the fingerprint once everything has passed.

### Result

Returns `Skipped` if the action was skipped, or the plugin returned no commands and no operations.

Returns `Aborted` if the action failed, which aborts the pipeline.

Otherwise returns `Passed`.

### Depends on

- `SetupToolchain` action for the toolchain
- `SetupEnvironment` action for each toolchain dependency of the current toolchain, in the same root
  - If `ToolchainRequirement.setup_environment` is BEFORE, then the toolchain is linked as a
    dependency, otherwise as a dependent if AFTER
- `SyncWorkspace` action
  - Only when none of the above actions exist

### Skipped by

- When the toolchain does not implement `setup_environment`
- When nothing has changed since the last setup (the fingerprint exists)
- `MOON_SKIP_SETUP_ENVIRONMENT` environment variable

## Setup toolchain

The `SetupToolchain` action is responsible for installing the toolchain's associated tool (typically
a programming language or package manager) into proto's global store (`~/.proto/tools`). This only
happens when a `version` has been configured for the toolchain.

The action node is only created when the toolchain supports tier 3, and is not the `system`
toolchain.

### Functionality

- Loads the toolchain with the provided ID from the toolchain registry.
  - If the toolchain supports tier 3, and a proto `Tool` instance and configured `version` is
    available, it's installed using the `Manager::install` method.
    - The version is resolved using the `Resolver::resolve` method.
    - Then syncs the manifest.
  - If already installed, executables are re-linked with the `Linker::link` method.
- Caches the resolved version, and pre-loads the WASM plugin.
- Calls the `setup_toolchain` plugin function, regardless of whether the toolchain was installed or
  not, and tracks all `SetupToolchainOutput.operations`.

### Result

Returns `Skipped` if the action was skipped, or the toolchain was already installed.

Returns `Aborted` if the action failed, which aborts the pipeline.

Otherwise returns `Passed` if it was installed.

### Depends on

- `SetupToolchain` action for each toolchain dependency of the current toolchain
  - If `ToolchainRequirement.setup_toolchain` is BEFORE, then the toolchain is linked as a
    dependency, otherwise as a dependent if AFTER
- `SetupProto` action
  - When `version` is configured, or moon requires proto
- `SyncWorkspace` action

### Skipped by

- When no version is configured, or a global command on `PATH` is being used
- When the toolchain does not support tier 3 (proto tool plugin APIs)
- `MOON_TOOLCHAIN_FORCE_GLOBALS` environment variable
- `MOON_SKIP_SETUP_TOOLCHAIN` environment variable

## Setup proto

The `SetupProto` action is responsible for installing the configured version of proto, as proto is
required for installing tools within a toolchain.

### Functionality

- Sets `PROTO_*` environment variables into the global environment bag (`GlobalEnvBag`).
- Installs proto itself into the proto global store (`~/.proto/tools/proto`) using the `proto_core`
  crate using the configured version (`proto.version`).
  - Configured version is resolved to a fully-qualified semantic version using the
    `Resolver::resolve_version` method.
  - Installs using the `Manager::install` method.

### Result

Returns `Skipped` if the action was skipped, or proto was already installed.

Returns `Aborted` if the action failed, which aborts the pipeline.

Otherwise returns `Passed` if it was installed.

### Depends on

- `SyncWorkspace` action

### Skipped by

- When the version of proto is already installed
- When no toolchains require installing tools (no toolchain defines the `version` field)
- When there is no internet connection (offline) and proto is installed
- When we are in a test environment
- `MOON_TOOLCHAIN_FORCE_GLOBALS` environment variable

## Sync project

The `SyncProject` action is responsible for synchronizing an individual project, ensuring the
project is in a healthy state.

When in affected tracking mode, only affected projects will create an action node in the graph.

### Functionality

- Saves the project snapshot (JSON) to the local state cache. This MUST happen before any skip logic
  is applied (within the action).
- For each toolchain configured in the project (`Project.toolchains`):
  - Only enabled toolchains.
  - Calls the `sync_project` plugin function, and tracks all `SyncOutput.operations`.
  - Skips the plugin output entirely if `SyncOutput.skipped` is `true`.
- For each extension configured in the workspace:
  - Calls the `sync_project` plugin function, and tracks all `SyncOutput.operations`.
  - Skips the plugin output entirely if `SyncOutput.skipped` is `true`.

### Result

Returns `Skipped` if the action was skipped.

Returns `Failed` if the action failed.

Returns `Invalid` if any operations modified files in the workspace/project in CI, otherwise
`Passed`.

### Depends on

- `SyncWorkspace` action
- `SyncProject` action for each project dependency of the current project
  - Controlled with the `pipeline.syncProjectDependencies` workspace configuration setting
  - Links production/peer dependencies first, then development dependencies
    - Short-circuits when a cycle is detected
    - Only links when the node has been inserted/exists

### Skipped by

- `MOON_SKIP_SYNC_PROJECT` environment variable
- `pipeline.syncProjects` workspace configuration setting

## Sync workspace

The `SyncWorkspace` action is responsible for synchronizing the workspace, ensuring the repository
is in a healthy state.

### Functionality

- Syncs configuration schemas as an operation using `sync_config_schemas` function.
- Syncs CODEOWNERS as an operation using `sync_codeowners` function.
  - Only if `codeowners.sync` is enabled in workspace configuration.
- Syncs VCS hooks as an operation using `sync_vcs_hooks` function.
  - Only if `vcs.sync` is enabled in workspace configuration.
- For each toolchain configured in the workspace:
  - Calls the `sync_workspace` plugin function, and tracks all `SyncOutput.operations`.
  - Skips the plugin output entirely if `SyncOutput.skipped` is `true`.
- For each extension configured in the workspace:
  - Calls the `sync_workspace` plugin function, and tracks all `SyncOutput.operations`.
  - Skips the plugin output entirely if `SyncOutput.skipped` is `true`.

### Result

Returns `Skipped` if the action was skipped.

Returns `Failed` if the action failed.

Returns `Invalid` if any operations modified files in the workspace in CI, otherwise `Passed`.

### Depends on

Nothing. This acts like a root node.

### Skipped by

- `MOON_SKIP_SYNC_WORKSPACE` environment variable
- `pipeline.syncWorkspace` workspace configuration setting
