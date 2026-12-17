mod utils;

use moon_blob::Blob;
use moon_cache::CacheMode;
use moon_env_var::GlobalEnvBag;
use moon_hash::{ContentHash, Digest};
use std::fs;
use utils::*;

mod output_archiver {
    use super::*;

    fn setup_state(state: &mut moon_task_runner::TaskRunState) {
        state.digest = Digest::from_bytes(b"hash123").unwrap();
    }

    mod archive {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        #[should_panic(expected = "Task project:file-outputs defines outputs but after being ran")]
        async fn errors_if_outputs_not_created() {
            let container = TaskRunnerContainer::new("archive", "file-outputs").await;
            let archiver = container.create_archiver();
            let state = container.create_state();

            archiver.archive("hash123", &state).await.unwrap();
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_error_if_outputs_not_created_but_marked_as_optional() {
            let container = TaskRunnerContainer::new("archive", "file-outputs-optional").await;
            let archiver = container.create_archiver();
            let mut state = container.create_state();
            setup_state(&mut state);

            let _ = archiver.archive("hash123", &state).await.unwrap();
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_error_if_outputs_not_created_but_marked_as_optional_using_globs() {
            let container = TaskRunnerContainer::new("archive", "glob-outputs-optional").await;
            let archiver = container.create_archiver();
            let mut state = container.create_state();
            setup_state(&mut state);

            let outcome = archiver.archive("hash123", &state).await.unwrap();

            assert_eq!(
                outcome.output_globs_hash,
                Some(ContentHash::hash_bytes("").unwrap().to_string())
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn literal_output_does_not_satisfy_a_required_glob() {
            let container = TaskRunnerContainer::new("archive", "overlapping-outputs").await;
            container.sandbox.create_file("project/required.bin", "");

            let archiver = container.create_archiver();
            assert!(!archiver.has_outputs_been_created().unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn packs_overlapping_outputs_once() {
            let container = TaskRunnerContainer::new("archive", "overlapping-outputs").await;
            container.sandbox.create_file("project/required.bin", "");
            container.sandbox.create_file("project/a.txt", "");
            container.sandbox.create_file("project/b.txt", "");

            assert_eq!(
                container.archive_and_list_paths().await,
                ["project/a.txt", "project/b.txt", "project/required.bin"]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn stores_manifest_in_storage() {
            let container = TaskRunnerContainer::new("archive", "file-outputs").await;
            container.sandbox.create_file("project/file.txt", "");

            let archiver = container.create_archiver();
            let mut state = container.create_state();
            setup_state(&mut state);

            assert!(archiver.archive("hash123", &state).await.unwrap().queued);
            container.flush_storage().await;

            assert!(container.manifest_exists(&state.digest).await);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn stores_output_file_blobs_in_storage() {
            let container = TaskRunnerContainer::new("archive", "file-outputs").await;
            container
                .sandbox
                .create_file("project/file.txt", "contents");

            let archiver = container.create_archiver();
            let mut state = container.create_state();
            setup_state(&mut state);

            archiver.archive("hash123", &state).await.unwrap();
            container.flush_storage().await;

            let blob = Blob::from_bytes(b"contents".to_vec()).unwrap();

            assert!(container.blob_exists(&blob.digest).await);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn stores_the_action_blob_in_storage() {
            // The action digest addresses moon's hash fingerprint,
            // which lives in the local CAS and must be uploaded alongside the
            // outputs so an RE-compliant backend can resolve the action result.
            let container = TaskRunnerContainer::new("archive", "file-outputs").await;
            container.sandbox.create_file("project/file.txt", "");

            // Stand in for the fingerprint that hashing stores into the local
            // CAS, and point the action digest at it.
            let digest = container.seed_blob(b"[\"hash123\"]").await;

            let archiver = container.create_archiver();
            let mut state = container.create_state();
            state.digest = digest.clone();

            archiver.archive("hash123", &state).await.unwrap();
            container.flush_storage().await;

            assert!(
                container.blob_exists(&digest).await,
                "the action blob must be uploaded alongside the outputs"
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn skips_the_action_blob_when_the_fingerprint_is_missing() {
            // With no fingerprint in the local CAS there is no action blob to
            // upload; archiving must still succeed and store the manifest.
            let container = TaskRunnerContainer::new("archive", "file-outputs").await;
            container.sandbox.create_file("project/file.txt", "");

            let archiver = container.create_archiver();
            let mut state = container.create_state();
            setup_state(&mut state);

            archiver.archive("hash123", &state).await.unwrap();
            container.flush_storage().await;

            assert!(
                !container.blob_exists(&state.digest).await,
                "no action blob is uploaded when the fingerprint is absent"
            );
            assert!(
                container.manifest_exists(&state.digest).await,
                "the manifest is still stored"
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_store_if_cache_disabled() {
            let container = TaskRunnerContainer::new("archive", "file-outputs").await;
            container.sandbox.create_file("project/file.txt", "");

            container
                .app_context
                .cache_engine
                .force_mode(CacheMode::Off);

            let archiver = container.create_archiver();
            let mut state = container.create_state();
            setup_state(&mut state);

            assert!(!archiver.archive("hash123", &state).await.unwrap().queued);

            assert!(!container.manifest_exists(&state.digest).await);

            GlobalEnvBag::instance().remove("MOON_CACHE");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_store_if_cache_read_only() {
            let container = TaskRunnerContainer::new("archive", "file-outputs").await;
            container.sandbox.create_file("project/file.txt", "");

            container
                .app_context
                .cache_engine
                .force_mode(CacheMode::Read);

            let archiver = container.create_archiver();
            let mut state = container.create_state();
            setup_state(&mut state);

            assert!(!archiver.archive("hash123", &state).await.unwrap().queued);

            assert!(!container.manifest_exists(&state.digest).await);

            GlobalEnvBag::instance().remove("MOON_CACHE");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn dedupes_blobs_for_files_with_same_content() {
            // Multiple output files sharing identical content should share a
            // single CAS blob (content-addressed). Regression coverage for
            // the duplicate-digest path that broke remote hydration: any code
            // that iterates output digests must tolerate repeats.
            let container = TaskRunnerContainer::new("archive", "output-many-files").await;
            container.sandbox.create_file("project/a.txt", "shared");
            container.sandbox.create_file("project/b.txt", "shared");
            container.sandbox.create_file("project/c.txt", "shared");

            let archiver = container.create_archiver();
            let mut state = container.create_state();
            setup_state(&mut state);

            assert!(archiver.archive("hash123", &state).await.unwrap().queued);
            container.flush_storage().await;

            // The shared content lives at exactly one CAS hash.
            let shared = Blob::from_bytes(b"shared".to_vec()).unwrap();

            assert!(container.blob_exists(&shared.digest).await);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn empty_files_share_the_empty_blob() {
            // Empty files all hash to e3b0c4… ; verify the empty blob lands
            // in CAS exactly once even when multiple files are empty.
            let container = TaskRunnerContainer::new("archive", "output-many-files").await;
            container.sandbox.create_file("project/a.txt", "");
            container.sandbox.create_file("project/b.txt", "");
            container.sandbox.create_file("project/c.txt", "");

            let archiver = container.create_archiver();
            let mut state = container.create_state();
            setup_state(&mut state);

            assert!(archiver.archive("hash123", &state).await.unwrap().queued);
            container.flush_storage().await;

            let empty = Blob::from_bytes(vec![]).unwrap();

            assert!(container.blob_exists(&empty.digest).await);
        }

        #[cfg(unix)]
        #[tokio::test(flavor = "multi_thread")]
        async fn falls_back_to_in_process_if_daemon_rpc_fails() {
            // The task passed, so a daemon that went away, or rejected the
            // request, must not fail it; the outputs are archived in-process
            let container = TaskRunnerContainer::new("archive", "file-outputs").await;
            container
                .sandbox
                .create_file("project/file.txt", "contents");

            let client = container.create_unreachable_daemon_client().await;
            let archiver = container.create_archiver_with_daemon(client);
            let mut state = container.create_state();
            setup_state(&mut state);

            assert!(archiver.archive("hash123", &state).await.unwrap().queued);
            container.flush_storage().await;

            let blob = Blob::from_bytes(b"contents".to_vec()).unwrap();

            assert!(container.manifest_exists(&state.digest).await);
            assert!(container.blob_exists(&blob.digest).await);
        }
    }

    mod manifest_files {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_output_files() {
            let container = TaskRunnerContainer::new("archive", "file-outputs").await;
            container.sandbox.create_file("project/file.txt", "");

            assert_eq!(
                container.archive_and_list_paths().await,
                ["project/file.txt"]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_output_globs() {
            let container = TaskRunnerContainer::new("archive", "glob-outputs").await;
            container.sandbox.create_file("project/one.txt", "");
            container.sandbox.create_file("project/two.txt", "");
            container.sandbox.create_file("project/three.txt", "");

            assert_eq!(
                container.archive_and_list_paths().await,
                ["project/one.txt", "project/three.txt", "project/two.txt"]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_ignore_output_files_with_negation() {
            let container = TaskRunnerContainer::new("archive", "file-outputs-negated").await;
            container.sandbox.create_file("project/a.txt", "");
            container.sandbox.create_file("project/b.txt", "");
            container.sandbox.create_file("project/c.txt", "");

            assert_eq!(
                container.archive_and_list_paths().await,
                ["project/a.txt", "project/c.txt"]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_ignore_output_globs_with_negation() {
            let container = TaskRunnerContainer::new("archive", "glob-outputs-negated").await;
            container.sandbox.create_file("project/a.txt", "");
            container.sandbox.create_file("project/b.txt", "");
            container.sandbox.create_file("project/c.txt", "");

            assert_eq!(
                container.archive_and_list_paths().await,
                ["project/a.txt", "project/c.txt"]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn caches_one_file() {
            let container = TaskRunnerContainer::new("archive", "output-one-file").await;
            container.sandbox.create_file("project/file.txt", "");

            assert_eq!(
                container.archive_and_list_paths().await,
                ["project/file.txt"]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn caches_many_files() {
            let container = TaskRunnerContainer::new("archive", "output-many-files").await;
            container.sandbox.create_file("project/a.txt", "");
            container.sandbox.create_file("project/b.txt", "");
            container.sandbox.create_file("project/c.txt", "");

            assert_eq!(
                container.archive_and_list_paths().await,
                ["project/a.txt", "project/b.txt", "project/c.txt"]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn caches_one_directory() {
            let container = TaskRunnerContainer::new("archive", "output-one-dir").await;
            container.sandbox.create_file("project/dir/file.txt", "");

            assert_eq!(
                container.archive_and_list_paths().await,
                ["project/dir/file.txt"]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn caches_many_directories() {
            let container = TaskRunnerContainer::new("archive", "output-many-dirs").await;
            container.sandbox.create_file("project/a/file.txt", "");
            container.sandbox.create_file("project/b/file.txt", "");
            container.sandbox.create_file("project/c/file.txt", "");

            assert_eq!(
                container.archive_and_list_paths().await,
                [
                    "project/a/file.txt",
                    "project/b/file.txt",
                    "project/c/file.txt"
                ]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn caches_file_and_directory() {
            let container = TaskRunnerContainer::new("archive", "output-file-and-dir").await;
            container.sandbox.create_file("project/file.txt", "");
            container.sandbox.create_file("project/dir/file.txt", "");

            assert_eq!(
                container.archive_and_list_paths().await,
                ["project/dir/file.txt", "project/file.txt"]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn caches_files_from_workspace() {
            let container = TaskRunnerContainer::new("archive", "output-workspace").await;
            container.sandbox.create_file("root.txt", "");
            container.sandbox.create_file("shared/a.txt", "");
            container.sandbox.create_file("shared/z.txt", "");

            assert_eq!(
                container.archive_and_list_paths().await,
                ["root.txt", "shared/a.txt", "shared/z.txt"]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn caches_files_from_workspace_and_project() {
            let container =
                TaskRunnerContainer::new("archive", "output-workspace-and-project").await;
            container.sandbox.create_file("root.txt", "");
            container.sandbox.create_file("project/file.txt", "");

            assert_eq!(
                container.archive_and_list_paths().await,
                ["project/file.txt", "root.txt"]
            );
        }
    }

    mod has_outputs {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_false_if_no_files() {
            let container = TaskRunnerContainer::new("archive", "file-outputs").await;
            let archiver = container.create_archiver();

            assert!(!archiver.has_outputs_been_created().unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_true_if_files() {
            let container = TaskRunnerContainer::new("archive", "file-outputs").await;
            container.sandbox.create_file("project/file.txt", "");

            let archiver = container.create_archiver();

            assert!(archiver.has_outputs_been_created().unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_false_if_no_globs() {
            let container = TaskRunnerContainer::new("archive", "glob-outputs").await;
            let archiver = container.create_archiver();

            assert!(!archiver.has_outputs_been_created().unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_true_if_globs() {
            let container = TaskRunnerContainer::new("archive", "glob-outputs").await;
            container.sandbox.create_file("project/file.txt", "");

            let archiver = container.create_archiver();

            assert!(archiver.has_outputs_been_created().unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_true_if_only_negated_globs() {
            let container = TaskRunnerContainer::new("archive", "negated-outputs-only").await;
            container.sandbox.create_file("project/file.txt", "");

            let archiver = container.create_archiver();

            assert!(archiver.has_outputs_been_created().unwrap());
        }
    }

    mod has_previous_outputs {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_false_if_no_files() {
            let container = TaskRunnerContainer::new("archive", "file-outputs").await;
            let archiver = container.create_archiver();

            assert!(!archiver.has_previous_outputs_been_created("").unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_true_if_files() {
            let container = TaskRunnerContainer::new("archive", "file-outputs").await;
            container.sandbox.create_file("project/file.txt", "");

            let archiver = container.create_archiver();

            // No globs, so the previous hash is irrelevant
            assert!(archiver.has_previous_outputs_been_created("").unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_true_if_only_negated_globs() {
            let container = TaskRunnerContainer::new("archive", "negated-outputs-only").await;
            container.sandbox.create_file("project/file.txt", "");

            let archiver = container.create_archiver();

            assert!(archiver.has_previous_outputs_been_created("").unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_false_if_globs_without_previous_hash() {
            let container = TaskRunnerContainer::new("archive", "glob-outputs").await;
            container.sandbox.create_file("project/file.txt", "");

            let archiver = container.create_archiver();

            assert!(!archiver.has_previous_outputs_been_created("").unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_false_if_globs_dont_match_previous_hash() {
            let container = TaskRunnerContainer::new("archive", "glob-outputs").await;
            container.sandbox.create_file("project/file.txt", "");

            let archiver = container.create_archiver();

            assert!(
                !archiver
                    .has_previous_outputs_been_created("hash123")
                    .unwrap()
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_true_if_globs_match_previous_hash() {
            let container = TaskRunnerContainer::new("archive", "glob-outputs").await;
            container.sandbox.create_file("project/a.txt", "");
            container.sandbox.create_file("project/b.txt", "");

            let archiver = container.create_archiver();
            let hash = archiver.hash_output_globs().unwrap().unwrap();

            assert!(archiver.has_previous_outputs_been_created(&hash).unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_false_if_glob_file_was_removed() {
            let container = TaskRunnerContainer::new("archive", "glob-outputs").await;
            container.sandbox.create_file("project/a.txt", "");
            container.sandbox.create_file("project/b.txt", "");

            let archiver = container.create_archiver();
            let hash = archiver.hash_output_globs().unwrap().unwrap();

            fs::remove_file(container.sandbox.path().join("project/b.txt")).unwrap();

            assert!(!archiver.has_previous_outputs_been_created(&hash).unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_false_if_glob_file_was_added() {
            let container = TaskRunnerContainer::new("archive", "glob-outputs").await;
            container.sandbox.create_file("project/a.txt", "");

            let archiver = container.create_archiver();
            let hash = archiver.hash_output_globs().unwrap().unwrap();

            container.sandbox.create_file("project/b.txt", "");

            assert!(!archiver.has_previous_outputs_been_created(&hash).unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_true_if_glob_file_was_modified() {
            let container = TaskRunnerContainer::new("archive", "glob-outputs").await;
            container.sandbox.create_file("project/a.txt", "");

            let archiver = container.create_archiver();
            let hash = archiver.hash_output_globs().unwrap().unwrap();

            // Only existence is verified, the same as literal paths
            container.sandbox.create_file("project/a.txt", "modified");

            assert!(archiver.has_previous_outputs_been_created(&hash).unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_false_if_globs_match_but_literal_path_missing() {
            let container = TaskRunnerContainer::new("archive", "output-many-dirs").await;
            container.sandbox.create_file("project/a/file.txt", "");
            container.sandbox.create_file("project/b/file.txt", "");
            container.sandbox.create_file("project/c/file.txt", "");

            let archiver = container.create_archiver();
            let hash = archiver.hash_output_globs().unwrap().unwrap();

            assert!(archiver.has_previous_outputs_been_created(&hash).unwrap());

            fs::remove_dir_all(container.sandbox.path().join("project/a")).unwrap();

            assert!(!archiver.has_previous_outputs_been_created(&hash).unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_false_if_optional_file_without_previous_hash() {
            let container = TaskRunnerContainer::new("archive", "file-outputs-optional").await;
            container.sandbox.create_file("project/file.txt", "");

            let archiver = container.create_archiver();

            assert!(!archiver.has_previous_outputs_been_created("").unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_true_if_optional_file_was_never_created() {
            let container = TaskRunnerContainer::new("archive", "file-outputs-optional").await;
            let archiver = container.create_archiver();
            let hash = archiver.hash_output_globs().unwrap().unwrap();

            assert!(archiver.has_previous_outputs_been_created(&hash).unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_true_if_optional_file_still_exists() {
            let container = TaskRunnerContainer::new("archive", "file-outputs-optional").await;
            container.sandbox.create_file("project/file.txt", "");

            let archiver = container.create_archiver();
            let hash = archiver.hash_output_globs().unwrap().unwrap();

            assert!(archiver.has_previous_outputs_been_created(&hash).unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_false_if_optional_file_was_removed() {
            let container = TaskRunnerContainer::new("archive", "file-outputs-optional").await;
            container.sandbox.create_file("project/file.txt", "");

            let archiver = container.create_archiver();
            let hash = archiver.hash_output_globs().unwrap().unwrap();

            fs::remove_file(container.sandbox.path().join("project/file.txt")).unwrap();

            assert!(!archiver.has_previous_outputs_been_created(&hash).unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_false_if_optional_file_was_added() {
            let container = TaskRunnerContainer::new("archive", "file-outputs-optional").await;
            let archiver = container.create_archiver();
            let hash = archiver.hash_output_globs().unwrap().unwrap();

            container.sandbox.create_file("project/file.txt", "");

            assert!(!archiver.has_previous_outputs_been_created(&hash).unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_false_if_globs_match_but_optional_file_removed() {
            let container =
                TaskRunnerContainer::new("archive", "glob-outputs-with-optional-file").await;
            container.sandbox.create_file("project/a.txt", "");
            container.sandbox.create_file("project/dist/file.bin", "");

            let archiver = container.create_archiver();
            let hash = archiver.hash_output_globs().unwrap().unwrap();

            assert!(archiver.has_previous_outputs_been_created(&hash).unwrap());

            fs::remove_file(container.sandbox.path().join("project/dist/file.bin")).unwrap();

            assert!(!archiver.has_previous_outputs_been_created(&hash).unwrap());
        }
    }

    mod hash_output_globs {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_none_if_no_globs() {
            let container = TaskRunnerContainer::new("archive", "file-outputs").await;
            container.sandbox.create_file("project/file.txt", "");

            let archiver = container.create_archiver();

            assert!(archiver.hash_output_globs().unwrap().is_none());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_none_if_only_negated_globs() {
            let container = TaskRunnerContainer::new("archive", "negated-outputs-only").await;
            container.sandbox.create_file("project/file.txt", "");

            let archiver = container.create_archiver();

            assert!(archiver.hash_output_globs().unwrap().is_none());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_some_if_globs_match_nothing() {
            let container = TaskRunnerContainer::new("archive", "glob-outputs").await;
            let archiver = container.create_archiver();

            assert!(archiver.hash_output_globs().unwrap().is_some());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn is_stable_and_changes_with_matched_files() {
            let container = TaskRunnerContainer::new("archive", "glob-outputs").await;
            container.sandbox.create_file("project/a.txt", "");

            let archiver = container.create_archiver();
            let hash1 = archiver.hash_output_globs().unwrap().unwrap();

            assert_eq!(hash1, archiver.hash_output_globs().unwrap().unwrap());

            container.sandbox.create_file("project/b.txt", "");

            let hash2 = archiver.hash_output_globs().unwrap().unwrap();

            assert_ne!(hash1, hash2);

            fs::remove_file(container.sandbox.path().join("project/b.txt")).unwrap();

            assert_eq!(hash1, archiver.hash_output_globs().unwrap().unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn ignores_files_matched_by_negated_globs() {
            let container = TaskRunnerContainer::new("archive", "glob-outputs-negated").await;
            container.sandbox.create_file("project/a.txt", "");

            let archiver = container.create_archiver();
            let hash1 = archiver.hash_output_globs().unwrap().unwrap();

            // Negated
            container.sandbox.create_file("project/b.txt", "");

            assert_eq!(hash1, archiver.hash_output_globs().unwrap().unwrap());

            container.sandbox.create_file("project/c.txt", "");

            assert_ne!(hash1, archiver.hash_output_globs().unwrap().unwrap());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_some_if_only_optional_files() {
            let container = TaskRunnerContainer::new("archive", "file-outputs-optional").await;
            let archiver = container.create_archiver();

            assert!(archiver.hash_output_globs().unwrap().is_some());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn changes_with_existing_optional_files() {
            let container =
                TaskRunnerContainer::new("archive", "glob-outputs-with-optional-file").await;
            container.sandbox.create_file("project/a.txt", "");

            let archiver = container.create_archiver();
            let hash1 = archiver.hash_output_globs().unwrap().unwrap();

            container.sandbox.create_file("project/dist/file.bin", "");

            let hash2 = archiver.hash_output_globs().unwrap().unwrap();

            assert_ne!(hash1, hash2);

            // Only existence is verified
            container
                .sandbox
                .create_file("project/dist/file.bin", "modified");

            assert_eq!(hash2, archiver.hash_output_globs().unwrap().unwrap());

            fs::remove_file(container.sandbox.path().join("project/dist/file.bin")).unwrap();

            assert_eq!(hash1, archiver.hash_output_globs().unwrap().unwrap());
        }
    }
}
