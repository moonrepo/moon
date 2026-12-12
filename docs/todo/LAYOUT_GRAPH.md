# Layout graph: where projects live in dependencies roots

A design for a precomputed model of the repository layout: which dependencies root each project uses
for each of its toolchains, with which version and config, and what lives in each root. Written on
2026-10-16 against `3.0-layout-graph` at `65588e19aa` (the head of `develop-3.0`), and updated on
2026-10-17 with Miles's answers (see [Resolved questions](#resolved-questions)). Line references are
as of that commit, and will drift. Updated on 2026-12-07 to match the code on
`3.0-tc-improvements2`.

Phases 0 to 5, 7a and 7b are implemented (see [Phases](#phases)). Phase 6 was superseded by root
inheritance (see [Relationship to toolchain requirements](#relationship-to-toolchain-requirements)),
and 7c and 7d were skipped. Estimates are marked as such. Claims marked **unverified** come from
reading the code, and need a test before they're relied on.

Toolchain requirements build on it: a toolchain that doesn't locate a root inherits one from the
toolchain that it names. Caching composes with [WS_GRAPH_NODE_CACHE.md](./WS_GRAPH_NODE_CACHE.md).

## Status

As of 2026-12-07, on `3.0-tc-improvements2`.

| Item                                                          | Status      | Reasoning                                                                                                                                                                                            |
| ------------------------------------------------------------- | ----------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [Phase 0: prep](#phases)                                      | Done        | moonrepo/moon#2770: `get_toolchain_spec` in `crates/toolchain/src/spec.rs`, shared by the builder, the hasher and the command env. `moon docker file` uses the enabled toolchains.                   |
| [Phase 1: model and builder](#phases)                         | Done        | moonrepo/moon#2770: `moon_layout_graph` with `place`, `place_project`, `place_all` and `place_workspace`, and `Session::build_layout_graph()`.                                                       |
| [Phase 2: action graph](#phases)                              | Done        | moonrepo/moon#2770: `builder/place.rs` places pairs between select and assemble, and install and environment nodes are keyed by `{ toolchain, root }`.                                               |
| [Phase 3: pipeline consumers](#phases)                        | Done        | moonrepo/moon#2770: the `ActionGraph` carries the layout into `JobContext.layout_graph`, and the hasher never locates. `21aafd1581` also passes it to `install_dependencies`.                        |
| [Phase 4: docker prune](#phases)                              | Done        | moonrepo/moon#2770: places only the focused projects, and passes the roots' configs. `b2ce15b5da` focuses installs by `packages`.                                                                    |
| [Phase 5: diagnostics](#phases)                               | Done        | moonrepo/moon#2770: `Outside`, `Shadowed` and `Divergent` in `LayoutGraph::diagnostics()`, shown by `moon layout-graph --info` and `--json`. Not yet in `moon toolchain info`, `moon check` or runs. |
| [Phase 6: TOOLCHAIN_REQS phases 3–4](#phases)                 | Skipped     | Superseded by root inheritance (`inherits_root_from`, `edf9381bbd`) and the `ToolchainRequirement` phases of moonrepo/moon#2800.                                                                     |
| [Phase 7a: measure](#phases)                                  | Done        | moonrepo/moon#2770: the `layout_graph_builder` bench, uncached with `WARPGATE_NO_FUNC_CACHE` (123 ms at 1000 projects).                                                                              |
| [Phase 7b: batch locate](#phases)                             | Done        | moonrepo/moon#2770: an optional `locate_dependencies_roots`, with a per-dir fallback and `MismatchedOutputs` (−37% at 1000 projects).                                                                |
| [Phase 7c: persisted locate results](#phases)                 | Skipped     | Caching is revisited in another PR (decided in moonrepo/moon#2770).                                                                                                                                  |
| [Phase 7d: daemon watching](#phases)                          | Skipped     | Same as 7c.                                                                                                                                                                                          |
| [Consumer: action graph](#consumers-after-the-change)         | Done        | Phase 2: the install slot reads placements, and the assembler never calls `locate_dependencies_root`.                                                                                                |
| [Consumer: docker prune](#consumers-after-the-change)         | Done        | Phase 4, and `packages` since `b2ce15b5da`.                                                                                                                                                          |
| [Consumer: docker scaffold](#consumers-after-the-change)      | Done        | moonrepo/moon#2800: `place_all`, and `get_detached_roots` copies the roots without an owner project by `scaffold_globs`.                                                                             |
| [Consumer: task hasher](#consumers-after-the-change)          | Done        | Phase 3: `get_dependencies_root` reads the binding's root, or the root that an `Outside` project located.                                                                                            |
| [Consumer: command env](#consumers-after-the-change)          | Partly done | `42edcaba19`: the command hooks get `dependencies_root` from the bindings or the action. `moon bin` and the `moon task` preview build no layout, so pass none.                                       |
| [Consumer: install action](#consumers-after-the-change)       | Done        | `21aafd1581`: reads its root's `files` from the layout (and probes only without one), and still walks member globs.                                                                                  |
| [Consumer: introspection](#consumers-after-the-change)        | Done        | moonrepo/moon#2770: `moon layout-graph` (`lg`) with the visualizer, `--info`, `--dot` and `--json`, and `inherited_from` since `edf9381bbd`.                                                         |
| [Follow-up: owner config for a workspace root](#follow-ups)   | Done        | moonrepo/moon#2770: `owner_project_id` on install and environment nodes, covered by the `uses_the_root_project_*` tests.                                                                             |
| [Later: batch locate](#later-fewer-calls-and-persistence)     | Done        | Phase 7b.                                                                                                                                                                                            |
| [Later: persisted layout](#later-fewer-calls-and-persistence) | Skipped     | Phase 7c, as caching is revisited in another PR.                                                                                                                                                     |
| [Later: daemon](#later-fewer-calls-and-persistence)           | Skipped     | Phase 7d, for the same reason.                                                                                                                                                                       |

## Summary

Many consumers need to answer the same question: _for project P and toolchain T, which dependencies
root is used, what is P's role in it, and which version and config apply?_ No shared answer exists.
The action graph, docker prune, the task hasher, the command environment and the install action each
derive it themselves. They use 3 copies of the version logic, 4 different membership checks, and 2
config policies, and they call `locate_dependencies_root` once per project, even when hundreds of
projects end up in the same root.

The proposal is a **layout graph**, built from the workspace graph and the toolchain registry, that
owns that answer. The consumers read from it instead of locating roots themselves.

- **Shape:** a bipartite graph of projects and toolchain dependencies roots. The interesting data
  (role, version, merged config) belongs to a _(project, toolchain)_ pair, so it lives on the edge,
  not on either node. It's stored as arenas with typed indices, not as nested structs or a petgraph.
- **Config and versions:** included, at 2 levels.
  - Each root has one _install_ spec and config: what its environment setup and install run with.
    It's the owner project's version (the project at the root), including an override: a
    single-package root's project, or a workspace's root project. Without an owner (or when it
    disables the toolchain), it's the workspace's version.
  - Each binding has the project's own _run_ spec and merged config.
  - When a member's version differs from its root's, the layout records the difference. The root's
    actions still wait only on the root's version, and the member's tasks get an extra edge to their
    own. Neither depends on which projects are in the run.
- **Building:** `moon run` builds the layout lazily, only for the (project, toolchain) pairs its
  plan needs, between the select and assemble stages of the action graph builder. Docker scaffold
  and `moon layout-graph` build it in full, while docker prune and the other queries place only the
  projects they need. **Fields of a root depend only on the root, never on which members were
  seen**, so lazy and full builds agree.
- **Where:** a separate `moon_layout_graph` crate, exposed through the session like the action graph
  builder.

## Before the layout graph

How consumers derived roots on 2026-10-16, before the layout graph, which the line references point
to.

### Who derives what

| Consumer                                                                                                 | Toolchains                                                           | Version                                                                | Config                                         | Membership check                                       |
| :------------------------------------------------------------------------------------------------------- | :------------------------------------------------------------------- | :--------------------------------------------------------------------- | :--------------------------------------------- | :----------------------------------------------------- |
| Action graph [install slot](../../crates/action-graph/src/builder/assemble.rs#L683)                      | raw `task.toolchains` (EnterTask), raw `project.toolchains` (docker) | [`get_project_spec`][spec]                                             | merged to locate; workspace for a shared root  | `in_dependencies_workspace`                            |
| Docker prune [`gather_workspaces`](../../crates/app/src/commands/docker/prune.rs#L46)                    | `get_enabled_toolchains()`                                           | none                                                                   | merged to locate; workspace for `prune_docker` | focused: own locate; unfocused: focused roots' globs   |
| Task hasher [`apply_toolchain_dependencies`](../../crates/task-hasher/src/task_hashing.rs#L247)          | `get_enabled_toolchains_for_task`                                    | [own copy](../../crates/task-hasher/src/task_hashing.rs#L196)          | merged, twice per toolchain                    | **none**: hashes the lockfile of whatever root located |
| Command env [`inherit_from_toolchains`](../../crates/process-augment/src/augmented_command.rs#L333)      | `get_toolchain_ids` (task, project, or all plugins)                  | [own copy](../../crates/process-augment/src/augmented_command.rs#L338) | n/a                                            | n/a (plugins re-locate inside `extend_command`)        |
| Install action [`hash_manifest_contents`](../../crates/actions/src/actions/install_dependencies.rs#L315) | the node's                                                           | none                                                                   | workspace, merged if the node has a project    | walks `node.members` globs on disk                     |

[spec]: ../../crates/action-graph/src/builder/mod.rs#L68

Supporting definitions:

- [`DependenciesWorkspace { root, members }`](../../crates/toolchain/src/shapes.rs#L3) and
  `DependenciesWorkspaceRole { WorkspaceRoot, WorkspaceMember, PackageRoot }`, matched in
  [`in_dependencies_workspace`](../../crates/toolchain-plugin/src/toolchain_plugin.rs#L199) (`None`
  when the path is neither the root nor a member).
- [`create_merged_config`](../../crates/toolchain-plugin/src/toolchain_registry.rs#L98) is a JSON
  merge of the workspace config and the project's `toolchains.<id>` object, not memoized.
- Tasks can't override a toolchain's version or config. A task's
  [`toolchains`](../../crates/config/src/task_config.rs#L366) setting is a list of ids only.

### Inconsistencies

1. **3 copies of the version logic:** `get_project_spec`, the task hasher, and
   `inherit_from_toolchains`. They agree today, but nothing keeps them in sync.
2. **4 membership checks:**
   - The action graph and prune's focused pass call `in_dependencies_workspace`.
   - The hasher calls nothing, so a non-member (issue 2653's shape) hashes the workspace lockfile.
   - Prune's unfocused pass never locates. It attributes a project to a focused project's root by
     glob alone, even when the project's own locate would find a nested root.
   - The install action re-derives membership by walking member globs on disk. That walk is
     _correct_ there, as it must also catch packages that aren't moon projects.
3. **Toolchain lists:** raw `project.toolchains` / `task.toolchains` in the action graph and
   [`get_base_image`](../../crates/app/src/commands/docker/file.rs#L292), `get_enabled_toolchains*`
   everywhere else, and all plugins in docker scaffold's root and metadata passes.
4. **Config policy:** `define_requirements` gets the merged config in the project builder and the
   action graph, but the workspace config in
   [`expand_task_usage`](../../crates/task-builder/src/tasks_builder.rs#L965). `prune_docker` always
   gets the workspace config.
5. **Cost:** the plugin call cache is keyed by the whole input (starting dir plus merged config), so
   N projects in one root cost N `locate_dependencies_root` calls. The action graph's memo
   (`install_deps_indexes`,
   [assemble.rs:113](../../crates/action-graph/src/builder/assemble.rs#L113)) dedupes per project,
   not per root.

### Versions in a shared root

- `SetupToolchain` is keyed by spec, so each version override gets its own node.
- `SetupEnvironment` and `InstallDependencies` aren't keyed by version. The install slot passes the
  **requesting project's** spec down to the environment
  ([assemble.rs:736](../../crates/action-graph/src/builder/assemble.rs#L736)), which links that
  version's `SetupToolchain`, even though the node itself has no project. So the environment links
  the `SetupToolchain` of every version requested in this run by projects in the root
  ([assemble.rs:585](../../crates/action-graph/src/builder/assemble.rs#L585)).
- At runtime, a shared root's environment and install run with the **workspace** versions. The node
  has no project, so `exec_plugin_command` → `inherit_from_plugins(None, None)` →
  `inherit_from_toolchains` only sees `.moon/toolchains.yml`, and sets `PROTO_<ID>_VERSION` and the
  tool paths from it. A `PackageRoot` install runs with its project's versions.

So the graph and the runtime disagree about which version a shared root uses. The graph sets up
whatever the requesting members asked for. The command then runs with the workspace version, which
**nothing in the graph sets up** when only overriding members are in the run (verified for the graph
side by the `dependencies_roots` action graph tests, which failed this way before phase 2). For
example, take a Cargo workspace on Rust 1.85, where crate `a` overrides it to 1.80.
`moon run a:build` sets up 1.80 only, then runs the root's commands with `PROTO_RUST_VERSION=1.85`.

This only affects the owner toolchain's own version. A required toolchain (like `node` under
`javascript`) is resolved with no project inside the environment, so the workspace version is always
linked.

## Concepts

- **Moon workspace:** the repository root. There is exactly one.
- **Toolchain dependencies root:** a directory located by a toolchain's `locate_dependencies_root`,
  identified by **(owner toolchain, root path)**. Under the existing ontology it's one of 2 things:
  - a _workspace_: a root plus member globs, where the root may also be a package;
  - a _package_: a single non-workspace root, with no members.

  There is no nested-member kind. 2 toolchains can share a directory (JavaScript and Cargo at `.`)
  and still be 2 roots.

- **Owner project:** the project whose root is the dependencies root, if any.
- **Binding:** a _(project, toolchain)_ pair, holding:
  - the project's spec and merged config;
  - a **placement**: in a root with a role, outside a root it located (not a member), or nowhere (no
    tier 2, or no root found).
- **Inherited roots:** a toolchain that doesn't locate a root (like `node`, or a package manager)
  inherits the root of the toolchain that it names with `inherits_root_from` (like `javascript`), as
  a root of its own at the same path.

Mapping the first draft (`MoonWorkspace` and `ToolchainWorkspace`) onto this:

| Draft                                                 | Here                                                                                              |
| :---------------------------------------------------- | :------------------------------------------------------------------------------------------------ |
| `MoonWorkspace.projects` (not associated)             | Derived: projects whose bindings are all unplaced. Association is per toolchain, not per project. |
| `ToolchainWorkspace`                                  | `ToolchainDependenciesRoot`                                                                       |
| `ToolchainWorkspace.members` / `root`                 | `ToolchainDependenciesRoot.kind` / `root`                                                         |
| `ToolchainWorkspace.projects`                         | `ToolchainDependenciesRoot.members` (project ids), plus each project's binding                    |
| `primary_toolchain`                                   | `ToolchainDependenciesRoot.toolchain` (the owner)                                                 |
| `setup_environments` / `setup_toolchains` (`Vec<Id>`) | A root for each toolchain at the same path (`inherited_from`), ordered by requirement phases      |

**Naming:** "toolchain workspace config" already means the workspace-level toolchain config
([`toolchain_workspace_config`](../../crates/pdk-api/src/common.rs#L327)), so the root type is
`ToolchainDependenciesRoot` rather than `ToolchainWorkspace`. Docker prune's private
`ToolchainDependenciesWorkspace` ([prune.rs:16](../../crates/app/src/commands/docker/prune.rs#L16))
is replaced by it.

## Shape: a graph, not nested structs

Nested structs (`MoonWorkspace → ToolchainWorkspace → projects`) don't fit, for these reasons:

1. **Many to many.** A polyglot project is in a JavaScript root and a Cargo root. The root project
   at `.` is often in every root-level workspace.
2. **The data is on the edge.** Role, run spec and merged config belong to the (project, toolchain)
   pair. A `Vec<Arc<Project>>` under a root has nowhere to put them.
3. **Both directions are hot:**
   - project → roots: the install slot, the hasher, the command env;
   - root → members: install `packages`, docker prune, manifest hashing, affected.

   Nesting makes one direction a scan.

4. **Directory nesting isn't membership.** A package with its own lockfile inside a JavaScript
   workspace's directory is a separate root, not a child of the outer one.

The graph also needs no graph algorithms. Its depth is at most 2, it has no cycles, and ordering
belongs to the action graph. So it's stored as **arenas with typed indices plus 2 maps**, not a
petgraph. When DOT or JSON output is needed, a petgraph is built on demand through
`moon_graph_utils`.

Projects are referenced **by id, not by `Arc<Project>`**. That keeps the layout decoupled from the
workspace graph, and path-free and serializable for a later persisted cache.

## Data model

```rust
/// Identifies a toolchain dependencies root within a layout graph.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RootIndex(u32);

pub struct LayoutGraph {
    roots: Vec<ToolchainDependenciesRoot>,
    root_keys: FxHashMap<(Id, WorkspaceRelativePathBuf), RootIndex>,

    /// Per project, sorted by toolchain id.
    bindings: BTreeMap<Id, Vec<Binding>>,

    /// Located from the workspace root without a project (`moon setup`).
    workspace_bindings: Vec<Binding>,

    /// Diagnostics of the projects' placements, sorted by project (only complete for a full build).
    diagnostics: Vec<LayoutDiagnostic>,

    /// Whether every project was placed, so that `members` is complete.
    complete: bool,
}

pub struct ToolchainDependenciesRoot {
    /// The toolchain that located this root.
    pub toolchain: Id,
    pub root: WorkspaceRelativePathBuf,
    pub kind: RootKind,
    /// The project whose root is this root.
    pub owner_project: Option<Id>,

    /// What this root's environment setup and install run with.
    pub spec: ToolchainSpec,
    pub config: Arc<serde_json::Value>,

    pub files: RootFiles,
    pub capabilities: RootCapabilities,

    /// The toolchain this root was inherited from, when this root's toolchain
    /// doesn't locate one itself (`inherits_root_from`).
    pub inherited_from: Option<Id>,

    /// Projects placed in this root, sorted. Only complete for a full build.
    pub members: Vec<Id>,
}

pub enum RootKind {
    /// Member globs, relative to the root. Kept even though members are resolved
    /// to projects, as a dependencies workspace may have packages that aren't projects.
    Workspace { members: Vec<String> },
    Package,
}

/// Probed at the root from the toolchain's registered names, when it's located.
pub struct RootFiles {
    /// Every registered lockfile name that exists, as more than one can.
    pub lockfiles: Vec<WorkspaceRelativePathBuf>,
    pub manifests: Vec<WorkspaceRelativePathBuf>,
    /// Only when it's not empty.
    pub vendor_dir: Option<WorkspaceRelativePathBuf>,
}

pub struct RootCapabilities {
    pub setup_environment: bool,
    pub install_dependencies: bool,
}

pub struct Binding {
    pub toolchain: Id,
    /// The project's own spec, which its tasks run with.
    pub spec: ToolchainSpec,
    /// Workspace config merged with the project's.
    pub config: Arc<serde_json::Value>,
    pub placement: Placement,
}

pub enum Placement {
    Root { index: RootIndex, role: DependenciesWorkspaceRole },
    /// Located a root, but isn't a member of it (issue 2653's shape). No root is
    /// created for it, and it gets only toolchain setup.
    Outside { root: WorkspaceRelativePathBuf },
    /// The toolchain doesn't support tier 2, or no root was located.
    None,
}
```

Queries:

- `binding(project, toolchain)`, `bindings(project)`, and `iter_bindings()`;
- `workspace_binding(toolchain)` and `workspace_bindings()`;
- `root(index)`, `root_for(project, toolchain)`, and `find_root(toolchain, root)`;
- `roots()` and `roots_of(toolchain)`;
- `binding_root(binding)`, `dependencies_roots(project)`, and `toolchains_at(root)`;
- `diagnostics()` and `is_complete()`.

### Root fields depend only on the root

This rule lets a lazy build and a full build agree.

- `spec` and `config` come from the workspace config, plus the owner project's config under the
  rules below.
- They never come from the members seen so far.
- Only `members` (and the diagnostics below) need a full build.

The owner project is found by path, through
[`ProjectGraph::sources`](../../crates/project-graph/src/project_graph.rs#L279) or an inverse map
built once.

## Config and versions

### Rules

| Root kind                | `spec` / `config` (install level)                                | Before the layout graph                              |
| :----------------------- | :--------------------------------------------------------------- | :--------------------------------------------------- |
| Package (owner = P)      | P's spec (including an override), workspace + P's config         | Same, via `project_id` on the node                   |
| Workspace, no owner      | Workspace spec and config                                        | Same                                                 |
| Workspace, owner project | Owner's spec (including an override), workspace + owner's config | Workspace's, even when the root project overrides it |

The last row was workspace-only at first. On 2026-10-18, Miles decided that a workspace root uses
its root project's settings **and version**, as the root project's `moon.yml` is where someone would
put a root-level override, while the root project is still not passed to the plugins as `project`,
as the actions are for the whole workspace. The nodes carry it as `owner_project_id` (beside
`project_id`, which is the plugin's `project`), and the actions merge the config of the project, or
otherwise of the owner. An owner that disables the toolchain falls back to the workspace's.
Production never builds a partial workspace graph (only the test mocker does), so the owner is
always found.

With these rules, every root's spec and config are known without seeing any member, so they satisfy
[the root-only rule](#root-fields-depend-only-on-the-root) for free.

Bindings always carry the project's own spec and merged config, computed once. That removes the
repeated `create_merged_config` calls and the 2 extra copies of the version logic.

### Divergence

A member whose spec for the owner toolchain or a required toolchain differs from the root's spec is
**divergent**. That's legitimate: tasks in a member can run on Node 20 against dependencies
installed with Node 22. The layout records it, and the action graph links it as follows (decided on
2026-10-17).

**Example:**

- A Cargo workspace at `cargo_root` uses Rust 1.90 (`.moon/toolchains.yml`), and has 3 crates: `a`,
  `b` and `c`.
- `a` overrides the version to 1.99 in its `moon.yml`.
- `moon run :build` runs all 3 crates.

| #   | Action                                  | Version                             |
| :-- | :-------------------------------------- | :---------------------------------- |
| 1   | `InstallDependencies(rust, cargo_root)` | workspace (1.90)                    |
| 2   | `SetupEnvironment(rust, cargo_root)`    | workspace (1.90)                    |
| 3   | `SetupToolchain(rust 1.90)`             | workspace, for the root's actions   |
| 4   | `SetupToolchain(rust 1.99)`             | `a`'s, only used to run `a`'s tasks |

| Edge          | Why                                                        |
| :------------ | :--------------------------------------------------------- |
| 1 → 2         | the install slot, as before                                |
| 2 → 3         | the root's actions wait on the version they run with, only |
| `a:build` → 1 | every member waits on the install                          |
| `b:build` → 1 |                                                            |
| `c:build` → 1 |                                                            |
| `a:build` → 4 | an extra edge, as `a` diverges                             |

`SyncWorkspace` and `SetupProto` edges are unchanged, and left out of the tables.

Before phase 2, the same run linked 2 → 3 and 2 → 4, so the install waited on 1.99, which it doesn't
use. `moon run a:build` alone linked 2 → 4 only, so 3 didn't exist, while the root's commands still
ran with `PROTO_RUST_VERSION=1.90` (see [Versions in a shared root](#versions-in-a-shared-root)).
Phase 2 implements these tables, and the `dependencies_roots` tests cover them.

**Principle (decided on 2026-10-17):** an overridden version is only required to run that project's
tasks. It's never involved in a root's actions (`SetupEnvironment`, `InstallDependencies`, and the
toolchain setup they wait on), except for the project at the root:

- **Package root** (the dependencies root is the project's own root, a single package and not a
  workspace): the project's overridden version is used for toolchain setup, environment setup and
  install, as before. The root has exactly one project, so no other project depends on its state.
- **Workspace root:** the workspace's configured version, unless the root directory is also a
  project (the root project) that overrides it, in which case the root's actions use the root
  project's version, like a package root's (decided on 2026-10-18). Members that don't override the
  version then diverge from the root, so their tasks set up the workspace's version.

**Rejected:** running the root's actions with `a`'s version when `a` runs alone
(`moon run a:build`), so that only 1.99 is installed. The root's state would then depend on which
project ran last:

- `node_modules` with native addons, or a Python venv, would be built with whatever version ran
  last;
- both actions' fingerprints hash the node and the toolchain config, which includes `version`, so
  alternating `moon run a:build` and `moon run b:build` would reinstall every time;
- environment setup usually skips an environment that already exists (like Python's venv check), so
  a venv created on `a`'s version would stay for every member;
- the nodes would have to carry a version, and the command env would need a version override.

Installing both versions costs one extra toolchain download, which proto caches after the first
time.

**Rules:**

1. The root's actions link only `SetupToolchain(root spec)`, whichever projects are in the run. When
   the toolchain has no `setup_environment`, `InstallDependencies` links it directly. When it has no
   `install_dependencies`, the slot is `SetupEnvironment`, with the same edge.
2. A shared root's chain is resolved **without a project**: the root's spec, and requirement specs
   from the workspace config. A project's spec is only used for that project's own edge. Before
   phase 2, the install slot called `setup_toolchain(spec, Some(project))` first
   ([assemble.rs:702](../../crates/action-graph/src/builder/assemble.rs#L702)). A `PackageRoot`
   chain is resolved with its owner project, as before.
3. A task links `SetupToolchain(own spec)` **only when its binding diverges** from its root. A
   member on the root's spec reaches it through the install, so `b` and `c` get no extra edge.
4. Required toolchains follow the same rules. For example, take a `javascript` root on Node 22,
   whose member `a` overrides Node to 20:
   - the root's actions reach `SetupToolchain(node 22)` only;
   - `a`'s tasks link `SetupToolchain(node 20)`. They already did before, through the task's own
     `node` toolchain.

   Rule 2 is what removes Node 20 from the root's chain. Before phase 2, `a`'s request reached the
   shared `SetupToolchain(javascript)` placeholder with `a`'s project, and its requirements then
   linked `SetupToolchain(node 20)`. That node is keyed by spec only, so the root's install waited
   on Node 20 through it (covered by the `dependencies_roots` test
   `with_overrides_of_required_toolchains`).

5. An `Outside` or unplaced binding has no root, so its task links `SetupToolchain(own spec)` as the
   install slot, as before.

Install-affecting config (like `javascript.packageManager` in a member) can also diverge, but moon
can't tell which keys matter. That would need a plugin hook, so it's out of scope here.

### Plugin inputs

What the provisioning actions pass to their plugin, for each kind of root, which follows from the
rules above. The `plugin_inputs` pipeline tests record these inputs in the test plugins
(`testRecordInputs`), and assert them for each case.

| Input                                                               | Dependencies workspace                                                                 | Package root                                | No root       |
| :------------------------------------------------------------------ | :------------------------------------------------------------------------------------- | :------------------------------------------ | :------------ |
| `SetupEnvironmentInput.project`, `InstallDependenciesInput.project` | none                                                                                   | the owner project                           | no action     |
| `.root`                                                             | the root                                                                               | the project's root                          | no action     |
| `.toolchain_config`                                                 | the root project's merged config, otherwise the workspace's, with its `version`        | the owner's merged config, with its version | no action     |
| `SetupToolchainInput.configured_version`                            | the node's spec: the root's (the root project's or the workspace's), or a member's own | the owner's                                 | the project's |
| `SetupToolchainInput.toolchain_config`                              | the workspace's, with `version` set to the node's spec                                 | the same                                    | the same      |

A `SetupToolchain` node is shared by every project that needs its spec, so its config is the
workspace's, but its `version` is aligned with the node's spec. Before that fix, a member's version
was setup with `configured_version: 1.99.0`, while its config's `version` was the workspace's 1.2.3.

The commands that environment setup and installs return run with the same project, so they get the
same versions (`PROTO_<ID>_VERSION`): the workspace's without a project, and the owner's for a
package root.

The action graph's `dependencies_roots` tests cover the actions and edges of each case: dependencies
workspace (without overrides, with overrides, a member running alone, the root project's override,
and a required toolchain's override), package root (without and with an override, and from
`moon setup`), and no root (without and with an override, and with installs disabled).

## Toolchain metadata per root

| Field            | Source                                                                           | Consumers                                                              |
| :--------------- | :------------------------------------------------------------------------------- | :--------------------------------------------------------------------- |
| `kind`           | `locate_dependencies_root`                                                       | the install node's member globs (manifest hashing), docker prune       |
| `owner_project`  | path lookup                                                                      | config and spec rules, node identity, docker prune and scaffold        |
| `spec`, `config` | rules above                                                                      | `SetupEnvironment`, `InstallDependencies`, `prune_docker` inputs       |
| `inherited_from` | `DefineRequirementsOutput.inherits_root_from`                                    | the root of a toolchain that doesn't locate one, `layout-graph --info` |
| `files`          | probe `lock_file_names`, `manifest_file_names` and `vendor_dir_name` at the root | install action: lockfile hashes, `first_install`, and the CI skip      |
| `capabilities`   | `has_func`                                                                       | `layout-graph --info` only, as the builder calls `has_func` itself     |
| `members`        | bindings                                                                         | `moon layout-graph` (`--info` and the visualizer)                      |

Files are probed, with no PDK change. Several package managers' lockfiles can exist at once
(`package-lock.json` and `pnpm-lock.yaml`), so `lockfiles` keeps all of them. That matches the task
hasher, which parses every registered lockfile name that exists. The vendor dir is only kept when
it's not empty, as that's when dependencies are installed in it.

`files` are probed when a root is located, before any action runs, so they describe the root before
the run. That's what the install action needs (done, on 2026-12-07): whether dependencies were
installed before moon ran decides a first install and the CI skip, and an install in the same root
(like a runtime's before its package manager's) may create the vendor dir during the run. It's also
why the other planned consumers don't use them:

- The task hasher hashes after installs ran, and an install can create a lockfile (like after
  deleting it to resolve again), which a snapshot would leave out of the hash, and reuse a cache
  entry that was built against other dependencies. It still probes the root when it hashes.
- Docker scaffold copies a root's files by the plugin's `scaffold_globs`, which also include config
  files that `files` doesn't have.
- Daemon watching was skipped (7d).

`capabilities` and `members` are only read by `moon layout-graph`. The action graph builder decides
which actions a toolchain has with `has_func` (`has_setup_environment` and
`has_install_dependencies` in `assemble.rs`), as it also needs it for toolchains without a root, to
fall through. Docker reads each root's placed bindings instead of `members`.

## Building it

### Where it lives

- A new crate, `crates/layout-graph` (`moon_layout_graph`), with `LayoutGraphBuilder` and the frozen
  `LayoutGraph`. It depends on `moon_workspace_graph` and `moon_toolchain_plugin`, and the action
  graph depends on it.
- It's hooked up through the session, like the action graph builder
  ([session.rs:109](../../crates/app/src/session.rs#L109)). `Session::build_layout_graph()` returns
  a `LayoutGraphBuilder` from the app context and the workspace graph. Docker scaffold and
  `moon layout-graph` call it for a full build, `moon project` and `moon layout-graph <id>` place
  one project with it, and docker prune places its focused projects with it.
- The action graph builder creates its own `LayoutGraphBuilder` from its app context and workspace
  graph, in its placement stage, and attaches the frozen `Arc<LayoutGraph>` to the action graph
  (`ActionGraph::with_layout_graph`, read with `get_layout_graph`), so the pipeline can read the
  same placements. `ActionGraphBuilder::new` is unchanged.
- It's not part of `WorkspaceGraph` or its cache, so commands that never touch toolchains never pay
  for locating.

### Inputs

- The workspace graph: projects, plus each task's enabled toolchains.
- The toolchain registry, and `.moon/toolchains.yml`.

The pairs to place are each project's enabled toolchains, **plus its tasks' enabled toolchains**, in
both lazy and full builds. Lazy builds get them from the task plan (the selected tasks' toolchains,
plus the toolchains that its install requests install for). `place_project` and `place_all` load the
project's tasks to get them, so that a full layout agrees with `moon run` about `members`. Docker
prune is the exception, and places only its focused projects' own toolchains. Tasks can't override a
toolchain's version or config, so a binding is still per (project, toolchain): tasks only add pairs.

### Steps

1. For each (project, toolchain) pair:
   - resolve the spec (the one shared helper) and the merged config;
   - for tier 2 toolchains, locate the root and compute the role.
2. Inherit roots: a toolchain that didn't locate one takes the root of the toolchain that it names
   with `inherits_root_from`, for the same project, which can be passed on in turn.
3. Group placed bindings into roots by (toolchain, root), and find each root's owner project.
4. Per root:
   - resolve the spec and config, under the rules above;
   - probe its files, and read its capabilities.
5. Locate from the workspace root without a project, for `moon setup`.
6. Run diagnostics, which are only complete for a full build:
   - **outside:** a project that located a root but isn't a member (info);
   - **shadowed:** a project placed in an inner root, while an enclosing root of the same toolchain
     matches it by glob. The outer install probably also installs it, so this is a warning.
   - **divergent:** a member's spec differs from its root's spec. This is info only and never warns,
     as it's often intentional.

### Lazy and full

Runs build lazily.

- **Lazy (`moon run`, `moon ci`, `moon exec`, `moon setup`):**
  - The action graph builder's select stage already knows every task instance and project before
    assembly. A new stage between select and assemble collects the (project, toolchain) pairs from
    the `TaskPlan` and places them.
  - Locates run concurrently across toolchains, instead of being awaited one at a time while
    inserting actions.
  - The result is frozen before assembly, and the install slot reads roots from it.
  - The assembler still calls `define_requirements` for the toolchains it links, which plugin call
    memoization keeps to one call for each input.
  - Requests at the workspace root, like `moon setup`'s, are placed with `place_workspace`.
- **Partial:** docker prune places its focused projects with their own toolchains, and
  `moon project` and `moon layout-graph <id>` place one project with `place_project`.
- **Full (docker scaffold, `moon layout-graph` without an id):** every project, with `place_all`.
  Nothing validates the layout yet.

Cost estimate (unverified): one WASM call is tens to a few hundred µs, plus WASI file walks. At 1000
projects × 2 tier-2 toolchains, a full build is ~100–400 ms with no persisted cache. That's fine for
docker and queries, but not for every `moon run`.

### Later: fewer calls, and persistence

- **Batch locate (done, phase 7b):** an optional `locate_dependencies_roots` PDK function that takes
  many starting dirs. It costs one WASM call per toolchain and config, instead of one per project.
- **Persisted layout:** a binding isn't a pure function of its project, as locate reads ancestor
  directories and the root manifest (for member globs). So its fingerprint is:
  - existence probes of the registered lockfile and manifest names in each ancestor, from the
    project root up to the workspace root;
  - the content of the located root's manifest;
  - the merged config.

  This fits WS_GRAPH_NODE_CACHE's layer 2, stored in the same keyed CAS store. Measure the lazy
  build first.

- **Daemon:** watch root lockfiles and manifests, and mark their roots dirty.

## Consumers after the change

- **Action graph:**
  - The install slot reads placements.
  - `NodeKey::SetupEnvironment` and `NodeKey::InstallDependencies` become `{ toolchain, root }`.
    `members` and `project_id` stay on the node payloads, but stop being identity, as they're
    functions of the root.
  - So one root can no longer have 2 identities. Before phase 2, a single-package repo whose root is
    a project got `(tc, "", None)` from `setup_environment_root` and `(tc, "", Some(root))` from a
    task. That only happened across different graphs, so it was latent, not a race.
- **Docker prune (done, phase 4):** places only the focused projects of the scaffold's manifest,
  with their own toolchains (see phase 4), and focuses each root's install on their package names
  (`packages`). `docker setup` reads placements through the action graph.
- **Docker scaffold:** builds a full layout, and copies the files of roots that aren't the workspace
  root or a project's root (like a workspace whose root isn't a project), by the plugin's
  `scaffold_globs`, as they're outside of the project graph.
- **Task hasher (done, phase 3):** reads the root's path from the binding: a root's, or the root
  that an `Outside` project located, whose lockfiles are still hashed, as before. The lockfile and
  manifest probing after that is unchanged, so hashes are the same. It never locates a root itself:
  a toolchain without a binding (not placed) has no root, so no dependencies are hashed.
- **Command env (partly done, 2026-12-07):** versions come from `get_toolchain_spec` with the
  project's config, the same helper that the builder uses, not from the binding. The command hooks
  (`ExtendCommandInput`, `ExtendTaskCommandInput`, and `ExtendTaskScriptInput`) get each toolchain's
  `dependencies_root`: a task's from its project's binding (`LayoutGraph::dependencies_roots`, the
  root's path, or the root that an `Outside` project located), and a toolchain command's (like an
  install's) from its action (`get_action_dependencies_roots`). That's its root for the action's
  toolchain, and for the others, the roots of the action's project (like a package root) when it has
  one, otherwise the roots at the same path (`toolchains_at`). The Python toolchain activates the
  venv of that root, instead of the closest one to `current_dir`. `moon bin` and `moon task`'s
  command preview don't build a layout, so they pass none.
- **Install action:** keeps walking member globs for manifest hashing, as non-project packages
  matter. It reads its root's `files` (lockfiles and the vendor dir) from the layout, as of before
  the run, and probes the root itself only for a graph without a layout. Only docker prune passes
  `packages`, as it's the only scoped install.
- **Introspection (done, ahead of phase 5):** `moon layout-graph [id]` (`moon lg`) serves the
  visualizer, with projects linking to roots (and a root at the workspace root linking to the
  workspace, as it's within it), labeled with their role, sent in the visualizer's labeled format
  with a node `type` (`layout-workspace`, `layout-root`, `layout-project`) that it styles by.
  `--info` prints every root with its fields (including the toolchain it was inherited from) and
  members, the bindings that aren't in a root, and the workspace bindings. `--dot` renders the same
  graph, and `--json` serializes the `LayoutGraph` itself. Diagnostics can go in
  `moon toolchain info` or `moon check` later.

## Relationship to toolchain requirements

The layout was planned with TOOLCHAIN_REQS.md's delegation (a root listing the toolchains that are
setup in it) and reverse inference (`delegate_root`). #2800 and root inheritance (on 2026-11-21)
superseded both, and that doc was removed.

- **Inheritance instead of delegation:** a toolchain that doesn't implement
  `locate_dependencies_root` names the toolchain whose root it inherits, with
  `DefineRequirementsOutput.inherits_root_from` (like `node` and the package managers naming
  `javascript`). The layout places it in a root of its own at that path, for the same project
  (`ToolchainDependenciesRoot.inherited_from`), so each toolchain keeps its own spec, config and
  actions there. A toolchain that inherited a root can pass it on.
- **Ordering stays in the action graph:** the phases of a `ToolchainRequirement` (`setup_toolchain`,
  `setup_environment`, and `install_dependencies`, each before or after) order the toolchains'
  actions within a root. The layout holds no edges between toolchains.
- **No reverse inference:** a `node` task's toolchain inherits the `javascript` root, so it's
  placed, and its actions run in that root, without a `delegate_root` query.
- **Membership is an input:** the layout places the project and task toolchain sets that it's given,
  and doesn't compute them.

## Phases

0. **Prep, independent (done):**
   - one `get_toolchain_spec(toolchains_config, id, project_config)` helper in `moon_toolchain`
     (`crates/toolchain/src/spec.rs`), used by the builder, the hasher and
     `inherit_from_toolchains`;
   - `moon docker file`'s base image uses the project's enabled toolchains. The action graph keeps
     its raw lists, as the helper already returns `None` for a disabled toolchain.
1. **Model and builder, no consumers (done):**
   - `crates/layout-graph` (`moon_layout_graph`): `LayoutGraph` and `LayoutGraphBuilder`, with
     `place(pairs)` (lazy), `place_project`, `place_all` (full, including task-only toolchains), and
     `place_workspace` (from the workspace root, for `moon setup`). Locates run concurrently, and
     bindings are inserted in request order, so root indices are deterministic.
   - `Session::build_layout_graph()`.
   - Tests in `crates/layout-graph/tests`, on a `layout` fixture: members, a workspace root, a
     package root, outside, nested (also matched by the outer globs), no tier 2, disabled, and lazy
     and full builds agreeing. `tc-tier2` gained an opt-in `testLocateRoots` config, which locates
     like a real plugin: the closest `tc.lock` from the project, with member globs in that root's
     `tc.root.cfg`. Without it, `tc-tier2` still decides the root from `context.working_dir`.
   - Diagnostics came in phase 5, and `delegates` (phase 6) were superseded by root inheritance.
   - `owner_project` is found through the workspace graph's sources, so a partial graph that doesn't
     include the owner leaves it `None`. A package root's spec and config depend on the owner, and
     since the owner config follow-up, a workspace root's do too (the root project's). Its owner is
     the project placed at it, except from `place_workspace`.
   - From `place_workspace`, a single-package root at the workspace root uses the root project's
     spec and config when one exists. Phase 2 kept that for `moon setup` (below).

2. **Action graph (done):**
   - `builder/place.rs` places every (project, toolchain) pair that the plan installs dependencies
     for (task toolchains, and install requests), plus workspace bindings for the root-level
     requests, between select and assemble. Pairs whose installs are disabled aren't placed.
   - The install slot, `setup_environment_root`, and `install_dependencies_root` read placements,
     and `locate_dependencies_root` is no longer called by the assembler.
   - `NodeKey::SetupEnvironment` and `NodeKey::InstallDependencies` are `{ toolchain, root }`.
   - The [divergence rules](#divergence): a root's chain is resolved with the root's spec, and
     without a project for a dependencies workspace. A slot whose requested spec differs from the
     root's also returns `SetupToolchain(<requested>)` (`InstallSlot.own_toolchain`), which tasks
     link, and install requests report.
   - `moon setup` (`setup_environment_root`) on a single-package root at the workspace root, which
     is also a project, now uses that project's spec and config, as its owner, following the package
     root rule. Before, it used the workspace's.
   - Tests: `shared_root_versions`, now part of `dependencies_roots` (the Rust example, a member
     running alone, the Node-style required toolchain, and the `moon setup` package root), on a
     `shared-root` fixture. They failed before the change. The only other changes were the 2 tests
     that request 2 versions for one package root, whose install no longer waits on the second
     version.
   - Benchmarks (`cargo bench -p moon_action_graph --bench action_graph_builder`, against a baseline
     of the builder before phase 2, on 2026-10-17): the workspace without toolchains is unchanged
     within noise (−6% to +1%), and the toolchain workspace is +4% at 10 projects (290 µs, from 284
     µs), −12% at 100 (2.07 ms), and −18% at 1000 (21.9 ms, from 27.2 ms), as roots are located
     concurrently. The first cut collected a pair per task, and read root capabilities per binding,
     which cost +11% to +17% without toolchains, so pairs are deduped per project, and capabilities
     are read once per root.
3. **Pipeline consumers (done):**
   - The built `ActionGraph` carries the layout (`get_layout_graph`, an empty layout for graphs that
     weren't built by the builder). The pipeline puts it in `JobContext.layout_graph`, next to the
     workspace graph, and passes it to `run_task`, `TaskRunner::new`, and
     `hash_toolchain_task_contents`, which all require it, and since 2026-12-07 to
     `install_dependencies`, which reads its root's `files` (see
     [Toolchain metadata per root](#toolchain-metadata-per-root)).
   - Placement always includes the toolchains of selected tasks, even when they don't install
     dependencies, while install requests are still only placed when they do.
   - The hasher reads the root's path from the binding (see the task hasher above), and never calls
     `locate_dependencies_root`.
   - The command env was unchanged: versions were already unified in phase 0. Since 2026-12-07, the
     command hooks also get each toolchain's `dependencies_root` (see
     [Consumers](#consumers-after-the-change)).
   - Tests: `toolchain_hashing_test.rs` (task-hasher) checks the locked versions that are hashed for
     a member, a package root, and an outside project, that the placed root is hashed (a closer
     lockfile only applies once placed again), and that an unplaced toolchain hashes no
     dependencies. Before the locate fallback was removed, hashes were checked to be the same with
     and without a layout for a member, a workspace root, a package root, and an outside project.
     The task runner tests' container places its project, like the action graph. `tc-tier2` gained
     `parse_lock` (`name@version` lines) and `parse_manifest` (`dep <name> <version>` lines) for it.
     The plugin call cache is per process, so locating again needs new graphs. The
     `places_task_toolchains_when_installs_are_disabled` action graph test covers placement.
4. **Docker prune (done):**
   - Places only the focused projects of `dockerManifest.json`, with their own enabled toolchains
     (not their tasks'), like the toolchains `docker setup` installs dependencies for. Each root
     with focused projects is pruned, and its focused projects are its placed bindings. Projects
     outside a root (or with the toolchain disabled) are skipped, as before.
   - Unfocused projects aren't placed. As before, they're matched against each root's member globs
     (`in_dependencies_workspace`), and passed as `project_dependencies`.
   - Inputs follow the root rules: `PruneDockerInput.toolchain_config` is the root's config (the
     owner's merged config for a package root, which used to be the workspace's, and its PDK doc is
     updated), and the production install gets no project and the workspace's config for a
     dependencies workspace, even when its root project is the only focused project (which used to
     get that project and its merged config). A package root's install gets its owner.
   - Scaffold was unchanged then. Since #2800, it also builds a full layout, to copy the files of
     roots that aren't a project's (see [Consumers](#consumers-after-the-change)).
   - Since 2026-11-23, the production install is focused on the focused projects' package names
     (`packages`), without the root's owner. Its config is the root's `config`, so a workspace
     root's is its root project's when it has one (see [Rules](#rules)).
   - Tests: `docker_prune_layout` in `docker_prune_test.rs`, on a `docker-layout` fixture, asserts
     the recorded prune and install inputs (`tc-tier1`'s `prune_docker` records under
     `testRecordInputs`) for a workspace member, the root project only, a package root, both, a
     project outside a root, a disabled toolchain, and installs disabled. Only the 2 intended
     changes fail against the previous prune.
5. **Diagnostics (done):**
   - `LayoutGraph::diagnostics()`, computed in `LayoutGraphBuilder::build()`, sorted by project:
     `Outside` (info), `Shadowed` (warning), and `Divergent` (info), each with the project,
     toolchain, and root (`LayoutDiagnostic`, serialized with a `type` tag).
   - Shadowed matches an enclosing root's member globs against the project's path relative to that
     root, like `in_dependencies_workspace`, with each workspace root's globs compiled once.
   - Only complete for a full build, as an enclosing root is only known once a placed project
     located it.
   - `moon layout-graph --info` prints a Diagnostics section (warnings styled as caution), and
     `--json` includes `diagnostics`.
   - Not yet: diagnostics in `moon toolchain info`, `moon check`, or as warnings during runs.
   - Tests: `diagnostics` in the layout graph tests (a full build, known roots only, and none for
     package roots or members), and the CLI `--info` and `--json` tests.
   - Docs: `website/docs/how-it-works/layout-graph.mdx`, an "Overriding versions" section in the
     project config docs, the command docs, and a "Layout graph" section in the v3.0 blog post.
6. **TOOLCHAIN_REQS phases 3–4** on top: `delegates`, and reverse inference via the layout.
   - Superseded by root inheritance (`inherits_root_from` and `inherited_from`), and the
     `ToolchainRequirement` phases. See
     [Relationship to toolchain requirements](#relationship-to-toolchain-requirements).
7. **Perf:** batch locate, persisted layout, daemon watching.
   - **7a, measure (done):** `cargo bench -p moon_layout_graph --bench layout_graph_builder` places
     every project of a generated workspace (`create_layout_workspace`: `packages/*` members of a
     root workspace, and a package root in `apps/*` for every tenth project), with
     `WARPGATE_NO_FUNC_CACHE` set, as plugin calls are otherwise memoized for the process, so every
     iteration after the first would be a cache hit. Locating one root per call took 2.81 ms at 10
     projects, 14.2 ms at 100, and 123 ms at 1000 (2026-10-17), about 120 µs per project. With the
     call cache, the host side is 10 ms at 1000, so locate calls are ~90% of a full placement.
   - **7b, batch locate (done):** an optional `locate_dependencies_roots` PDK function
     (`LocateDependenciesRootsInput { context, starting_dirs, toolchain_config }`, returning a root
     for each dir in order). `ToolchainPlugin::locate_dependencies_roots` calls it once when the
     plugin implements it, and otherwise `locate_dependencies_root` for each dir (concurrently, as
     before), and errors if a batch returns another number of roots
     (`PluginError::MismatchedOutputs`). The builder now loads each toolchain once, groups the pairs
     to locate by toolchain and merged config (most projects share it, while an override is part of
     the input), makes a call for each group, with groups of different toolchains concurrently, and
     inserts bindings in request order. Groups aren't chunked, as warpgate calls a plugin's single
     instance under a write lock, so calls to one plugin never ran in parallel. With the
     `tc-tier2-batch` test plugin (`tc-tier2` plus the batch function), a full placement is 2.31 ms
     at 10 projects (−18%), 9.0 ms at 100 (−36%), and 77.8 ms at 1000 (−37%), while one root per
     call is unchanged (within ±2%). The remaining time at 1000 is mostly the plugin's own file
     walks in WASI (the host side is 8.5 ms), which a real plugin can memoize within a call, like
     parsing the root manifest once instead of for every project.
   - Tests: `locate_dependencies_roots` in the toolchain plugin tests (batch, fallback, no root, no
     tier 2, and a mismatched output), and `batch` in the layout graph tests (the same full and lazy
     layouts with both plugins, one call for each config, and one call for each project without
     batch support, from inputs recorded under `testRecordInputs`).
   - Skipped: persisted locate results (7c) and daemon watching (7d), as caching is revisited in
     another PR. The design notes are kept in [Later](#later-fewer-calls-and-persistence).

## Follow-ups

- **Owner config for a workspace root (done, 2026-10-18):** a workspace root's spec and config are
  its root project's (see [Rules](#rules)). Loading an owner that a partial graph doesn't include
  wasn't needed, as only the test mocker builds partial graphs. Tests: the layout graph's
  `uses_the_root_project_*` tests, the action graph's `with_an_override_in_the_root_project*`, and
  the pipeline's `plugin_inputs` `with_an_override_in_the_root_project`.

## Resolved questions

Decided on 2026-10-17. No questions are open.

1. **Storage:** arenas with typed indices.
2. **Owner config for a workspace root:** the root project's settings and version, without passing
   it as the plugins' `project` (decided on 2026-10-18, see [Rules](#rules)).
3. **Build timing:** lazy per run, full for docker, queries and validation. As built, only docker
   scaffold and `moon layout-graph` build in full (see [Lazy and full](#lazy-and-full)).
4. **Where it lives:** a separate crate, hooked up through the session like the action graph
   builder.
5. **Root files:** probed from the registered names, with no PDK change.
6. **Naming:** `ToolchainDependenciesRoot`.
7. **Overridden versions:** only required to run the project's tasks, never involved in a root's
   actions. In a shared root, the root's actions use the workspace version (or the root project's,
   since 2026-10-18), and a divergent member's tasks get an extra edge to their own version, even
   when the member runs alone. A package root (the project's own root, not a workspace) uses its
   project's overridden version for setup and install, as before (see [Divergence](#divergence)).
8. **Divergence diagnostics:** info only, never a warning.
9. **Task-only toolchains:** placed in both lazy and full builds. Full builds load every project's
   tasks to get them.
10. **Delegation:** a toolchain that doesn't locate a root names the toolchain whose root it
    inherits with `inherits_root_from`, and gets a root of its own at that path (decided on
    2026-11-21), instead of a root listing delegated toolchains.
