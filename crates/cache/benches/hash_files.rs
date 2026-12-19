use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use moon_bench_utils::handle_unwrap;
use moon_cache::{CacheContext, CacheEngine, FileHasher};
use moon_common::path::WorkspaceRelativePathBuf;
use starbase_sandbox::{Sandbox, create_empty_sandbox};
use std::sync::Arc;
use tokio::runtime::Runtime;
use tokio::task::JoinSet;

fn create_engine(sandbox: &Sandbox) -> CacheEngine {
    CacheEngine::new(CacheContext::new(sandbox.path())).unwrap()
}

fn id(max: u16, label: &str) -> BenchmarkId {
    BenchmarkId::new(label, max)
}

fn create_sandbox_with_files() -> Sandbox {
    let sandbox = create_empty_sandbox();
    sandbox.enable_git();

    // Backdate the files so that their hashes can be memoized
    let modified = std::time::SystemTime::now() - std::time::Duration::from_secs(60);

    for i in 0..1000 {
        let path = sandbox.path().join(format!("file{i}.txt"));
        std::fs::write(&path, i.to_string()).unwrap();
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
    }

    sandbox
}

fn get_relative_file_paths(limit: usize) -> Vec<WorkspaceRelativePathBuf> {
    (0..limit)
        .map(|i| WorkspaceRelativePathBuf::from(format!("file{i}.txt")))
        .collect()
}

fn cas(c: &mut Criterion) {
    let mut group = c.benchmark_group("Cas");
    let sandbox = create_sandbox_with_files();

    group.bench_function(id(100, "hash_files"), |b| {
        b.to_async(Runtime::new().unwrap()).iter(async || {
            handle_unwrap(
                create_engine(&sandbox)
                    .hash_files(sandbox.path(), &get_relative_file_paths(100))
                    .await,
            );
        })
    });

    group.bench_function(id(1000, "hash_files"), |b| {
        b.to_async(Runtime::new().unwrap()).iter(async || {
            handle_unwrap(
                create_engine(&sandbox)
                    .hash_files(sandbox.path(), &get_relative_file_paths(1000))
                    .await,
            );
        })
    });

    let engine = create_engine(&sandbox);

    group.bench_function(id(1000, "hash_files_memoized"), |b| {
        b.to_async(Runtime::new().unwrap()).iter(async || {
            handle_unwrap(
                engine
                    .hash_files(sandbox.path(), &get_relative_file_paths(1000))
                    .await,
            );
        })
    });

    // Eight concurrent tasks share the same inputs. Start each iteration
    // with an empty memo so the benchmark includes contended first reads.
    let files = Arc::new(get_relative_file_paths(1000));

    group.bench_function(id(1000, "hash_files_shared_8"), |b| {
        b.to_async(Runtime::new().unwrap()).iter(async || {
            let hasher = Arc::new(FileHasher::default());
            let mut tasks = JoinSet::new();

            for _ in 0..8 {
                let hasher = Arc::clone(&hasher);
                let files = Arc::clone(&files);
                let root = sandbox.path().to_owned();
                tasks.spawn(async move { hasher.hash_files(&root, &files).await });
            }

            for result in tasks.join_all().await {
                handle_unwrap(result);
            }
        })
    });

    group.finish();
}

criterion_group!(benches, cas);
criterion_main!(benches);
