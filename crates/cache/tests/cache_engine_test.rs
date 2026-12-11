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
    fn returns_default_if_cache_missing() {
        let sandbox = create_empty_sandbox();
        let engine = create_engine(&sandbox);
        let item = engine
            .state
            .load_state::<CommonCacheState>("state.json")
            .unwrap();

        assert_eq!(item.data, CommonCacheState::default());
    }

    #[test]
    fn reads_cache_if_exists() {
        let sandbox = create_empty_sandbox();
        sandbox.create_file(
            ".moon/cache/states/state.json",
            r#"{ "lastHash": "abc123" }"#,
        );

        let engine = create_engine(&sandbox);
        let item = engine
            .state
            .load_state::<CommonCacheState>("state.json")
            .unwrap();

        assert_eq!(
            item.data,
            CommonCacheState {
                last_hash: "abc123".into()
            }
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

        #[cfg(unix)]
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn hashes_many_files_under_low_fd_limit() {
            if std::env::var_os("MOON_TEST_LOW_FD_INNER").is_none() {
                let exe = std::env::current_exe().unwrap();
                let output = std::process::Command::new("sh")
                    .arg("-c")
                    .arg(
                        "ulimit -n 48 && exec \"$1\" --exact cache_engine::hash_files::hashes_many_files_under_low_fd_limit --nocapture",
                    )
                    .arg("--")
                    .arg(&exe)
                    .env("MOON_TEST_LOW_FD_INNER", "1")
                    .output()
                    .unwrap();

                assert!(
                    output.status.success(),
                    "child test failed under low fd limit:\nstdout: {}\nstderr: {}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr),
                );
                return;
            }

            let sandbox = create_empty_sandbox();
            let payload = "x".repeat(64 * 1024);
            let files: Vec<WorkspaceRelativePathBuf> = (0..400)
                .map(|i| {
                    let name = format!("f{i}.txt");
                    sandbox.create_file(&name, format!("{payload}-{i}"));
                    rel(&name)
                })
                .collect();

            let engine = create_engine(&sandbox);
            let (r1, r2, r3, r4) = tokio::join!(
                engine.hash_files(sandbox.path(), &files),
                engine.hash_files(sandbox.path(), &files),
                engine.hash_files(sandbox.path(), &files),
                engine.hash_files(sandbox.path(), &files),
            );

            for result in [r1, r2, r3, r4] {
                assert_eq!(result.unwrap().len(), files.len());
            }
        }
    }
}
