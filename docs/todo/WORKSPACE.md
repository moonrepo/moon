# Workspace graph building: performance and cleanup plan

An audit of the `moon_workspace` crate, which builds the project and task graphs that nearly every
moon command needs. Written on 2026-10-07 against `3.0-async-graph` at `28ee8b4bee`, after the
synchronous graph builder and the `asyncGraphBuilding` experiment were removed. Line references are
as of that commit, and will drift.

Estimates are marked as such. Only the benchmark numbers were measured.

Updated on 2026-12-07 to match the code on `3.0-tc-improvements2`. The cache file that this audit
calls `workspaceGraph.json` is now a blob in `.moon/cache/blobs` (moonrepo/moon#2807), with its
state in `.moon/cache/objects` (moonrepo/moon#2771). Later measurements are cited with their source.

## Status

As of 2026-12-07, on `3.0-tc-improvements2`.

| Item                                                                                                                                                   | Status      | Reasoning                                                                                                                                                                                                                                                                                                                        |
| ------------------------------------------------------------------------------------------------------------------------------------------------------ | ----------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [F1. Parse configs only on a cache miss](#f1-parse-configs-only-on-a-cache-miss)                                                                       | Skipped     | Built as item 6 of the Oct perf series, then reverted to a stash ("item 6: skip project config parsing on cache hits", from `3.0-ws-graphs`): the hit path stayed slower than a rebuild (142 vs 71 ms at 1000 projects), dominated by deserializing and hashing. Deferred to [WS_GRAPH_NODE_CACHE.md](./WS_GRAPH_NODE_CACHE.md). |
| [F2. Cache plugin metadata instead of instantiating plugins for the digest](#f2-cache-plugin-metadata-instead-of-instantiating-plugins-for-the-digest) | Not done    | `create_graph_cache_hasher` still calls `load_all` on both registries, and no measurement was found. WS_GRAPH_NODE_CACHE.md keeps it as a phase 3 item.                                                                                                                                                                          |
| F3. `finalize` deep-clones every project and task                                                                                                      | Done        | moonrepo/moon#2751: both `finalize`s move nodes out of the graph (`filter_map_owned`, `mem::replace`) instead of cloning them.                                                                                                                                                                                                   |
| F4. `#[instrument]` formats the whole build data map                                                                                                   | Done        | moonrepo/moon#2751: every `#[instrument]` in `moon_workspace` uses `skip_all`.                                                                                                                                                                                                                                                   |
| F5. 3 sequential git subprocesses in `build`                                                                                                           | Done        | moonrepo/moon#2751: `load_vcs_info` runs the 3 calls with `tokio::join!` in a task spawned by `WorkspaceBuilder::new`, and `build` awaits it.                                                                                                                                                                                    |
| F6. Cache file payload and I/O                                                                                                                         | Done        | moonrepo/moon#2751: (a) builder-only fields are `#[serde(skip)]`, (b) `from_slice` and `to_vec`, (c) `inheritedFrom` paths replace `inherited`, (d) default task options are omitted. (c) and (d) shipped as breaking JSON changes.                                                                                              |
| F7. Cycles checked twice, per edge                                                                                                                     | Done        | moonrepo/moon#2751 checks once per scope partition after all edges exist (`find_cycle_in_scopes`), and adds edges in bulk in `set_graph`. moonrepo/moon#2767 and moonrepo/moon#2769 then removed daggy.                                                                                                                          |
| F8. `interactive` dropped from slimmed task options (bug)                                                                                              | Done        | Fixed on master in moonrepo/moon#2750 (2.6.2): the slimmed options copy `interactive`, tested through the builder by `errors_for_interactive_wait_dep`.                                                                                                                                                                          |
| F9. State saved before the graph file is written                                                                                                       | Done        | moonrepo/moon#2751 writes the graph before the state, and rebuilds an unreadable graph (`rebuilds_when_cache_is_unreadable`). The sources guard went with F1, so the guard still compares IDs.                                                                                                                                   |
| F10. `new_with_cache` panics when `vcs` is `None`                                                                                                      | Done        | moonrepo/moon#2751: without an enabled VCS it falls through to an uncached build, tested by `doesnt_cache_if_no_vcs_adapter`.                                                                                                                                                                                                    |
| F11. Unbounded, out-of-order config loading                                                                                                            | Done        | moonrepo/moon#2751: configs load through `run_pooled_blocking_tasks` (bounded to the CPUs) and are applied in sorted order, tested by `reports_duplicate_ids_deterministically`.                                                                                                                                                 |
| F12. Serial `exists` probes for `inheritedBy.files`                                                                                                    | Done        | moonrepo/moon#2751: `get_inherited_by_paths` adds every candidate path, and `hash_files` omits the missing ones.                                                                                                                                                                                                                 |
| [F13. Reduce allocation churn](#f13-reduce-allocation-churn)                                                                                           | Not done    | Callers still clone `config_paths` and `plugin_input_paths`, the querent is still boxed per task, and `project.id` is still cloned per task. The querent scan was skipped as tiny in the Oct perf series (item 5).                                                                                                               |
| [F14. Pass `ProjectConfig` by value to `inherit_local_config`](#f14-pass-projectconfig-by-value-to-inherit_local_config)                               | Not done    | `inherit_local_config` still takes `&ProjectConfig` and clones it (`config.to_owned()`). No decision recorded.                                                                                                                                                                                                                   |
| [F15. Tag-scoped task deps: edges or not? (decision)](#f15-tag-scoped-task-deps-edges-or-not-decision)                                                 | Not done    | No decision recorded. `TaskDepsBuilder` still pushes implicit project deps for `#tag:task` after the edges exist, and WS_GRAPH_NODE_CACHE.md leaves it open.                                                                                                                                                                     |
| [F16. Cleanups](#f16-cleanups)                                                                                                                         | Partly done | moonrepo/moon#2751 made `renamed_ids` a local, used `edges_directed`, added a `loaded` flag, stores one fingerprint, and documented the context `Option`. `WorkspaceBuilder::new` is still `async`, and the `pub` helpers and fields aren't `pub(crate)`.                                                                        |
| [F17. Test coverage gaps](#f17-test-coverage-gaps)                                                                                                     | Partly done | Done: the interactive `wait` test (moonrepo/moon#2750), unreadable cache and no VCS tests (moonrepo/moon#2751), and a chained bench (moonrepo/moon#2767). Missing: a cache vs build determinism test, querent, plugin path, and locator unit tests, and a hit path bench (only in the F1 stash).                                 |
| [Not recommended](#not-recommended)                                                                                                                    | Skipped     | Rejected in the doc, and none were done. WS_GRAPH_NODE_CACHE.md reopens binary payloads and persisted file hashes for its phase 3.                                                                                                                                                                                               |

## Summary

Every command builds the graph through `WorkspaceBuilder::new_with_cache`
([session.rs:390](../../crates/app/src/session.rs#L390)), so the **cache hit path** is what nearly
every invocation pays. When this audit was written, it did far more than reading a cached file.
Items 4 and 5 are now fixed, and items 1 to 3 remain:

1. `preload` globs for projects, then parses every project's `moon.*` config. On a hit, the parsed
   configs are thrown away. Configs now load on a pool bounded to the number of CPUs, instead of a
   blocking task per project (F11, moonrepo/moon#2751), but they're still parsed on every hit (F1
   was skipped).
2. The digest calls `load_all` on both plugin registries, which instantiates every configured
   toolchain and extension WASM plugin, only to read their versions and manifest file names. This
   remains (F2).
3. Every candidate config and manifest path is hashed, and a hash fingerprint is stored in the
   objects storage (moonrepo/moon#2771). This remains, though `inheritedBy.files` are no longer
   probed for existence one at a time (F12, moonrepo/moon#2751).
4. Fixed. The graph was read through `starbase_utils::json::read_file`, which strips comments from
   the whole file before parsing it. It's now parsed from bytes with `serde_json::from_slice` (F6,
   moonrepo/moon#2751), and read from a blob (moonrepo/moon#2807). Deserializing it was still the
   largest cost of a hit when measured on `3.0-ws-graphs` in October: 73 of 142 ms at 1000 trivial
   projects (debug build, directional).
5. Fixed. `build` ran 3 git subprocesses in sequence, and both builders' `finalize` deep-cloned
   every project and task. `ProjectGraph::set_graph` also re-ran a cycle check per edge, on a graph
   that was already validated. Since moonrepo/moon#2751, the git calls run concurrently in the
   background while the graph is built (F5), `finalize` moves nodes instead of cloning them (F3),
   and `set_graph` checks each partition for cycles once (F7). Constraints are still enforced on
   every hit, so that they also apply to cached graphs.

### Benchmark baseline

`WorkspaceBuilder/build_graphs`
([workspace_graphs.rs](../../crates/workspace/benches/workspace_graphs.rs)) only covers the uncached
path. These numbers are from 2026-10-07, before any of the fixes:

| Projects | Mean     | 95% CI         | Notes               |
| :------- | :------- | :------------- | :------------------ |
| 100      | 91.8 ms  | 89.1–95.7 ms   | 11% outliers        |
| 1000     | 323.6 ms | 252.8–402.0 ms | 21% severe outliers |

The fixed cost is ~65–85 ms, as the bench creates the whole context (a cache engine, both plugin
registries, and a `Git::load`) inside the timed closure, and `build` shells out to git. The marginal
cost is only ~0.26 ms per project. The 1000 project run is very noisy, most likely because of
unbounded thread fan-out while loading configs (F11, since bounded).

A profile on 2026-10-14 (`develop-3.0` at `f3fb9c7f46`, after moonrepo/moon#2751) measured the same
bench at ~80.5 ms for 1001 projects (4004 tasks, no plugins, release build). The bench still creates
the context inside the timed closure, and still has no cached (hit path) shape, as the one written
for F1 is only in the F1 stash. moonrepo/moon#2767 added chained and expand-all shapes.

### Cache file size

When this audit was written, on this repo (6 projects, 21 tasks), `workspaceGraph.json` was 37.8 KB:

- `projects.graph` was 15.4 KB, of which `inherited` was 7.6 KB (49%), `config` 3.2 KB, and
  `fileGroups` 1.8 KB.
- `tasks.graph` was 20.3 KB, of which `options` was 11.1 KB, as every `TaskOptions` field was
  serialized, including defaults.
- `config_paths` was 1.2 KB, as it listed every _possible_ config file name per project.

Extrapolated linearly (estimate), a 5000 project repo had tens of MB of JSON that was read,
comment-stripped, parsed, and then cloned again in `finalize`.

Since F6 (moonrepo/moon#2751), `config_paths` and the other builder-only fields aren't cached,
projects store `inheritedFrom` paths instead of `inherited`, and default task options are omitted.
Its changelog entry says the file is less than half the size. WS_GRAPH_NODE_CACHE.md reports 19 KB
on this repo on 2026-10-15, and the 2026-10-14 profile measured 2.2 MB at 1000 trivial projects, of
which `Project.config` with its defaults is 0.5 of the 0.8 MB of project bytes.

## Findings

| #   | Finding                                                   | Category    | Path     | Impact (estimate)      |
| :-- | :-------------------------------------------------------- | :---------- | :------- | :--------------------- |
| F1  | Configs parsed before the cache check, discarded on a hit | perf        | hit      | high                   |
| F2  | Every WASM plugin instantiated to compute the digest      | perf, cross | hit      | high (measure first)   |
| F3  | `finalize` deep-clones every project and task             | perf        | both     | medium                 |
| F4  | `#[instrument]` formats the whole build data map          | perf        | miss     | low–medium             |
| F5  | 3 sequential git subprocesses in `build`                  | perf        | both     | low–medium             |
| F6  | Cache file payload and I/O                                | perf        | hit      | medium–high (with c/d) |
| F7  | Cycles checked twice, per edge                            | perf, cross | both     | low (high for chains)  |
| F8  | `interactive` dropped from slimmed task options (**bug**) | correctness | build    | n/a                    |
| F9  | State saved before the graph file is written              | correctness | miss/hit | n/a                    |
| F10 | `new_with_cache` panics when `vcs` is `None`              | correctness | n/a      | n/a                    |
| F11 | Unbounded, out-of-order config loading                    | perf        | both     | low (less variance)    |
| F12 | Serial `exists` probes for `inheritedBy.files`            | perf        | hit      | low                    |
| F13 | Allocation churn on the digest and extraction paths       | perf        | both     | low                    |
| F14 | `inherit_local_config` clones every `ProjectConfig`       | perf, cross | miss     | low–medium             |
| F15 | Tag-scoped task deps add project deps without graph edges | correctness | build    | needs a decision       |
| F16 | Vestigial state and small API cleanups                    | cleanup     | n/a      | n/a                    |
| F17 | Test coverage gaps                                        | tests       | n/a      | n/a                    |

### F1. Parse configs only on a cache miss

Configs are parsed by `preload`
([workspace_builder.rs:98](../../crates/workspace/src/workspace_builder.rs#L98),
[projects_builder.rs:686](../../crates/workspace/src/projects_builder.rs#L686)), but the digest only
needs each project's ID and source. On a hit, the parsed configs are dropped at `return Ok(cache)`.
They're only parsed first because a `moon.yml` `id` rename changes the IDs used for the
fingerprint's `projects` map, and for the guard that compares cached and current IDs.

**Change:** Split `load` into `locate` (globs, VCS ignores, and `config_paths`, returning pre-rename
IDs) and `load_build_data` (parsing). `new_with_cache` locates, generates the digest, and returns on
a hit, and only parses on a miss. Key the fingerprint by pre-rename IDs (a rename still changes the
hashed `moon.yml`, so still invalidates). Move the `default_project` validation and
`determine_repo_type` to the build path, and replace the ID set guard with a sources set guard (F9).

- **Impact:** Removes N config parses from every hit. Estimate 50–100 µs CPU per project, so ~10–30
  ms wall at 1000 projects.
- **Risk:** Medium. The fingerprint inputs change, so caches miss once (as they already do per
  release). `load_graphs_for` must still parse, and `InvalidDefaultId` must still error on a miss.
- **Verify:** The `cache`, `custom_id`, and `default_id` modules in
  [project_graph_test.rs](../../crates/project-graph/tests/project_graph_test.rs). Asserting that
  nothing is parsed on a hit needs a hook (a tracing marker, or a counting config loader), so that
  test is optional.

### F2. Cache plugin metadata instead of instantiating plugins for the digest

The digest calls `load_all` on both registries
([workspace_cache.rs:188](../../crates/workspace/src/workspace_cache.rs#L188)), which loads,
instantiates, and (for toolchains) calls `register_toolchain` on every plugin
([registry_loader.rs:96](../../crates/plugin/src/registry_loader.rs#L96),
[toolchain_plugin.rs:49](../../crates/toolchain-plugin/src/toolchain_plugin.rs#L49)). The
fingerprint only needs 3 static facts per plugin: its version, its manifest file names, and whether
it exports `extend_project_graph`. These are properties of the WASM file, not of the workspace. The
bench configures no plugins, so this cost doesn't show up in it.

**Change:** Persist per-plugin metadata in `WorkspaceGraphCacheState`, keyed by plugin ID with a
staleness key (locator, plus the WASM file's length and mtime, or its sha256). Resolve each plugin's
file without instantiating it (needs a small `moon_plugin` API, and possibly a warpgate one), and
only load plugins whose entry is missing or stale. Keep `load_all` on the miss path, which needs
`extend_project_graph` anyway.

- **Impact:** Potentially the largest hit path win in real repos (estimate: tens of ms per plugin
  warm, seconds cold). **Measure first**, with debug log timestamps around "Loading all plugins" on
  a repo with ~5 toolchains, and deprioritize if instantiation is under ~10 ms per plugin.
- **Risk:** Medium–high. Cross-crate, and correctness depends on the staleness key. The new state
  fields are backward compatible through `#[serde(default)]`. Network plugins must not re-download.
- **Verify:** `cache::plugins::*`. Add "a changed plugin version invalidates" and "unchanged plugins
  aren't instantiated on a hit" (a `register_toolchain` marker file in `tc-tier1`, like the existing
  `extend_project_graph` one, makes this testable).

### F13. Reduce allocation churn

Small and mechanical, best done while touching these files:

- Pass paths by value through `generate_graph_cache_digest` and `hash_input_paths` (and,
  cross-crate, let `hash_files` take a `Vec`), instead of cloning `config_paths` and
  `plugin_input_paths`.
- Build the `TasksQuerent` once per project instead of boxing one per task with deps (needs
  `TaskDepsBuilder.querent` to be `&dyn TasksQuerent`, cross-crate).
- Hoist the `project.id` clone out of the per-task loop in `build_graph`.
- In `WorkspaceTasksQuerent::query_tasks`, look up ID-scoped targets directly instead of scanning
  every task of each project, and use a set for tag membership.

### F14. Pass `ProjectConfig` by value to `inherit_local_config`

`build_project` passes `&config` from owned build data
([projects_builder.rs:157](../../crates/workspace/src/projects_builder.rs#L157)), and
`inherit_local_config` immediately clones it
([project_builder.rs:247](../../crates/project-builder/src/project_builder.rs#L247)).

- **Impact:** One `ProjectConfig` clone per project. Estimate 5–10% of per-project build cost.
- **Risk:** Low. A signature change in `moon_project_builder`.

### F15. Tag-scoped task deps: edges or not? (decision)

`build_graph` adds edges from `project.dependencies` as built by `ProjectBuilder`. `extract_tasks`
runs afterwards, and `TaskDepsBuilder` pushes implicit project deps for `#tag:task` targets
([task_deps_builder.rs:107](../../crates/task-builder/src/task_deps_builder.rs#L107)), which never
become edges. So consumers that read edges (sync ordering in the action graph builder, and
`dependents_of` in the affected tracker) disagree with `project.dependencies` for tag deps. This is
pre-existing (the sync builder did the same), not a regression.

**Options:** Add a second edge pass for the dependencies that `extract_tasks` added, or stop pushing
tag deps into `project.dependencies`. Either is a behavior change, and needs a test in
`dependencies::dependency_types`.

### F16. Cleanups

- `renamed_ids` is only used within `load_build_data`, to detect duplicate renames, and is then
  cleared, yet it's a struct field that's serialized (always empty). Make it a local. The "will
  ignore these IDs within lookups" log is misleading, as no lookups use it.
- `WorkspaceBuilder::new` and `preload` are `async` without awaiting anything, and
  `determine_repo_type` returns a `Result` but can't fail. Changing `new` is a public API change, so
  do it with F1.
- `load_project_build_data`, `extend_project_build_data_with_plugins`, and `build_project` are `pub`
  but not re-exported, so can be `pub(crate)`, as can the `WorkspaceProjectsBuilder` fields that
  only `workspace_builder.rs` touches.
- `enforce_constraints` uses `neighbors_directed` plus `find_edge` per neighbor (with an "Is this
  safe?" comment). `edges_directed` yields the target and scope directly.
- `has_loaded_graphs` and `build` both treat zero projects as "not loaded", so an empty workspace
  locates and loads configs twice. Use an explicit flag or an `Option`.
- When plugins discover new inputs on a miss, the digest is generated twice, and the first manifest
  blob is orphaned in the CAS. Compute the fingerprint without storing it, and store once at the
  end.
- Document why `WorkspaceBuilderContext` is held in an `Option` (deserialization).

### F17. Test coverage gaps

- An `interactive` `wait` dep through the workspace builder (F8).
- A corrupt or stale `workspaceGraph.json` is a miss (F9), and `vcs: None` with caching (F10).
- Determinism: build the same sandbox twice, and once from the cache, and assert identical node
  order and `to_dot` output. `loads_from_cache` only compares keys.
- Unit tests for `WorkspaceTasksQuerent` (alias resolution, tag scope, `query_task_has_outputs`).
- `map_plugin_input_paths` and `projects_locator` edge cases, which are only covered indirectly.
- Bench: add a cached (hit path) benchmark through `new_with_cache`, move context creation out of
  the timed region with `iter_batched`, and consider a chained workspace for F7.

## Implementation order

Each step can land on its own. Steps 1 to 4 and 6 have landed, 5 and 7 partly, and 8 hasn't.

1. **Correctness, no format changes:** F8 (with its test), F10, and the write ordering half of F9.
   Landed in moonrepo/moon#2750 (F8) and moonrepo/moon#2751.
2. **Zero-risk perf:** F4, F5 (`try_join!` only), F12, and the F16 cleanups that don't touch
   serialized fields. Landed in moonrepo/moon#2751, except the F16 `pub(crate)` cleanups.
3. **No clones in `finalize`:** F3. Landed in moonrepo/moon#2751.
4. **Bounded config loading:** F11, then re-run the 1000 project bench. Landed in
   moonrepo/moon#2751, and the 2026-10-14 profile re-ran the bench.
5. **Restructure the cached flow:** F1, the sources guard from F9, overlapping git calls from F5,
   `renamed_ids` as a local, and the double digest fix from F16. Changes the fingerprint inputs (one
   cache miss), and `WorkspaceBuilder::new` can become sync with `preload` removed (public API).
   Partly landed in moonrepo/moon#2751: the git calls, `renamed_ids`, and the double digest. F1 and
   the sources guard were skipped, so `new` is still `async` and `preload` stays.
6. **Slim the cache file:** F6 (a) and (b). Changes the `workspaceGraph.json` shape. (c) and (d)
   only after a decision on JSON compatibility. Landed in moonrepo/moon#2751, with (c) and (d) as
   breaking JSON changes.
7. **Cross-crate perf:** F14, F7, and the cross-crate parts of F13. F7 landed in moonrepo/moon#2751.
   F14 and F13 haven't.
8. **Plugin metadata caching:** F2, after measuring. Not done.

Decision needed: F15. It's still open.

## Not recommended

- **A binary cache format (bincode, postcard):** `NodeState`'s `Deserialize` relies on
  `deserialize_any`, which non-self-describing formats reject. Revisit only if F6 isn't enough.
- **Persisting file hashes across processes:** Reintroduces the racily clean problems that the
  in-process memo was designed around.
- **Lazy `vcs_*` values in `GraphExpanderContext`:** Ripples into the token expander, and F5 gets
  most of the win.
- **Parallelizing `extract_tasks` or `WorkspaceTasksBuilder::build`:** Cheap relative to building
  projects, and they borrow `&mut Project` across the querent.
- **Removing the cache hit guard:** It's still useful against half-written state (F9).
- **Caching the project discovery glob walk:** It runs once per process.
- **Removing partial loading:** Test-only, small, and regression tested.
- **Avoiding the per-plugin `sources.clone()` when extending:** It's serialized into the WASM call
  anyway.
- **Fx maps in the fingerprint:** The hash depends on sorted iteration.
