# Plugin exec commands: inherit the toolchain environment

A plan for giving the commands that WASM plugins run themselves, through the `exec_command` host
function, the same toolchain env vars and paths that tasks get. Written on 2026-12-12 against
`3.0-tc-improvements3` at `5db1a64b76`, with warpgate v0.39.0 and the plugins repo on `moon-v3` at
`0f2b2302`. Code is referenced by file and function, as line numbers drift.

Nothing here has been implemented. Claims marked **unverified** come from reading the code, and need
a test before they're relied on.

## Status

As of 2026-12-12, on `3.0-tc-improvements3`.

| Item                                                                                                 | Status   | Reasoning                                                   |
| ---------------------------------------------------------------------------------------------------- | -------- | ----------------------------------------------------------- |
| [1. warpgate: inject env and paths](#1-warpgate-inject-env-and-paths)                                | Not done | Not started. Needs a warpgate release, then a bump in moon. |
| [2. One command environment for tasks and plugins](#2-one-command-environment-for-tasks-and-plugins) | Not done | Not started. Can land on its own, as tasks see no change.   |
| [3. A slot per toolchain plugin](#3-a-slot-per-toolchain-plugin)                                     | Not done | Not started. Depends on 1 and 2.                            |
| [4. Tests](#4-tests)                                                                                 | Not done | Not started.                                                |
| [5. Changelog and docs](#5-changelog-and-docs)                                                       | Not done | Not started.                                                |
| [The go plugin warns when `go` is missing](#limits-and-open-questions)                               | Not done | Plugins repo follow-up. Not started.                        |

## Problem

The commands that a plugin _returns_ (like `install_command`, `dedupe_command`, or the commands of
`setup_environment`) already get the toolchain environment: moon runs them through
`AugmentedCommand` (`exec_plugin_command` in `crates/actions/src/plugins/commands.rs`), which calls
`inherit_from_plugins` and `inherit_proto`. The commands that a plugin _runs itself_, with the PDK's
`exec` and the `exec_command` host function, don't. There are 3 causes.

1. **No toolchain env is injected.** warpgate's `exec_command` (`warpgate/src/host.rs`) builds the
   child from moon's process env, the plugin's `input.env`, and `input.paths` prepended to `PATH`.
   moon never adds what tasks get from `AugmentedCommand::inherit_from_toolchains` and
   `inherit_proto` (`crates/process-augment/src/augmented_command.rs`):
   - `PROTO_<ID>_VERSION` for each toolchain with a version.
   - The env and paths from each toolchain's `activate_environment` (like `JAVA_HOME`).
   - Each toolchain's executable and globals directories (`get_command_paths`).
   - `PROTO_*` settings, proto's own version, store shims and bin, and moon's store bin.
2. **The executable is looked up on moon's own `PATH`.** `exec_command` resolves a bare command with
   `system_env::find_command_on_path`, which reads the process `PATH` only, and ignores
   `input.paths`. The child gets those paths, but the lookup has already failed with
   `MissingCommand`, or found a different binary. So the dotnet plugin's `DOTNET_ROOT` path (in
   `with_eval_env`) can't help find `dotnet`.
3. **Toolchain paths only exist after setup.** `ToolchainPlugin::get_command_paths` and
   `activate_environment` return nothing until `setup_toolchain` has run in this process (the
   `setup` flag, `is_setup`). Several calls below run before that, during the graph build, or in
   commands that never set toolchains up, like `moon docker prune`. Tasks have the same gate, so a
   task of a toolchain that wasn't set up in this run gets the version variables and proto's shims
   only.

A host function also can't compute the environment itself: host functions are synchronous and run in
the middle of a plugin call, while computing the environment needs async plugin calls, including
`activate_environment` on the same plugin. It would block, or call back into the busy plugin.

## Affected calls

Direct `exec` calls in the plugins repo (`moon-v3`):

| Plugin     | Command                         | Plugin function        | Runs during         |
| ---------- | ------------------------------- | ---------------------- | ------------------- |
| go         | `go list`                       | `extend_project_graph` | graph build         |
| dotnet     | `dotnet msbuild`                | `extend_project_graph` | graph build         |
| javascript | `bun bun.lockb`                 | `parse_lock`           | hashing             |
| rust       | `cargo metadata`                | `prune_docker`         | `moon docker prune` |
| ruby       | `bundle config`, `bundle clean` | `prune_docker`         | `moon docker prune` |
| rust       | `tar`, the rustup `-V` check    | `setup_environment`    | after setup         |

The `git` call in `crates/common/src/tool_versions_fallback.rs` and the unpack extension's
`exec_streamed` run system tools, and need nothing.

When the tool isn't on the shell's `PATH`, the go plugin fails the graph build outright, as
`execute_go_list` uses `exec(...)?`, and the `MissingCommand` error returns before its exit code
check (**unverified**). The bun call already catches the error and skips `bun.lockb`.

## Plan

### 1. warpgate: inject env and paths

In the proto repo.

- Add a shared slot to `HostData`: `exec_environment: Arc<RwLock<ExecEnvironment>>`, where
  `ExecEnvironment` holds `env` and ordered `paths`. It's empty by default, so proto is unaffected.
- In `exec_command`, apply it with the same precedence as tasks:
  - Env: moon's process env, then the slot's env, then the plugin's `input.env`. A plugin's `KEY`,
    `KEY?` and `KEY!` still win, like a task's `env` wins over a toolchain's variables.
  - `PATH`: `input.paths`, then the slot's paths, then the process `PATH`. Set it explicitly
    whenever either list is non-empty, as `input.paths` is today.
- Look up a bare command on that combined `PATH`, instead of `find_command_on_path`, including the
  Windows extensions (`.exe`, `.ps1`, `.cmd`, `.bat`). This fixes cause 2 by itself.
- Trace the injected env (redacted, like `input.env`) and paths.
- Release warpgate, and bump it in moon. Until then, develop against the commented-out `[patch]`
  path dependencies in the root `Cargo.toml`.

### 2. One command environment for tasks and plugins

- Move the logic of `AugmentedCommand::inherit_from_toolchains` and `inherit_proto` into
  `ToolchainRegistry`, returning an `ExecEnvironment` (env and ordered paths). Keep the current
  rules: each toolchain before the toolchains it requires, `activate_environment` paths before
  command paths, a forced global toolchain keeps its version variable but gets no paths.
  `moon_toolchain_plugin` already depends on `moon_toolchain` and `moon_env_var`, so this fits.
- `AugmentedCommand` applies the result, so tasks see no change. The process-augment tests cover
  that.

### 3. A slot per toolchain plugin

- `PluginRegistry::load_and_register` (`crates/plugin/src/registry_loader.rs`) creates the slot,
  puts it in the `HostData` that it creates, and passes it through `PluginRegistration`, so
  `ToolchainPlugin` keeps it.
- **At registration**, fill it with what's known without plugin calls: the proto and moon part, and
  the toolchain's workspace-level `PROTO_<ID>_VERSION`. With proto's shims on `PATH`, a graph-time
  `go list` then runs the configured version, if it's installed (**unverified**).
- **After `setup_toolchain` succeeds**, recompute the slots of the loaded toolchains that require
  it, and its own. This is cheap, as the locations and `activate_environment` are cached. Setups run
  in parallel, so keep an epoch counter, and don't let an older recompute overwrite a newer one.
- **Extensions** keep an empty slot, as they only run system tools.

### 4. Tests

- warpgate:
  - The slot's env is applied.
  - `input.env` overrides it, and `KEY!` removes it.
  - The `PATH` order is as above.
  - A command that only exists in `input.paths`, or only in the slot's paths, is found (a temporary
    directory with a fake executable).
- moon:
  - Registry tests for the computed environment: version variables, the order of requirements, and
    forced global toolchains.
  - The slot is refreshed after setup, with the tier 3 test plugin, which sets up a tool.
- End to end:
  - A test plugin option that `exec`s the test tool by its bare name, which fails today and should
    pass after.
  - A live check with Go installed by moon, and not on the shell's `PATH`: today the graph build
    fails or warns "Failed to infer Go relationships", and after, the package graph is inferred.

### 5. Changelog and docs

- A root CHANGELOG entry.
- The PDK docs for `exec` say that commands inherit the toolchain's environment like tasks do, and
  that the plugin's `env` and `paths` take precedence.
- The plugins repo needs no change. Its workarounds (ruby's `pin_version`, dotnet's `DOTNET_ROOT`)
  keep working, and still matter for project-level versions.

## Rejected alternatives

- **Replacing `exec_command` in moon.** moon could filter warpgate's function out of the host
  functions, and register its own. It would copy about 150 lines (virtual paths, streaming, error
  mapping) that would drift from warpgate.
- **Computing the environment inside the host function.** See the end of [Problem](#problem).
- **Passing the environment in each plugin input.** Every plugin would have to apply it to every
  `exec`, and the inputs would grow for calls that never run a command.

## Limits and open questions

- **Project-level versions.** The slot is per toolchain, so an `exec` during a project's call uses
  the workspace's version. A host function can't tell which project it's running for. Plugins that
  care can set `PROTO_<ID>_VERSION` from the merged config, like ruby's `pin_version` does.
- **Before setup** (the graph build, `moon docker prune`), plugins get the version variables and
  shims only, the same as tasks do. A tool that was never installed still fails (**unverified**:
  `PROTO_AUTO_INSTALL=false` should stop the shim from installing it).
- **The go plugin** should treat a missing `go` like a non-zero exit code, and warn instead of
  failing the graph build. That's a small follow-up in the plugins repo.
