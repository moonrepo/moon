# Reducing system calls in moon

The original audit at `87a43f1058` identified task input metadata and automatic daemon cleanup as
the biggest opportunities. **Input hashing and concurrent reads are implemented.** See the
[before and after comparison](#input-hashing-results) for the new measurements. Automatic daemon
cleanup, graph validation and output archiving remain open.

| Priority | Workload                                          | Observed work                                           | Proposed acceptance target                        |
| -------- | ------------------------------------------------- | ------------------------------------------------------- | ------------------------------------------------- |
| 1        | Eight cached tasks sharing 1,000 files            | 32,000 input `stat` calls                               | 8,000, one per task and file                      |
| 1        | Three cached runs with 500 manifests and a daemon | 1,500 manifest opens                                    | At most 500 within one cleanup interval           |
| 2        | Eight tasks starting together                     | 13–16 `git ls-files` commands for two scopes            | Two successful listings                           |
| 3        | Warm graph with 200 projects                      | 400 project config opens                                | 200 for simple YAML configs                       |
| 3        | Cold archive of 500 files                         | 2,000 output `stat` and `lstat` calls, three glob walks | 500 metadata calls and one walk for regular files |

## Input hashing results

On 2026-12-17 I compared two macOS arm64 binaries built with `just build` (optimized dev profile)
from `1eac7b96ff`, before and after the input hashing changes. Both used the same Git fixtures with
the daemon and telemetry disabled. These counts include debug plugin discovery. Compare the two
columns here separately from the original release measurements below.

Each row is a warm cache hit. Unix totals are medians of five fresh moon processes, excluding child
processes and Mach traps. The last column counts libc `stat` calls in a separate pass. Eight tasks
ran serially unless indicated.

| Workload                                    | Unix before | Unix after | Reduction | Path checks before → after    |
| ------------------------------------------- | ----------: | ---------: | --------: | ----------------------------- |
| One shared file                             |       7,293 |      7,130 |      2.2% | 32 → 8 on inputs              |
| Same, plus 1,000 unrelated untracked files  |      15,364 |      7,188 |     53.2% | 8,000 → 0 outside the project |
| Same clean case, plus 999 excluded siblings |      15,407 |      7,157 |     53.5% | 7,992 → 0 on siblings         |
| One task, 1,000 files                       |      15,816 |     12,773 |     19.2% | 4,000 → 1,000 on inputs       |
| 1,000 shared files                          |      44,839 |     20,666 |     53.9% | 32,000 → 8,000 on inputs      |
| Same, concurrency eight                     |      49,833 |     22,365 |     55.1% | 32,000 → 8,000 on inputs      |
| Same, serial with the glob walk             |      36,662 |     20,510 |     44.1% | 24,000 → 8,000 on inputs      |
| 1,000 modified tracked files                |      52,903 |     20,675 |     60.9% | 40,000 → 8,000 on inputs      |

All 57 task hash comparisons matched across the eight cases. I verified the SHA-256 of each stored
fingerprint against the last-run hash and checked the final input maps against the files on disk. A
separate producer and consumer fixture returned identical hashes across builds for both walks,
including after the producer changed a generated file.

In five additional parallel runs with Git tracing, `git ls-files` invocations fell from 16 to 2 each
time. Source opens fell from 1,230–1,455 to exactly 1,000 per run. Files had old modification times,
including the modified fixture. Recent writes still bypass memoization.

With instrumentation removed, ten runs per build on the shared 1,000-file fixture showed essentially
unchanged median elapsed time (225 ms serial and 227–228 ms parallel). Median CPU time including
children fell from 335 to 277 ms serially and from 657 to 291 ms in parallel. The builds alternated
which ran first. These measurements establish a reduction in work without a measurable wall-clock
improvement on this fixture.

### Choosing the hash memo lock

Keep the per-file mutex. In `scc` 3.9.5, `entry_sync` holds a write lock on a bucket shared by
multiple paths. Holding that guard across metadata lookup and hashing can stall unrelated reads. The
current implementation drops the map guard before waiting on a file.

I compared the same blocking worker with four lock configurations in one optimized test binary. The
table shows median milliseconds per batch over 32 rounds after four warmups, rotating execution
order. Each batch had eight concurrent tasks, each with up to ten blocking workers. The files were
backdated and warm in the OS cache. Each run started with an empty hash memo unless marked warm.
Every input map matched independently computed SHA-256 digests.

| Inputs                                | Per-file mutex | `scc` alone | `scc` with temporary reserve | `scc` preallocated |
| ------------------------------------- | -------------: | ----------: | ---------------------------: | -----------------: |
| 1,000 shared 64-byte files            |          12.73 |       33.12 |                        14.46 |              14.58 |
| Same, with different starting offsets |          13.33 |       23.65 |                        14.90 |              14.53 |
| Same order, warm memo                 |           7.26 |        8.82 |                         7.46 |               7.40 |
| 125 distinct 64-byte files per task   |           7.82 |       13.93 |                         7.75 |               7.75 |
| 512 shared 64 KiB files               |           8.47 |       32.92 |                        10.28 |              10.56 |

Both capacity experiments requested 4,096 slots. They largely closed the gap on disjoint files. On
shared inputs with a fresh memo, even the faster of the two exceeded the decision threshold of a
repeatable 5% and 1 ms slowdown per batch. For 1,000 shared files the median paired penalty with a
temporary reserve was 1.66 ms (13.3%). The
[shared-input benchmark](../../crates/cache/benches/hash_files.rs) exercises this case with
`Cas/hash_files_shared_8/1000`.

In a separate CLI comparison, eight parallel tasks sharing 1,000 files produced identical task
hashes, 8,000 source metadata checks and 1,000 opens with all three tested binaries. Across 12
uninstrumented runs per binary, median CPU time including children was 279 ms with the mutex, 449 ms
with `scc` alone and 447 ms with the temporary reserve. Elapsed time varied between runs.

## Original audit measurements

I used the installed macOS arm64 `3.0.0-alpha.1` binary. The only change from the release tag
(`01ac1ff8e7`) to the audited commit is in the config schema generator. A fresh `just build`
confirmed the 32,000 input probes. Its debug plugin discovery also probed 3,540 `.wasm` paths in a
small fixture, compared with zero in the release binary. Keep debug and release results separate.

The Unix and Mach columns report medians of five runs from macOS `task_info(TASK_EVENTS_INFO)` at
process exit. Unix calls and Mach traps are separate counters. Each row covers one moon process,
excluding Git, shell commands and other children. I counted selected libc calls by path in a
separate run and used `GIT_TRACE` to verify Git invocations. The path counts overlap with the Unix
totals. Call counts alone cannot predict elapsed time.

### CLI with the daemon disabled

Each run started a new CLI process. Tasks reused previous outputs unless marked cold or restored.
The first eight rows use the default VCS walk except for the explicit glob comparison.

| Workload                                                           |   Unix |  Mach | Observation                                 |
| ------------------------------------------------------------------ | -----: | ----: | ------------------------------------------- |
| One task, one file                                                 |  2,423 |   651 | Four source stats and one open              |
| Eight tasks, one shared file                                       |  2,903 |   632 | 32 source stats and one open                |
| Same, plus 1,000 untracked files outside the project               | 11,025 |   660 | 8,000 stats outside the project             |
| Same clean baseline, plus 999 tracked files outside the input glob | 11,057 |   720 | 7,992 extra project stats                   |
| One task, 1,000 files                                              | 10,754 |   692 | 4,000 source stats and 1,000 opens          |
| Eight tasks, 1,000 shared files                                    | 39,554 |   938 | 32,000 source stats and 1,000 opens         |
| Same, concurrency eight                                            | 44,247 | 1,246 | Still 32,000 source stats                   |
| Same, serial with the glob walk                                    | 31,435 | 7,577 | 24,000 source stats                         |
| Warm `query projects`, 200 with `moon.yml`                         |  8,409 |   733 | 1,800 config stats and 400 opens            |
| Warm `query projects`, 200 without configs                         |  6,252 |   771 | 2,800 config stats                          |
| Cold run producing 500 outputs                                     | 11,381 | 9,941 | 1,500 stats and 500 lstats on outputs alone |
| Same outputs still present                                         |  2,489 | 3,775 | One output walk                             |
| Restore all 500 from local storage                                 |  7,181 | 4,582 | 500 output opens                            |
| Explicit `clean`, one manifest                                     |  1,455 |   319 | One manifest open                           |
| Explicit `clean`, 500 manifests                                    | 16,925 | 1,038 | 500 manifest opens                          |

### Daemon with 500 cached tasks

Each sample includes a fresh server's startup, three consecutive cached runs of one task and
shutdown. Only the server was counted. I alternated the order of the two settings across trials.

| `pipeline.autoCleanCache` |   Unix |  Mach | Manifest opens | State file stats |
| ------------------------- | -----: | ----: | -------------: | ---------------: |
| Enabled (default)         | 46,876 | 2,233 |          1,500 |            4,503 |
| Disabled for comparison   |  2,633 |   923 |              0 |                0 |

That's about 14,750 extra Unix calls per completed pipeline in this fixture. The cache was fresh and
contained 500 manifests, 502 blobs, 503 objects and 1,501 state files. Disabling cleanup
indefinitely would allow expired data to accumulate.

## Implementation plan

### 1. Filter before touching disk and validate each input once (implemented)

- [TaskHasher::aggregate_inputs](../../crates/task-hasher/src/task_hasher.rs#L106) collects
  workspace-relative candidates. A change outside the project can affect an existing candidate but
  cannot add a new one. A deleted input reported by Git is skipped even if explicitly required. A
  recreated path is hashed if it exists when the worker checks it.
- [GitTree::exec_ls_file_candidates](../../crates/vcs/src/git/tree.rs#L260) deduplicates names
  without probing the filesystem. Existing file-tree callers still receive regular files only.
  [TaskHasher::process_inputs](../../crates/task-hasher/src/task_hasher.rs#L252) applies globs,
  exclusions and output filters before classification. It preserves missing-file errors for explicit
  required inputs even when ignored or running without Git.
- [FileHasher::hash_files_with_filter](../../crates/cache/src/file_hasher.rs#L78) follows symlinks
  and uses one metadata result for validation and hash reuse. Deleted index entries and submodule
  directories discovered by Git are skipped silently. Only explicit inputs have missing-file
  diagnostics.

### 2. Bound automatic cache cleanup

[CleanupSubscriber](../../crates/action-pipeline/src/subscribers/cleanup_subscriber.rs#L31) awaits
`clean_cache(lifetime, true)` after a completed pipeline with a daemon. Without one it passes
`false` to [clean_stale_cache](../../crates/cache/src/cache_engine.rs#L107), which limits the work
to locks and temp files. The daemon also walks states,
[reads every manifest](../../crates/cache-local/src/local_storage.rs#L275), computes reachability
and sweeps [blobs and objects](../../crates/cas/src/gc.rs).

- Separate automatic maintenance from explicit cleanup. Keep `moon clean` and `moon clean --all`
  immediate. Continue cheap lock and temp cleanup on each successful pipeline.
- Let the daemon coalesce concurrent automatic sweeps per cache root. For caches without a size
  limit, try a minimum interval of the smaller of one hour and the configured lifetime. Record
  successful completion only. A shorter lifetime, a new cache root or a failed sweep must trigger
  fresh consideration. Document that expired entries may remain until the next eligible run.
- Initially retain current enforcement for `cache.cas.maxSize`. Keep LRU ordering, shared worktree
  behavior, blob reachability, the in-flight write grace period and graph blob retention intact.
  Test with a controllable clock, overlapping pipelines, an interrupted sweep and explicit cleanup.
  If the RPC changes, update the daemon handshake and test version mismatch fallback.

### 3. Share work already in progress (implemented)

[Git::get_file_tree_candidates](../../crates/vcs/src/git/git_client.rs#L465) shares an in-flight
listing per Git client and literal scope. Completion, failure or cancellation removes the pending
entry. The existing [command cache](../../crates/vcs/src/git/common.rs#L54) controls subsequent
reuse.

Sharing Git listings alone still left 1,242–1,786 source opens per parallel run.
[FileMemo::with_entry](../../crates/cache/src/file_hasher.rs#L34) now locks only the requested path.
Each waiter reads fresh metadata after acquiring the lock. Stable files reuse the digest when length
and modification time match. A failed read leaves no digest, and the two-second window for recently
modified files is unchanged.

### 4. Reuse graph and output discovery

- [WorkspaceBuilder::new_with_cache](../../crates/workspace/src/workspace_builder.rs#L85) preloads
  and parses configs before validating the graph.
  [ProjectsBuilder](../../crates/workspace/src/projects_builder.rs#L766) adds all seven candidate
  names to the fingerprint. A configless project probes each name twice. Share the discovery pass
  with fingerprinting and defer parsing on a hit, following the
  [workspace graph cache design](./WS_GRAPH_NODE_CACHE.md). Retain extension precedence, all
  invalidation inputs, ID overrides and missing-root checks. Test config addition, removal, rename,
  higher-priority extensions and plugin inputs. Target seven probes per configless project.
- After a build, [OutputArchiver](../../crates/task-runner/src/output_archiver.rs#L130) validates
  globs and enumerates again for packing.
  [TaskRunner](../../crates/task-runner/src/task_runner.rs#L903) then records the output path hash.
  Share one post-execution listing across those steps, keeping literals, optional paths and glob
  matches distinct. Discard it before any restore or new command.
  [TaskManifestPacker](../../crates/manifest/src/task_manifest_packer.rs#L79) can classify a regular
  file with `symlink_metadata` and pass its size into
  [digest creation](../../crates/hash/src/digest.rs#L40). Keep the symlink branch's target checks,
  permissions, mtimes and atomic cache writes. Compare complete manifests and restored trees,
  including missing optional outputs and read-only files.

## Repeating the audit

- Use disposable Git repositories with no remote, `.moon/cache/` and outputs ignored, telemetry off,
  no toolchain plugins and `projects: ['packages/*']`. Run the release binary directly. Prime twice,
  then measure five fresh processes. Count filesystem operations separately.
- Define `p000:t0` through `p000:t7` as independent `echo hello` tasks with
  `inputs: ['src/**/*.txt']`. Commit 1,000 distinct tiny files with mtimes older than two seconds.
  Run `moon run --concurrency 1` with all eight targets, then repeat at eight. Vary the number of
  matched files, tracked siblings and untracked files outside the project independently.
- For graph hits use 200 project directories with either `moon.yml` containing `{}` or only a
  placeholder file. Confirm graph hits with debug logging separately. For archives, copy 500
  distinct seed files into `out/`, declare `out/**/*.txt`, and compare an empty cache, a rerun and a
  run with only the output directory removed. Populate the cleanup fixture with 500 distinct
  successful tasks sharing one input, then rerun only the first task.
- Extend the [file hashing](../../crates/cache/benches/hash_files.rs) and
  [workspace graph](../../crates/workspace/benches/workspace_graphs.rs) benchmarks to include task
  input selection and warm graph validation. Track deterministic operation counts in tests. Repeat
  on Linux with `strace -f -c` for the process tree and `strace -ff` for attribution, tracing the
  daemon separately. Check Windows file semantics and a plugin-heavy workspace separately. These
  cases remain unmeasured.
