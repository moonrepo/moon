# Reducing system calls in moon

The original audit at `87a43f1058` identified task input metadata and automatic daemon cleanup as
the biggest opportunities. The changes to [input hashing](#input-hashing-results),
[automatic cleanup](#automatic-cleanup-results), [workspace graph](#workspace-graph-results) and
[output archiving](#output-archiving-results) are implemented and measured.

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

## Automatic cleanup results

Compared optimized dev builds of `e78b812f96` and the cleanup changes on macOS arm64. Each sample
covers one fresh daemon, three cached runs of the same task, and shutdown. Both builds used the same
cache with 500 manifests, 502 blobs and 1,501 state files. The lifetime was seven days, with no size
limit. Unix calls and Mach traps are daemon-only medians of five trials, alternating automatic
cleanup on and off. File operations were counted separately.

| Automatic cleanup | Unix before | Unix after | Mach before | Mach after | Manifest opens | State file stats |
| ----------------- | ----------: | ---------: | ----------: | ---------: | -------------: | ---------------: |
| Enabled           |      49,359 |     21,984 |       2,341 |      1,683 |    1,500 → 500 |    4,503 → 1,501 |
| Disabled          |       6,822 |      6,831 |         991 |        964 |          0 → 0 |            0 → 0 |

The first pipeline still swept the entire cache. The next two skipped that work, reducing total
daemon Unix calls by **55.5%** for the three runs. With `cache.cas.maxSize` set to `1gb`, the new
daemon still opened 1,500 manifests and checked state files 4,503 times across three runs.

A separate check started a protocol 2 daemon with the same moon version, connected with the new
client and confirmed it replaced the old daemon and reused the cached result. Both explicit clean
commands removed stale state within the interval.

## Workspace graph results

Compared optimized dev builds of `81a4b773e1` and the workspace graph changes on macOS arm64. Each
row covers a warm `moon query projects` on 200 projects matched by `packages/*`, with the daemon and
telemetry disabled. Unix calls are medians of five fresh CLI processes per build, excluding
subprocesses and Mach traps. Project config file operations were counted separately.

| Project configs                               | Unix before | Unix after | Reduction |  Config stats | Config opens |
| --------------------------------------------- | ----------: | ---------: | --------: | ------------: | -----------: |
| `moon.yml` containing `{}`                    |      12,600 |      8,971 |     28.8% | 1,800 → 1,400 |    400 → 200 |
| No config                                     |      10,090 |      7,873 |     22.0% | 2,800 → 1,400 |        0 → 0 |
| `moon.yml` and `moon.toml` with different IDs |      13,472 |     10,032 |     25.5% | 1,800 → 1,400 |    600 → 400 |

All three workloads used seven config probes per project. Each existing config was opened once for
hashing, including the shadowed TOML file. Other `stat` calls under `packages/` fell from 600 to 400
for configured projects and from 800 to 400 for configless projects.

Debug logs confirmed cache hits with no project config load attempts on the new build. Both builds
returned byte-for-byte identical query output. Median elapsed times ranged from 118.3 to 121.2 ms.

## Output archiving results

Compared optimized dev builds of `0c7f7b3e1b` and the output archiving changes on macOS arm64. One
task copied 500 distinct files to `out/` and declared `out/**/*.txt`. The daemon and telemetry were
disabled. Unix calls and elapsed times are medians of five fresh CLI processes per build. Unix
counts exclude subprocesses and Mach traps. File operations were counted separately.

| Run                         | Unix before | Unix after | Output glob walks | Elapsed before | Elapsed after |
| --------------------------- | ----------: | ---------: | ----------------: | -------------: | ------------: |
| Empty cache and no outputs  |      16,067 |     14,327 |             3 → 1 |      433.92 ms |     433.97 ms |
| Cached with outputs present |       6,483 |      6,489 |             1 → 1 |      118.08 ms |     119.38 ms |
| Cached with outputs removed |      11,734 |     11,712 |             1 → 1 |      224.15 ms |     222.96 ms |

The cold run made **10.8% fewer Unix calls** with no measurable wall-time improvement. Regular file
metadata calls fell **75%**, from 1,500 `stat` and 500 `lstat` calls to 500 `lstat` calls. Each walk
also issued one `lstat` on the output directory. Both builds opened 500 output files. Output
operations on cache hits and restores were unchanged.

With fixed file mtimes, both builds produced identical output path hashes and ordered manifests
apart from the two upload timestamps. Restored contents, permissions, mtimes and symlink targets
matched for the 500-file case and a mixed fixture with a directory, overlapping literal and glob
outputs, a missing optional file, an exclusion, a symlink, and read-only and executable files.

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

### 2. Bound automatic cache cleanup (implemented)

- [CleanupSubscriber](../../crates/action-pipeline/src/subscribers/cleanup_subscriber.rs#L31) marks
  automatic requests through the daemon's protocol 3 client. Explicit `moon clean` and
  `moon clean --all` still run directly. Without the daemon, automatic cleanup continues to remove
  stale locks and temporary files only.
- [CacheEngine::clean_stale_cache_after_run](../../crates/cache/src/cache_engine.rs#L139) serializes
  requests for the daemon's cache root. Every successful pipeline still cleans locks and temporary
  files. After a successful sweep the next full pass is due after the shorter of one hour and the
  configured lifetime. A shorter lifetime, new engine, failure or interruption makes the next
  pipeline eligible immediately. Each daemon has its own schedule, including worktrees sharing a
  CAS. The schedule does not persist across restarts.
- A configured `cache.cas.maxSize` keeps full sweeps on every successful pipeline. Existing LRU,
  reachability, blob grace and graph retention rules are unchanged. Backend errors remain warnings
  and prevent a partial sweep from advancing the timer.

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

#### Workspace graph (implemented)

- [WorkspaceBuilder::new_with_cache](../../crates/workspace/src/workspace_builder.rs#L83) locates
  sources and validates the whole graph before parsing static project configs. The fingerprint now
  uses sorted pairs of inferred IDs and sources. This causes a one-time miss for older graphs and
  keeps distinct source directories that share an inferred ID. Explicitly configured roots must
  exist even when no config is present. The
  [glob walk](../../crates/workspace/src/projects_locator.rs#L44) uses one metadata lookup per match
  to classify files and detect dangling symlinks. The cached graph must match the source set and
  include the default project under its final ID.
- [Config discovery](../../crates/workspace/src/workspace_cache.rs#L278) uses the paths observed by
  the file hasher. All seven candidate names contribute to invalidation, including lower-priority
  configs. On a miss, the builder loads the first existing name in extension order and applies ID
  overrides before checking for duplicates. Active Pkl configs can import other files, so the
  fingerprint also includes a digest of their evaluated values. The builder reuses those values.
- [Plugin input refresh](../../crates/workspace/src/workspace_cache.rs#L114) preserves config,
  toolchain and inheritance hashes when plugins change the inputs they report. The cache still
  stores one graph blob. Per-node caching from the [graph cache design](./WS_GRAPH_NODE_CACHE.md) is
  separate work.

#### Output archiving (implemented)

- [OutputArchiver](../../crates/task-runner/src/output_archiver.rs#L44) walks the output globs once
  after execution. It validates the matches, hashes their paths along with existing optional files,
  then [merges literal paths](../../crates/task/src/task.rs#L471) for packing.
  [TaskRunner](../../crates/task-runner/src/task_runner.rs#L885) records the hash even when cache
  writes are disabled. Restore checks and subsequent commands always get a fresh listing.
- [TaskManifestPacker](../../crates/manifest/src/task_manifest_packer.rs#L80) uses one
  `symlink_metadata` lookup to classify a regular file, record its permissions and mtime, and supply
  its size for [digest creation](../../crates/hash/src/digest.rs#L40). Symlinks still require a
  separate target check. Atomic cache writes are unchanged.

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
- The [warm graph benchmark](../../crates/workspace/benches/workspace_graphs.rs#L56) primes the
  graph once, then constructs a fresh cache engine per query. Extend the
  [file hashing benchmark](../../crates/cache/benches/hash_files.rs) to include task input
  selection. Track deterministic operation counts in tests. Repeat on Linux with `strace -f -c` for
  the process tree and `strace -ff` for attribution, tracing the daemon separately. Check Windows
  file semantics and a plugin-heavy workspace separately. These cases remain unmeasured.
