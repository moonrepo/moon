use moon_common::Id;
use moon_common::path::{WorkspaceRelativePath, WorkspaceRelativePathBuf};
use moon_config::Output;
use moon_task::{Target, Task, TaskFileInput, TaskFileOutput, TaskGlobInput, TaskGlobOutput};
use rustc_hash::FxHashMap;
use starbase_sandbox::create_sandbox;

mod task {
    use super::*;

    #[test]
    fn gets_all_input_files() {
        let sandbox = create_sandbox("files");

        let task = Task {
            input_files: FxHashMap::from_iter([(
                WorkspaceRelativePathBuf::from("c.jsx"),
                TaskFileInput::default(),
            )]),
            input_globs: FxHashMap::from_iter([(
                WorkspaceRelativePathBuf::from("*.js"),
                TaskGlobInput::default(),
            )]),
            ..Default::default()
        };

        let files = task.get_input_files(sandbox.path()).unwrap();

        assert_eq!(files.len(), 3);
        assert!(files.contains(&sandbox.path().join("a.js")));
        assert!(files.contains(&sandbox.path().join("b.js")));
        assert!(files.contains(&sandbox.path().join("c.jsx")));
        assert!(!files.contains(&sandbox.path().join("d.rs")));
    }

    #[test]
    fn filters_out_nonexistent_files() {
        let sandbox = create_sandbox("files");

        let task = Task {
            input_files: FxHashMap::from_iter([(
                WorkspaceRelativePathBuf::from("nonexistent.jsx"),
                TaskFileInput::default(),
            )]),
            input_globs: FxHashMap::from_iter([(
                WorkspaceRelativePathBuf::from("*.py"),
                TaskGlobInput::default(),
            )]),
            ..Default::default()
        };

        let files = task.get_input_files(sandbox.path()).unwrap();

        assert_eq!(files.len(), 0);
    }

    #[test]
    fn filters_out_affected_only_input_files() {
        let sandbox = create_sandbox("files");

        let task = Task {
            input_files: FxHashMap::from_iter([(
                WorkspaceRelativePathBuf::from("c.jsx"),
                TaskFileInput {
                    affected_only: true,
                    ..Default::default()
                },
            )]),
            input_globs: FxHashMap::from_iter([
                (
                    WorkspaceRelativePathBuf::from("a.*"),
                    TaskGlobInput::default(),
                ),
                (
                    WorkspaceRelativePathBuf::from("*.rs"),
                    TaskGlobInput {
                        affected_only: true,
                        ..Default::default()
                    },
                ),
            ]),
            ..Default::default()
        };

        let files = task.get_input_files(sandbox.path()).unwrap();

        assert_eq!(files, vec![sandbox.path().join("a.js")]);
    }

    mod create_globset {
        use super::*;
        use std::sync::Arc;

        fn create_task(inputs: &[&str], outputs: &[&str]) -> Task {
            Task {
                input_globs: inputs
                    .iter()
                    .map(|glob| {
                        (
                            WorkspaceRelativePathBuf::from(*glob),
                            TaskGlobInput::default(),
                        )
                    })
                    .collect(),
                output_globs: outputs
                    .iter()
                    .map(|glob| {
                        (
                            WorkspaceRelativePathBuf::from(*glob),
                            TaskGlobOutput::default(),
                        )
                    })
                    .collect(),
                ..Default::default()
            }
        }

        #[test]
        fn shares_compiled_sets_with_the_same_patterns() {
            let a = create_task(&["src/**/*", "*.json"], &["dist/**/*"])
                .create_globset()
                .unwrap();
            let b = create_task(&["*.json", "src/**/*"], &["dist/**/*"])
                .create_globset()
                .unwrap();

            assert!(Arc::ptr_eq(&a, &b));
            assert!(a.matches("src/index.ts"));
            assert!(a.matches("package.json"));
            assert!(!a.matches("dist/index.js"));
            assert!(!a.matches("other/file.ts"));
        }

        #[test]
        fn doesnt_share_compiled_sets_with_different_patterns() {
            let a = create_task(&["src/**/*"], &[]).create_globset().unwrap();
            let b = create_task(&["src/**/*"], &["dist/**/*"])
                .create_globset()
                .unwrap();
            let c = create_task(&["lib/**/*"], &[]).create_globset().unwrap();

            assert!(!Arc::ptr_eq(&a, &b));
            assert!(!Arc::ptr_eq(&a, &c));
            assert!(!Arc::ptr_eq(&b, &c));
        }

        #[test]
        fn can_exclude_affected_only_inputs() {
            let mut task = create_task(&["src/**/*"], &[]);

            task.input_globs.insert(
                WorkspaceRelativePathBuf::from("*.json"),
                TaskGlobInput {
                    affected_only: true,
                    ..Default::default()
                },
            );

            let all = task.create_globset().unwrap();
            let globset = task.create_globset_without_affected_only().unwrap();

            assert!(all.matches("package.json"));
            assert!(globset.matches("src/index.ts"));
            assert!(!globset.matches("package.json"));
        }

        #[test]
        fn treats_negated_inputs_as_negations() {
            let globset = create_task(&["src/**/*", "!src/**/*.test.ts"], &[])
                .create_globset()
                .unwrap();

            assert!(globset.matches("src/index.ts"));
            assert!(!globset.matches("src/index.test.ts"));
        }

        // A project in `packages/[lib]` has its source escaped, otherwise
        // `[lib]` is a character class that matches `packages/l` and others
        #[test]
        fn matches_with_escaped_globs() {
            let mut task = create_task(&[], &[]);

            for affected_only in [false, true] {
                let dir = if affected_only { "tests" } else { "src" };

                task.input_globs.insert(
                    WorkspaceRelativePathBuf::from(format!("packages/[lib]/{dir}/**/*")),
                    TaskGlobInput {
                        affected_only,
                        escaped: Some(WorkspaceRelativePathBuf::from(format!(
                            "packages/\\[lib\\]/{dir}/**/*"
                        ))),
                        ..Default::default()
                    },
                );
            }

            let all = task.create_globset().unwrap();
            let globset = task.create_globset_without_affected_only().unwrap();

            assert!(all.matches("packages/[lib]/src/index.ts"));
            assert!(all.matches("packages/[lib]/tests/index.ts"));
            assert!(!all.matches("packages/l/src/index.ts"));
            assert!(globset.matches("packages/[lib]/src/index.ts"));
            assert!(!globset.matches("packages/[lib]/tests/index.ts"));
            assert!(!globset.matches("packages/l/src/index.ts"));
        }
    }

    mod get_affected_files {
        use super::*;
        use rustc_hash::FxHashSet;

        fn create_changed_files(files: &[&str]) -> FxHashSet<WorkspaceRelativePathBuf> {
            files
                .iter()
                .map(|file| WorkspaceRelativePathBuf::from(*file))
                .collect()
        }

        #[test]
        fn matches_input_files() {
            let sandbox = create_sandbox("files");
            let root = sandbox.path();

            let task = Task {
                input_files: FxHashMap::from_iter([(
                    WorkspaceRelativePathBuf::from("c.jsx"),
                    TaskFileInput::default(),
                )]),
                ..Default::default()
            };

            let files = task
                .get_affected_files(root, &create_changed_files(&["a.js", "c.jsx"]))
                .unwrap();

            assert_eq!(files, vec![root.join("c.jsx")]);
        }

        #[test]
        fn matches_input_globs() {
            let sandbox = create_sandbox("files");
            let root = sandbox.path();

            let task = Task {
                input_globs: FxHashMap::from_iter([(
                    WorkspaceRelativePathBuf::from("*.js"),
                    TaskGlobInput::default(),
                )]),
                ..Default::default()
            };

            let mut files = task
                .get_affected_files(root, &create_changed_files(&["a.js", "b.js", "c.jsx"]))
                .unwrap();
            files.sort();

            assert_eq!(files, vec![root.join("a.js"), root.join("b.js")]);
        }

        #[test]
        fn excludes_deleted_files() {
            let sandbox = create_sandbox("files");
            let root = sandbox.path();

            let task = Task {
                input_files: FxHashMap::from_iter([
                    (
                        WorkspaceRelativePathBuf::from("c.jsx"),
                        TaskFileInput::default(),
                    ),
                    (
                        WorkspaceRelativePathBuf::from("deleted.jsx"),
                        TaskFileInput::default(),
                    ),
                ]),
                input_globs: FxHashMap::from_iter([(
                    WorkspaceRelativePathBuf::from("*.js"),
                    TaskGlobInput::default(),
                )]),
                ..Default::default()
            };

            let mut files = task
                .get_affected_files(
                    root,
                    &create_changed_files(&["a.js", "deleted.js", "c.jsx", "deleted.jsx"]),
                )
                .unwrap();
            files.sort();

            assert_eq!(files, vec![root.join("a.js"), root.join("c.jsx")]);
        }

        #[test]
        fn doesnt_match_affected_only_inputs() {
            let sandbox = create_sandbox("files");
            let root = sandbox.path();

            let task = Task {
                input_files: FxHashMap::from_iter([(
                    WorkspaceRelativePathBuf::from("c.jsx"),
                    TaskFileInput {
                        affected_only: true,
                        ..Default::default()
                    },
                )]),
                input_globs: FxHashMap::from_iter([(
                    WorkspaceRelativePathBuf::from("*.js"),
                    TaskGlobInput {
                        affected_only: true,
                        ..Default::default()
                    },
                )]),
                ..Default::default()
            };

            let files = task
                .get_affected_files(root, &create_changed_files(&["a.js", "c.jsx"]))
                .unwrap();

            assert!(files.is_empty());
        }

        #[test]
        fn matches_nothing_without_inputs() {
            let sandbox = create_sandbox("files");
            let root = sandbox.path();

            // Output globs only negate, they never match
            let task = Task {
                output_globs: FxHashMap::from_iter([(
                    WorkspaceRelativePathBuf::from("*.js"),
                    TaskGlobOutput::default(),
                )]),
                ..Default::default()
            };

            let files = task
                .get_affected_files(root, &create_changed_files(&["a.js", "c.jsx"]))
                .unwrap();

            assert!(files.is_empty());
        }
    }

    mod has_outputs {
        use super::*;

        #[test]
        fn false_when_no_outputs() {
            let task = Task::default();

            assert!(!task.has_outputs());
        }

        // The raw `outputs` config is populated at build time, while
        // `output_files`/`output_globs` only exist after expansion. A task
        // depending on a build task is resolved before expansion, so
        // `has_outputs` must account for the unexpanded form.
        #[test]
        fn true_when_only_unexpanded_outputs() {
            let task = Task {
                outputs: vec![Output::parse("build").unwrap()],
                ..Default::default()
            };

            assert!(task.has_outputs());
        }

        #[test]
        fn true_when_expanded_output_files() {
            let task = Task {
                output_files: FxHashMap::from_iter([(
                    WorkspaceRelativePathBuf::from("build"),
                    TaskFileOutput::default(),
                )]),
                ..Default::default()
            };

            assert!(task.has_outputs());
        }

        #[test]
        fn true_when_expanded_output_globs() {
            let task = Task {
                output_globs: FxHashMap::from_iter([(
                    WorkspaceRelativePathBuf::from("build/*"),
                    TaskGlobOutput::default(),
                )]),
                ..Default::default()
            };

            assert!(task.has_outputs());
        }
    }

    mod output_paths {
        use super::*;
        use starbase_sandbox::create_empty_sandbox;

        fn create_task() -> Task {
            Task {
                output_files: FxHashMap::from_iter([
                    (
                        WorkspaceRelativePathBuf::from("app/out.txt"),
                        TaskFileOutput::default(),
                    ),
                    (
                        WorkspaceRelativePathBuf::from("app/dist"),
                        TaskFileOutput::default(),
                    ),
                ]),
                output_globs: FxHashMap::from_iter([
                    (
                        WorkspaceRelativePathBuf::from("app/gen/*.js"),
                        TaskGlobOutput::default(),
                    ),
                    (
                        WorkspaceRelativePathBuf::from("!app/gen/keep.js"),
                        TaskGlobOutput::default(),
                    ),
                ]),
                ..Default::default()
            }
        }

        #[test]
        fn matches_files_dirs_and_globs() {
            let task = create_task();

            for path in ["app/out.txt", "app/dist", "app/dist/a/b.js", "app/gen/a.js"] {
                assert!(
                    task.is_output_path(WorkspaceRelativePath::new(path))
                        .unwrap(),
                    "{path}"
                );
            }

            for path in [
                "out.txt",
                "app/out.txt.bak",
                "app/dist-other/a.js",
                "app/gen/a.css",
                "app/gen/keep.js",
                "other/dist/a.js",
            ] {
                assert!(
                    !task
                        .is_output_path(WorkspaceRelativePath::new(path))
                        .unwrap(),
                    "{path}"
                );
            }
        }

        #[test]
        fn doesnt_match_without_outputs() {
            assert!(
                !Task::default()
                    .is_output_path(WorkspaceRelativePath::new("app"))
                    .unwrap()
            );
        }

        #[test]
        fn only_deletes_outputs() {
            let sandbox = create_empty_sandbox();

            for path in [
                "app/out.txt",
                "app/dist/a/b.js",
                "app/gen/a.js",
                "app/gen/a.css",
                "app/gen/keep.js",
                "app/src/index.js",
            ] {
                sandbox.create_file(path, "");
            }

            create_task().delete_output_files(sandbox.path()).unwrap();

            for path in ["app/out.txt", "app/dist", "app/gen/a.js"] {
                assert!(!sandbox.path().join(path).exists(), "{path}");
            }

            for path in ["app/gen/a.css", "app/gen/keep.js", "app/src/index.js"] {
                assert!(sandbox.path().join(path).exists(), "{path}");
            }
        }
    }
}

mod task_serde {
    use super::*;

    fn round_trip<T: serde::Serialize + serde::de::DeserializeOwned>(value: &T) -> (String, T) {
        let json = serde_json::to_string(value).unwrap();
        let value = serde_json::from_str(&json).unwrap();

        (json, value)
    }

    fn create_task() -> Task {
        Task {
            id: Id::raw("task"),
            target: Target::parse("project:task").unwrap(),
            ..Default::default()
        }
    }

    #[test]
    fn round_trips_defaults() {
        let task = create_task();

        assert_eq!(round_trip(&task).1, task);
    }

    #[test]
    fn round_trips_empty_toolchains() {
        // The default includes the system toolchain
        let task = Task {
            toolchains: vec![],
            ..create_task()
        };

        assert_eq!(round_trip(&task).1, task);

        let task = Task {
            toolchains: vec![Id::raw("node")],
            ..create_task()
        };

        assert_eq!(round_trip(&task).1, task);
    }

    #[test]
    fn round_trips_glob_input_cache() {
        // Cached by default
        let (json, input) = round_trip(&TaskGlobInput::default());

        assert_eq!(json, "{}");
        assert!(input.cache);

        let (json, input) = round_trip(&TaskGlobInput {
            cache: false,
            ..Default::default()
        });

        assert_eq!(json, r#"{"cache":false}"#);
        assert!(!input.cache);
    }

    #[test]
    fn round_trips_inputs_affected_only() {
        let (json, input) = round_trip(&TaskFileInput {
            affected_only: true,
            ..Default::default()
        });

        assert_eq!(json, r#"{"affectedOnly":true}"#);
        assert!(input.affected_only);

        let (json, input) = round_trip(&TaskGlobInput {
            affected_only: true,
            ..Default::default()
        });

        assert_eq!(json, r#"{"affectedOnly":true}"#);
        assert!(input.affected_only);
    }

    #[test]
    fn round_trips_file_output_optional() {
        let (json, output) = round_trip(&TaskFileOutput::default());

        assert_eq!(json, "{}");
        assert!(!output.optional);

        let (json, output) = round_trip(&TaskFileOutput { optional: true });

        assert_eq!(json, r#"{"optional":true}"#);
        assert!(output.optional);
    }
}
