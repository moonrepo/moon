use moon_cache::*;
use moon_common::path::WorkspaceRelativePathBuf;
use moon_env_var::GlobalEnvBag;
use starbase_sandbox::{Sandbox, create_empty_sandbox};

fn create_engine(sandbox: &Sandbox) -> CacheEngine {
    CacheEngine::new(CacheContext::new(sandbox.path())).unwrap()
}

mod cache_engine {
    use super::*;

    #[test]
    fn creates_cache_dir_tag() {
        let sandbox = create_empty_sandbox();

        create_engine(&sandbox);

        assert!(sandbox.path().join(".moon/cache/CACHEDIR.TAG").exists());
    }

    #[test]
    fn removes_legacy_cache_dirs() {
        let sandbox = create_empty_sandbox();
        sandbox.create_file(".moon/cache/hashes/abc.json", "{}");
        sandbox.create_file(".moon/cache/outputs/abc.tar.gz", "");
        sandbox.create_file(".moon/cache/states/project/task/lastRun.json", "{}");

        create_engine(&sandbox);

        assert!(!sandbox.path().join(".moon/cache/hashes").exists());
        assert!(!sandbox.path().join(".moon/cache/outputs").exists());
        assert!(
            sandbox
                .path()
                .join(".moon/cache/states/project/task/lastRun.json")
                .exists()
        );
    }

    #[test]
    fn can_write_cache_if_mode_off() {
        let sandbox = create_empty_sandbox();
        let engine = create_engine(&sandbox);
        let bag = GlobalEnvBag::instance();

        bag.set("MOON_CACHE", "off");

        engine
            .write(
                "test.json",
                &CommonCacheState {
                    last_hash: "abc123".into(),
                },
            )
            .unwrap();

        assert!(sandbox.path().join(".moon/cache/test.json").exists());

        bag.remove("MOON_CACHE");
    }

    #[test]
    fn can_write_cache_if_mode_readonly() {
        let sandbox = create_empty_sandbox();
        let engine = create_engine(&sandbox);
        let bag = GlobalEnvBag::instance();

        bag.set("MOON_CACHE", "read");

        engine
            .write(
                engine.state.resolve_path("test.json"),
                &CommonCacheState {
                    last_hash: "abc123".into(),
                },
            )
            .unwrap();

        assert!(sandbox.path().join(".moon/cache/states/test.json").exists());

        bag.remove("MOON_CACHE");
    }

    mod locks {
        use super::*;

        fn create_engine_in(sandbox: &Sandbox, repository: &str) -> CacheEngine {
            let mut context = CacheContext::new(sandbox.path());
            context.cache_global_dir = sandbox.path().join("home");
            context.repository_root = sandbox.path().join(repository);

            CacheEngine::new(context).unwrap()
        }

        #[test]
        fn global_lock_path_is_in_the_global_cache_dir() {
            let sandbox = create_empty_sandbox();
            let engine = create_engine_in(&sandbox, "one");
            let path = engine.get_global_lock_path("task-a:b").unwrap();

            assert_eq!(
                engine.get_lock_path("task-a:b"),
                sandbox.path().join(".moon/cache/locks/task-a-b.lock")
            );
            assert_eq!(path.file_name().unwrap(), "task-a-b.lock");
            assert_eq!(
                path.parent().unwrap().parent().unwrap(),
                sandbox.path().join("home/locks")
            );
        }

        #[test]
        fn global_lock_path_is_keyed_by_the_repository_root() {
            let sandbox = create_empty_sandbox();
            sandbox.create_file("one/file", "");
            sandbox.create_file("two/file", "");

            let one = create_engine_in(&sandbox, "one")
                .get_global_lock_path("a")
                .unwrap();
            let two = create_engine_in(&sandbox, "two")
                .get_global_lock_path("a")
                .unwrap();

            assert_ne!(one, two);
            assert_eq!(
                one,
                create_engine_in(&sandbox, "one")
                    .get_global_lock_path("a")
                    .unwrap()
            );
        }

        #[cfg(unix)]
        #[test]
        fn global_lock_path_is_the_same_through_a_symlink() {
            let sandbox = create_empty_sandbox();
            sandbox.create_file("real/file", "");

            std::os::unix::fs::symlink(sandbox.path().join("real"), sandbox.path().join("link"))
                .unwrap();

            assert_eq!(
                create_engine_in(&sandbox, "real")
                    .get_global_lock_path("a")
                    .unwrap(),
                create_engine_in(&sandbox, "link")
                    .get_global_lock_path("a")
                    .unwrap()
            );
        }
    }

    mod hash_files {
        use super::*;

        fn rel(path: &str) -> WorkspaceRelativePathBuf {
            WorkspaceRelativePathBuf::from(path)
        }

        #[tokio::test]
        async fn hashes_files_into_hex() {
            let sandbox = create_empty_sandbox();
            sandbox.create_file("a.txt", "hello");
            sandbox.create_file("b.txt", "world");

            let engine = create_engine(&sandbox);

            let files = vec![rel("a.txt"), rel("b.txt")];
            let result = engine.hash_files(sandbox.path(), &files).await.unwrap();

            assert_eq!(result.len(), 2);
            for path in &files {
                let hash = result.get(path).expect("missing hash");
                assert_eq!(hash.len(), 64);
                assert!(
                    hash.chars()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_uppercase())
                );
            }
        }

        #[tokio::test]
        async fn same_content_produces_same_hash() {
            let sandbox = create_empty_sandbox();
            sandbox.create_file("a.txt", "same");
            sandbox.create_file("b.txt", "same");

            let engine = create_engine(&sandbox);

            let result = engine
                .hash_files(sandbox.path(), &[rel("a.txt"), rel("b.txt")])
                .await
                .unwrap();

            assert_eq!(result[&rel("a.txt")], result[&rel("b.txt")]);
        }

        #[tokio::test]
        async fn different_content_produces_different_hash() {
            let sandbox = create_empty_sandbox();
            sandbox.create_file("a.txt", "one");
            sandbox.create_file("b.txt", "two");

            let engine = create_engine(&sandbox);

            let result = engine
                .hash_files(sandbox.path(), &[rel("a.txt"), rel("b.txt")])
                .await
                .unwrap();

            assert_ne!(result[&rel("a.txt")], result[&rel("b.txt")]);
        }

        #[tokio::test]
        async fn returns_empty_map_for_empty_input() {
            let sandbox = create_empty_sandbox();
            let engine = create_engine(&sandbox);

            let result = engine.hash_files(sandbox.path(), &[]).await.unwrap();

            assert!(result.is_empty());
        }

        #[tokio::test]
        async fn skips_missing_files() {
            let sandbox = create_empty_sandbox();
            sandbox.create_file("exists.txt", "here");

            let engine = create_engine(&sandbox);

            let result = engine
                .hash_files(
                    sandbox.path(),
                    &[
                        rel("exists.txt"),
                        rel("missing.txt"),
                        rel("nested/gone.txt"),
                    ],
                )
                .await
                .unwrap();

            assert_eq!(result.len(), 1);
            assert!(result.contains_key(&rel("exists.txt")));
        }

        fn backdate(path: &std::path::Path, secs: u64) {
            let modified = std::time::SystemTime::now() - std::time::Duration::from_secs(secs);
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(modified)
                .unwrap();
        }

        #[tokio::test]
        async fn memoizes_hashes_of_settled_files() {
            let sandbox = create_empty_sandbox();
            sandbox.create_file("a.txt", "hello");
            backdate(&sandbox.path().join("a.txt"), 60);

            let engine = create_engine(&sandbox);
            let files = [rel("a.txt")];

            let first = engine.hash_files(sandbox.path(), &files).await.unwrap();

            assert_eq!(engine.file_hasher.memoized_count(), 1);

            let second = engine.hash_files(sandbox.path(), &files).await.unwrap();

            assert_eq!(first, second);
        }

        #[tokio::test]
        async fn does_not_memoize_recently_modified_files() {
            let sandbox = create_empty_sandbox();
            sandbox.create_file("a.txt", "hello");

            let engine = create_engine(&sandbox);
            let files = [rel("a.txt")];

            engine.hash_files(sandbox.path(), &files).await.unwrap();

            assert_eq!(engine.file_hasher.memoized_count(), 0);

            // Same length, so only the content distinguishes them
            sandbox.create_file("a.txt", "world");

            let changed = engine.hash_files(sandbox.path(), &files).await.unwrap();

            assert_eq!(
                changed[&rel("a.txt")],
                "486ea46224d1bb4fb680f34f7c9ad96a8f24ec88be73ea8e5a6c65260e9cb8a7"
            );
        }

        #[tokio::test]
        async fn rehashes_memoized_files_when_modified() {
            let sandbox = create_empty_sandbox();
            sandbox.create_file("a.txt", "hello");
            backdate(&sandbox.path().join("a.txt"), 60);

            let engine = create_engine(&sandbox);
            let files = [rel("a.txt")];

            let before = engine.hash_files(sandbox.path(), &files).await.unwrap();

            sandbox.create_file("a.txt", "world");

            let after = engine.hash_files(sandbox.path(), &files).await.unwrap();

            assert_ne!(before[&rel("a.txt")], after[&rel("a.txt")]);
        }

        #[tokio::test]
        async fn retries_a_failed_read() {
            let sandbox = create_empty_sandbox();
            sandbox.create_file("a.txt", "hello");
            let path = sandbox.path().join("a.txt");
            backdate(&path, 60);
            let hasher = FileHasher::default();

            // Remove the input between the metadata check and opening it.
            let result = hasher
                .hash_files_with_filter(sandbox.path(), vec![rel("a.txt")], move |_, meta| {
                    assert!(meta.unwrap().is_file());
                    std::fs::remove_file(&path).unwrap();
                    Ok(true)
                })
                .await;
            assert!(result.is_err());
            assert_eq!(hasher.memoized_count(), 0);

            sandbox.create_file("a.txt", "world");
            let hashes = hasher
                .hash_files(sandbox.path(), &[rel("a.txt")])
                .await
                .unwrap();
            assert_eq!(
                hashes[&rel("a.txt")],
                starbase_utils::hash::sha256::from_bytes(b"world")
            );
        }

        #[tokio::test]
        async fn rechecks_an_edit_after_cancelling_a_concurrent_hash() {
            use std::sync::{Arc, Barrier};
            use tokio::sync::Notify;

            let sandbox = create_empty_sandbox();
            sandbox.create_file("a.txt", "hello");
            backdate(&sandbox.path().join("a.txt"), 60);
            let hasher = Arc::new(FileHasher::default());
            let files = [rel("a.txt")];
            let before = hasher.hash_files(sandbox.path(), &files).await.unwrap();

            // A blocking worker may still hold the path lock after the caller
            // is cancelled. Edit the file while it has the old metadata.
            let started = Arc::new(Notify::new());
            let resume = Arc::new(Barrier::new(2));
            let pending = tokio::spawn({
                let hasher = Arc::clone(&hasher);
                let started = Arc::clone(&started);
                let resume = Arc::clone(&resume);
                let root = sandbox.path().to_owned();
                async move {
                    hasher
                        .hash_files_with_filter(&root, vec![rel("a.txt")], move |_, _| {
                            started.notify_one();
                            resume.wait();
                            Ok(true)
                        })
                        .await
                }
            });
            started.notified().await;
            pending.abort();
            let cancelled = pending.await.unwrap_err();
            sandbox.create_file("a.txt", "world");
            resume.wait();
            assert!(cancelled.is_cancelled());

            let after = hasher.hash_files(sandbox.path(), &files).await.unwrap();
            assert_ne!(before, after);
            assert_eq!(
                after[&rel("a.txt")],
                starbase_utils::hash::sha256::from_bytes(b"world")
            );
        }

        #[cfg(unix)]
        #[tokio::test]
        async fn follows_file_symlinks_and_skips_broken_and_directory_links() {
            use std::os::unix::fs::symlink;

            let sandbox = create_empty_sandbox();
            sandbox.create_file("a.txt", "hello");
            symlink("a.txt", sandbox.path().join("link")).unwrap();
            symlink("missing", sandbox.path().join("broken")).unwrap();
            symlink(".", sandbox.path().join("dir")).unwrap();
            let files = [rel("a.txt"), rel("link"), rel("broken"), rel("dir")];
            let hashes = FileHasher::default()
                .hash_files(sandbox.path(), &files)
                .await
                .unwrap();
            assert_eq!(hashes.len(), 2);
            assert_eq!(hashes[&rel("link")], hashes[&rel("a.txt")]);
        }

        #[tokio::test]
        async fn hashes_large_files_across_buffers() {
            let sandbox = create_empty_sandbox();
            let content = "x".repeat(64 * 1024 * 3 + 123);
            sandbox.create_file("big.txt", &content);

            let engine = create_engine(&sandbox);

            let result = engine
                .hash_files(sandbox.path(), &[rel("big.txt")])
                .await
                .unwrap();

            assert_eq!(
                result[&rel("big.txt")],
                starbase_utils::hash::sha256::from_bytes(content.as_bytes())
            );
        }

        #[tokio::test]
        async fn skips_directories() {
            let sandbox = create_empty_sandbox();
            sandbox.create_file("file.txt", "content");
            std::fs::create_dir_all(sandbox.path().join("subdir")).unwrap();

            let engine = create_engine(&sandbox);

            let result = engine
                .hash_files(sandbox.path(), &[rel("file.txt"), rel("subdir")])
                .await
                .unwrap();

            assert_eq!(result.len(), 1);
            assert!(result.contains_key(&rel("file.txt")));
            assert!(!result.contains_key(&rel("subdir")));
        }

        #[tokio::test]
        async fn hashes_files_in_nested_directories() {
            let sandbox = create_empty_sandbox();
            sandbox.create_file("top.txt", "a");
            sandbox.create_file("nested/mid.txt", "b");
            sandbox.create_file("nested/deeper/bottom.txt", "c");

            let engine = create_engine(&sandbox);

            let files = vec![
                rel("top.txt"),
                rel("nested/mid.txt"),
                rel("nested/deeper/bottom.txt"),
            ];
            let result = engine.hash_files(sandbox.path(), &files).await.unwrap();

            assert_eq!(result.len(), 3);
            for path in &files {
                assert!(result.contains_key(path));
            }
        }
    }

    mod clean_stale_cache {
        use super::*;
        use moon_cache_local::{LocalObjectsStorage, LocalStorage};
        use std::path::PathBuf;
        use std::time::{Duration, SystemTime};

        fn create_engine_with_backends(sandbox: &Sandbox) -> CacheEngine {
            let context = CacheContext::new(sandbox.path());
            let mut engine = CacheEngine::new(context.clone()).unwrap();

            engine
                .actions_storage
                .add_local_backend(LocalStorage::new(context.clone(), &context.cache_dir).unwrap());
            engine
                .objects_storage
                .add_local_backend(LocalObjectsStorage::new(context).unwrap());
            engine
        }

        fn object_path(sandbox: &Sandbox, digest: &Digest) -> PathBuf {
            sandbox
                .path()
                .join(".moon/cache/objects")
                .join(digest.hash.prefix())
                .join(digest.hash.suffix())
        }

        fn backdate(path: &std::path::Path, age: Duration) {
            let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
            let then = SystemTime::now() - age;
            file.set_times(
                std::fs::FileTimes::new()
                    .set_modified(then)
                    .set_accessed(then),
            )
            .unwrap();
        }

        fn stale_file(engine: &CacheEngine, name: &str) -> PathBuf {
            let path = engine.cache_dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"old").unwrap();
            backdate(&path, Duration::from_secs(86400 * 14));
            path
        }

        #[tokio::test(start_paused = true)]
        async fn automatic_sweeps_are_hourly_but_locks_and_temp_are_always_cleaned() {
            let sandbox = create_empty_sandbox();
            let engine = create_engine(&sandbox);
            engine.clean_stale_cache_after_run("7 days").await.unwrap();

            let state = stale_file(&engine, "states/task.json");
            let lock = stale_file(&engine, "locks/task.lock");
            let temp = stale_file(&engine, "temp/file");
            tokio::time::advance(Duration::from_secs(3599)).await;
            assert_eq!(
                engine
                    .clean_stale_cache_after_run("168 hours")
                    .await
                    .unwrap(),
                (2, 6)
            );
            assert!(!lock.exists() && !temp.exists());
            assert!(state.exists());

            tokio::time::advance(Duration::from_secs(1)).await;
            assert_eq!(
                engine.clean_stale_cache_after_run("7 days").await.unwrap(),
                (1, 3)
            );
            assert!(!state.exists());
        }

        #[tokio::test(start_paused = true)]
        async fn shorter_lifetimes_take_effect_immediately_and_bound_the_interval() {
            let sandbox = create_empty_sandbox();
            let engine = create_engine(&sandbox);
            engine.clean_stale_cache_after_run("7 days").await.unwrap();
            let state = stale_file(&engine, "states/task.json");
            assert!(
                engine
                    .clean_stale_cache_after_run("not a duration")
                    .await
                    .is_err()
            );
            engine
                .clean_stale_cache_after_run("5 minutes")
                .await
                .unwrap();
            assert!(!state.exists());

            let state = stale_file(&engine, "states/task.json");
            tokio::time::advance(Duration::from_secs(299)).await;
            engine
                .clean_stale_cache_after_run("5 minutes")
                .await
                .unwrap();
            assert!(state.exists());
            tokio::time::advance(Duration::from_secs(1)).await;
            engine
                .clean_stale_cache_after_run("5 minutes")
                .await
                .unwrap();
            assert!(!state.exists());
        }

        #[tokio::test]
        async fn independent_roots_and_size_budgets_trigger_full_sweeps() {
            let a = create_empty_sandbox();
            let b = create_empty_sandbox();
            let first = create_engine(&a);
            let second = create_engine(&b);
            first.clean_stale_cache_after_run("7 days").await.unwrap();
            let state = stale_file(&second, "states/task.json");
            second.clean_stale_cache_after_run("7 days").await.unwrap();
            assert!(!state.exists());

            let mut context = CacheContext::new(a.path());
            std::sync::Arc::make_mut(&mut context.cache_config)
                .cas
                .max_size = Some("1gb".into());
            let limited = CacheEngine::new(context).unwrap();
            for _ in 0..2 {
                let state = stale_file(&limited, "states/task.json");
                limited.clean_stale_cache_after_run("7 days").await.unwrap();
                assert!(!state.exists());
            }
        }

        #[tokio::test]
        async fn retries_after_a_backend_fails_even_if_other_cleanup_succeeded() {
            let sandbox = create_empty_sandbox();
            let engine = create_engine_with_backends(&sandbox);
            let objects = engine.cache_dir.join("objects");
            let saved = engine.cache_dir.join("saved");
            std::fs::rename(&objects, &saved).unwrap();
            std::fs::write(&objects, b"not a directory").unwrap();
            stale_file(&engine, "states/first.json");
            assert_eq!(
                engine.clean_stale_cache_after_run("7 days").await.unwrap(),
                (1, 3)
            );

            std::fs::remove_file(&objects).unwrap();
            std::fs::rename(&saved, &objects).unwrap();
            let next = stale_file(&engine, "states/next.json");
            engine.clean_stale_cache_after_run("7 days").await.unwrap();
            assert!(!next.exists());
        }

        #[test]
        fn overlapping_requests_share_a_sweep_and_retry_an_interrupted_one() {
            // Hold the single blocking thread so the first sweep pauses at
            // manifest eviction, after it has finished scanning state files.
            let runtime = tokio::runtime::Builder::new_current_thread()
                .max_blocking_threads(1)
                .build()
                .unwrap();

            runtime.block_on(async {
                for cancel in [false, true] {
                    let sandbox = create_empty_sandbox();
                    let engine = create_engine_with_backends(&sandbox);
                    let (release, wait) = tokio::sync::oneshot::channel();
                    let blocker = tokio::task::spawn_blocking(move || wait.blocking_recv());
                    let mut first = Box::pin(engine.clean_stale_cache_after_run("7 days"));
                    tokio::select! {
                        biased;
                        _ = &mut first => panic!("sweep finished before manifest eviction"),
                        _ = std::future::ready(()) => {}
                    }

                    let state = stale_file(&engine, "states/next.json");
                    let mut second = Box::pin(engine.clean_stale_cache_after_run("7 days"));
                    tokio::select! {
                        biased;
                        _ = &mut second => panic!("second request did not wait for the sweep"),
                        _ = std::future::ready(()) => {}
                    }
                    assert!(state.exists());
                    if cancel {
                        drop(first);
                        release.send(()).unwrap();
                    } else {
                        release.send(()).unwrap();
                        first.await.unwrap();
                    }
                    blocker.await.unwrap().unwrap();
                    second.await.unwrap();
                    assert_eq!(state.exists(), !cancel);
                }
            });
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn removes_stale_hash_fingerprints() {
            let sandbox = create_empty_sandbox();
            let engine = create_engine_with_backends(&sandbox);

            let stale = engine
                .objects_storage
                .store_hash_fingerprint("task", "stale")
                .await
                .unwrap();
            let fresh = engine
                .objects_storage
                .store_hash_fingerprint("task", "fresh")
                .await
                .unwrap();

            backdate(
                &object_path(&sandbox, &stale),
                Duration::from_secs(86400 * 14),
            );

            let (files_deleted, bytes_saved) =
                engine.clean_stale_cache("7 days", true).await.unwrap();

            assert_eq!(files_deleted, 1);
            assert_eq!(bytes_saved, stale.size as u64);
            assert!(!engine.objects_storage.has_hash_fingerprint(&stale).await);
            assert!(engine.objects_storage.has_hash_fingerprint(&fresh).await);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn keeps_hash_fingerprints_when_not_cleaning_all() {
            // The cleanup that runs after a pipeline only clears stale locks.
            let sandbox = create_empty_sandbox();
            let engine = create_engine_with_backends(&sandbox);

            let stale = engine
                .objects_storage
                .store_hash_fingerprint("task", "stale")
                .await
                .unwrap();

            backdate(
                &object_path(&sandbox, &stale),
                Duration::from_secs(86400 * 14),
            );

            engine.clean_stale_cache("7 days", false).await.unwrap();

            assert!(engine.objects_storage.has_hash_fingerprint(&stale).await);
        }
    }
}
