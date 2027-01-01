use moon_app_context::AppContext;
use moon_common::path::WorkspaceRelativePathBuf;
use moon_config::{GlobPath, HasherConfig, HasherWalkStrategy, PortablePath};
use moon_project::Project;
use moon_task::Task;
use moon_task_hasher::{TaskFingerprint, TaskHasher};
use moon_test_utils::{WorkspaceGraph, WorkspaceMocker};
use starbase_sandbox::{Sandbox, create_sandbox};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

fn create_out_files(project_root: &Path) {
    let out_dir = project_root.join("out");

    fs::create_dir_all(&out_dir).unwrap();

    for i in 1..=5 {
        fs::write(out_dir.join(i.to_string()), i.to_string()).unwrap();
    }
}

fn create_hasher_configs() -> (HasherConfig, HasherConfig) {
    (
        HasherConfig {
            walk_strategy: HasherWalkStrategy::Vcs,
            ..HasherConfig::default()
        },
        HasherConfig {
            walk_strategy: HasherWalkStrategy::Glob,
            ..HasherConfig::default()
        },
    )
}

async fn mock_workspace(workspace_root: &Path) -> (WorkspaceGraph, AppContext) {
    create_out_files(workspace_root);

    let mock = WorkspaceMocker::new(workspace_root)
        .load_default_configs()
        .with_default_projects()
        .with_all_toolchains()
        .with_inherited_tasks()
        .with_global_envs();

    (mock.mock_workspace_graph().await, mock.mock_app_context())
}

async fn generate_hash<'a>(
    project: &'a Project,
    task: &'a Task,
    _wg: &'a WorkspaceGraph,
    app: &'a AppContext,
    config: &'a HasherConfig,
) -> TaskFingerprint<'a> {
    let mut hasher = TaskHasher::new(app, project, task, config);
    hasher.hash_inputs().await.unwrap();
    hasher.hash()
}

fn get_input_files(
    mut inputs: BTreeMap<WorkspaceRelativePathBuf, String>,
) -> Vec<WorkspaceRelativePathBuf> {
    inputs.remove(&WorkspaceRelativePathBuf::from(".moon/cache/CACHEDIR.TAG"));
    inputs.into_keys().collect::<Vec<_>>()
}

mod task_hasher {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn filters_out_files_matching_ignore_pattern() {
        let sandbox = create_sandbox("ignore-patterns");
        sandbox.enable_git();

        let (wg, app) = mock_workspace(sandbox.path()).await;
        let project = wg.get_project("root").unwrap();
        let task = wg.get_task_from_project("root", "testPatterns").unwrap();

        let hasher_config = HasherConfig {
            ignore_patterns: vec![GlobPath::parse("**/out/**").unwrap()],
            ..HasherConfig::default()
        };

        let result = generate_hash(&project, &task, &wg, &app, &hasher_config).await;

        assert_eq!(
            get_input_files(result.inputs),
            [".gitignore", "package.json"]
        );
    }

    // https://github.com/titon/moon/issues/2781
    #[tokio::test(flavor = "multi_thread")]
    async fn matches_ignore_patterns_against_workspace_relative_paths() {
        let sandbox = create_sandbox("ignore-patterns");
        sandbox.create_file(".gitignore", ".worktrees\nnode_modules\ntarget\n");
        sandbox.enable_git();
        sandbox.run_git(|cmd| {
            cmd.args(["worktree", "add", ".worktrees/test"]);
        });

        let hasher_config = HasherConfig {
            ignore_patterns: vec![GlobPath::parse("**/.worktrees/**").unwrap()],
            ..HasherConfig::default()
        };

        // Main checkout: files in the nested worktree are ignored
        let (wg, app) = mock_workspace(sandbox.path()).await;
        let project = wg.get_project("root").unwrap();
        let task = wg.get_task_from_project("root", "testPatterns").unwrap();

        let result = generate_hash(&project, &task, &wg, &app, &hasher_config).await;

        assert_eq!(
            get_input_files(result.inputs),
            [".gitignore", "package.json"]
        );

        // Worktree: the absolute path contains `.worktrees`,
        // but the workspace relative paths do not
        let (wg, app) = mock_workspace(&sandbox.path().join(".worktrees/test")).await;
        let project = wg.get_project("root").unwrap();
        let task = wg.get_task_from_project("root", "testPatterns").unwrap();

        let result = generate_hash(&project, &task, &wg, &app, &hasher_config).await;

        assert_eq!(
            get_input_files(result.inputs),
            [".gitignore", "package.json"]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn matches_ignore_patterns_with_and_without_globstar_prefix() {
        let sandbox = create_sandbox("ignore-patterns");
        sandbox.enable_git();

        let (wg, app) = mock_workspace(sandbox.path()).await;
        let project = wg.get_project("root").unwrap();
        let task = wg.get_task_from_project("root", "testPatterns").unwrap();

        for pattern in ["package.json", "**/package.json"] {
            let hasher_config = HasherConfig {
                ignore_patterns: vec![GlobPath::parse(pattern).unwrap()],
                ..HasherConfig::default()
            };

            let result = generate_hash(&project, &task, &wg, &app, &hasher_config).await;

            assert_eq!(get_input_files(result.inputs), [".gitignore"]);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn matches_ignore_patterns_with_parent_traversal() {
        let sandbox = create_sandbox("ignore-patterns");
        sandbox.enable_git();

        let (wg, app) = mock_workspace(sandbox.path()).await;
        let project = wg.get_project("root").unwrap();
        let task = wg.get_task_from_project("root", "testPatterns").unwrap();

        let hasher_config = HasherConfig {
            ignore_patterns: vec![GlobPath::parse("nested/.../package.json").unwrap()],
            ..HasherConfig::default()
        };

        let result = generate_hash(&project, &task, &wg, &app, &hasher_config).await;

        assert_eq!(get_input_files(result.inputs), [".gitignore"]);
    }

    mod input_aggregation {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_files() {
            let sandbox = create_sandbox("inputs");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "files").unwrap();

            let expected = ["2.txt", "dir/abc.txt"];

            // VCS
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), expected);

            // Glob
            let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;

            assert_eq!(get_input_files(result.inputs), expected);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn excludes_affected_only_inputs() {
            let sandbox = create_sandbox("inputs");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "affectedOnly").unwrap();

            let expected = ["1.txt", "2.txt", "3.txt"];

            // VCS
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), expected);

            // Glob
            let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;

            assert_eq!(get_input_files(result.inputs), expected);
        }

        // Without other inputs, changed files are still filtered by them
        #[tokio::test(flavor = "multi_thread")]
        async fn excludes_changed_affected_only_inputs() {
            let sandbox = create_sandbox("inputs");
            sandbox.enable_git();
            sandbox.create_file("2.txt", "changed");
            sandbox.create_file("dir/new.txt", "created");

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "affectedOnlyAll").unwrap();

            // VCS
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), Vec::<&str>::new());

            // Glob
            let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;

            assert_eq!(get_input_files(result.inputs), Vec::<&str>::new());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_dirs() {
            let sandbox = create_sandbox("inputs");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "dirs").unwrap();

            let expected = ["dir/abc.txt", "dir/az.txt", "dir/xyz.txt"];

            // VCS
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), expected);

            // Glob
            let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;

            assert_eq!(get_input_files(result.inputs), expected);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_globs_star() {
            let sandbox = create_sandbox("inputs");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "globStar").unwrap();

            let expected = ["1.txt", "2.txt", "3.txt"];

            // VCS
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), expected);

            // Glob
            let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;

            assert_eq!(get_input_files(result.inputs), expected);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_globs_nested_star() {
            let sandbox = create_sandbox("inputs");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "globNestedStar").unwrap();

            let expected = [
                "1.txt",
                "2.txt",
                "3.txt",
                "dir/abc.txt",
                "dir/az.txt",
                "dir/xyz.txt",
            ];

            // VCS
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), expected);

            // Glob
            let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;

            assert_eq!(get_input_files(result.inputs), expected);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_globs_groups() {
            let sandbox = create_sandbox("inputs");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "globGroup").unwrap();

            let expected = ["dir/az.txt", "dir/xyz.txt"];

            // VCS
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), expected);

            // Glob
            let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;

            assert_eq!(get_input_files(result.inputs), expected);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn excludes_glob_negations() {
            let sandbox = create_sandbox("inputs");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "globNegated").unwrap();

            let expected = ["2.txt", "dir/abc.txt", "dir/xyz.txt"];

            // VCS
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), expected);

            // Glob
            let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;

            assert_eq!(get_input_files(result.inputs), expected);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_none() {
            let sandbox = create_sandbox("inputs");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "none").unwrap();

            let hasher_config = HasherConfig::default();

            let result = generate_hash(&project, &task, &wg, &app, &hasher_config).await;

            assert_eq!(get_input_files(result.inputs), Vec::<&str>::new());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_none_with_local_changed_files() {
            let sandbox = create_sandbox("inputs");
            sandbox.enable_git();
            sandbox.create_file("created.txt", "");
            sandbox.run_git(|cmd| {
                cmd.args(["add", "created.txt"]);
            });
            sandbox.create_file("1.txt", "modified");

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "none").unwrap();

            let hasher_config = HasherConfig::default();

            let result = generate_hash(&project, &task, &wg, &app, &hasher_config).await;

            assert_eq!(get_input_files(result.inputs), Vec::<&str>::new());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_local_changed_files() {
            let sandbox = create_sandbox("inputs");
            sandbox.enable_git();
            sandbox.create_file("created.txt", "");
            sandbox.create_file("filtered.txt", "");
            sandbox.run_git(|cmd| {
                cmd.args(["add", "created.txt", "filtered.txt"]);
            });

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "changed").unwrap();

            let hasher_config = HasherConfig::default();

            let result = generate_hash(&project, &task, &wg, &app, &hasher_config).await;

            assert_eq!(get_input_files(result.inputs), ["created.txt"]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn excludes_unrelated_local_changed_files_for_explicit_inputs() {
            let sandbox = create_sandbox("inputs");
            sandbox.enable_git();
            sandbox.create_file("created.txt", "");
            sandbox.run_git(|cmd| {
                cmd.args(["add", "created.txt"]);
            });

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "files").unwrap();

            let hasher_config = HasherConfig::default();
            let result = generate_hash(&project, &task, &wg, &app, &hasher_config).await;

            assert_eq!(get_input_files(result.inputs), ["2.txt", "dir/abc.txt"]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_env_file() {
            let sandbox = create_sandbox("inputs");
            sandbox.enable_git();
            sandbox.create_file(".env", "");

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "envFile").unwrap();

            let expected = [".env"];

            // VCS
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), expected);

            // Glob
            let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;

            assert_eq!(get_input_files(result.inputs), expected);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_custom_env_files() {
            let sandbox = create_sandbox("inputs");
            sandbox.enable_git();
            sandbox.create_file(".env.prod", "");
            sandbox.create_file(".env.local", "");

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "envFileList").unwrap();

            let expected = [".env.local", ".env.prod"];

            // VCS
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), expected);

            // Glob
            let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;

            assert_eq!(get_input_files(result.inputs), expected);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_include_moon_project_config() {
            let sandbox = create_sandbox("inputs");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "moonConfig").unwrap();

            let hasher_config = HasherConfig::default();
            let result = generate_hash(&project, &task, &wg, &app, &hasher_config).await;

            assert_eq!(get_input_files(result.inputs), ["moon.yml"]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_default_inputs_with_env_var_inputs() {
            let sandbox = create_sandbox("projects");
            sandbox.create_file(
                "lib/moon.yml",
                "tasks:\n  check:\n    command: noop\n    inputs: ['$STAGE']\n",
            );
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("lib").unwrap();
            let task = wg.get_task_from_project("lib", "check").unwrap();

            // Without `moon.yml`, like a task without inputs
            for (label, config) in [("vcs", vcs_config), ("glob", glob_config)] {
                let result = generate_hash(&project, &task, &wg, &app, &config).await;

                assert_eq!(
                    get_input_files(result.inputs),
                    ["lib/index.ts"],
                    "{label} strategy"
                );
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_explicit_moon_config_with_default_inputs() {
            let sandbox = create_sandbox("projects");
            sandbox.create_file(
                ".moon/tasks/implicit.yml",
                "implicitInputs: ['/lib/moon.yml', '/lib-extra/*.yml', 'fixtures/**/*.yml']\n",
            );
            sandbox.create_file("lib/fixtures/moon.yml", "");
            sandbox.create_file(
                "lib/moon.yml",
                "tasks:\n  check:\n    command: noop\n    inputs: ['$STAGE']\n",
            );
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("lib").unwrap();
            let task = wg.get_task_from_project("lib", "check").unwrap();

            assert!(task.state.default_inputs);

            for (label, config) in [("vcs", vcs_config), ("glob", glob_config)] {
                let result = generate_hash(&project, &task, &wg, &app, &config).await;

                assert_eq!(
                    get_input_files(result.inputs),
                    [
                        "lib/fixtures/moon.yml",
                        "lib/index.ts",
                        "lib/moon.yml",
                        "lib-extra/moon.yml"
                    ],
                    "{label} strategy"
                );
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        #[should_panic(expected = "task_hasher::missing_input_file")]
        async fn errors_if_optional_false_and_file_missing() {
            let sandbox = create_sandbox("inputs");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, _) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "filesRequired").unwrap();

            generate_hash(&project, &task, &wg, &app, &vcs_config).await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_error_if_optional_true_and_file_missing() {
            let sandbox = create_sandbox("inputs");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, _) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "filesOptional").unwrap();

            let _ = generate_hash(&project, &task, &wg, &app, &vcs_config).await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn validates_required_inputs_before_ignoring_them_even_without_git() {
            for enable_git in [false, true] {
                let sandbox = create_sandbox("inputs");
                if enable_git {
                    sandbox.enable_git();
                }

                let (wg, app) = mock_workspace(sandbox.path()).await;
                let project = wg.get_project("root").unwrap();
                let task = wg.get_task_from_project("root", "filesRequired").unwrap();
                let config = HasherConfig {
                    ignore_patterns: vec![GlobPath::parse("4.txt").unwrap()],
                    ..Default::default()
                };
                let mut hasher = TaskHasher::new(&app, &project, &task, &config);
                let error = hasher.hash_inputs().await.unwrap_err();
                assert!(error.is::<moon_task_hasher::TaskHasherError>());

                sandbox.create_file("4.txt", "ignored");
                let result = generate_hash(&project, &task, &wg, &app, &config).await;
                assert!(get_input_files(result.inputs).is_empty());
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn skips_deleted_cross_project_inputs_and_hashes_them_if_recreated() {
            let sandbox = create_sandbox("projects");
            sandbox.create_file(
                "inputs/moon.yml",
                "tasks:\n  check:\n    command: noop\n    inputs:\n      - file: '/external/data.json'\n        optional: false\n      - '/external/*.json'\n",
            );
            sandbox.enable_git();
            fs::remove_file(sandbox.path().join("external/data.json")).unwrap();
            let (wg, app) = mock_workspace(sandbox.path()).await;
            let project = wg.get_project("inputs").unwrap();
            let task = wg.get_task_from_project("inputs", "check").unwrap();
            let (vcs, glob) = create_hasher_configs();

            for config in [&vcs, &glob] {
                let result = generate_hash(&project, &task, &wg, &app, config).await;
                assert!(get_input_files(result.inputs).is_empty());
            }

            sandbox.create_file("external/data.json", "recreated");
            let a = generate_hash(&project, &task, &wg, &app, &vcs).await;
            let b = generate_hash(&project, &task, &wg, &app, &glob).await;
            assert_eq!(a.inputs, b.inputs);
            assert_eq!(
                a.inputs[&WorkspaceRelativePathBuf::from("external/data.json")],
                starbase_utils::hash::sha256::from_bytes(b"recreated")
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_include_external_project() {
            let sandbox = create_sandbox("projects");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let project = wg.get_project("inputs").unwrap();
            let task = wg.get_task_from_project("inputs", "project").unwrap();

            let hasher_config = HasherConfig::default();
            let result = generate_hash(&project, &task, &wg, &app, &hasher_config).await;

            assert_eq!(
                get_input_files(result.inputs),
                [
                    "external/data.json",
                    "external/docs.md",
                    "external/moon.yml"
                ]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_none_with_local_changed_files_in_nested_project() {
            let sandbox = create_sandbox("projects");
            sandbox.enable_git();
            sandbox.create_file("inputs/created.txt", "");
            sandbox.run_git(|cmd| {
                cmd.args(["add", "inputs/created.txt"]);
            });
            sandbox.create_file("inputs/untracked.txt", "");

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let project = wg.get_project("inputs").unwrap();
            let task = wg.get_task_from_project("inputs", "none").unwrap();

            let hasher_config = HasherConfig::default();
            let result = generate_hash(&project, &task, &wg, &app, &hasher_config).await;

            assert_eq!(get_input_files(result.inputs), Vec::<&str>::new());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn respects_git_ignores_for_root_and_cross_project_glob_inputs() {
            let sandbox = create_sandbox("projects");
            sandbox.create_file(
                "moon.yml",
                "tasks:\n  check:\n    command: noop\n    inputs: ['**/hash-*.json', '/external/explicit.log']\n",
            );
            sandbox.create_file(
                "inputs/moon.yml",
                "tasks:\n  check:\n    command: noop\n    inputs: ['/external/**/hash-*.json', '/external/explicit.log']\n",
            );
            sandbox.create_file(
                "external/.gitignore",
                "hash-ignored.json\nhash-forced.json\n*.log\n",
            );
            sandbox.create_file("external/hash-forced.json", "{}");
            sandbox.enable_git();
            sandbox.run_git(|cmd| {
                cmd.args(["add", "-f", "external/hash-forced.json"]);
            });
            sandbox.create_file("external/hash-ignored.json", "{}");
            sandbox.create_file("external/hash-new.json", "{}");
            sandbox.create_file("external/explicit.log", "");

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();

            for id in ["inputs", "root"] {
                let project = wg.get_project(id).unwrap();
                let task = wg.get_task_from_project(id, "check").unwrap();

                let vcs = generate_hash(&project, &task, &wg, &app, &vcs_config).await;
                assert_eq!(
                    get_input_files(vcs.inputs),
                    [
                        "external/explicit.log",
                        "external/hash-forced.json",
                        "external/hash-new.json"
                    ],
                    "{id} VCS inputs"
                );

                let glob = generate_hash(&project, &task, &wg, &app, &glob_config).await;
                assert!(
                    glob.inputs.contains_key(&WorkspaceRelativePathBuf::from(
                        "external/hash-ignored.json"
                    )),
                    "{id} glob inputs"
                );
            }
        }

        // https://github.com/titon/moon/issues/2517
        mod vcs_ignored {
            use super::*;

            async fn assert_inputs(sandbox: &Sandbox, expected: &[&str]) {
                let (wg, app) = mock_workspace(sandbox.path()).await;
                let (vcs_config, glob_config) = create_hasher_configs();
                let project = wg.get_project("root").unwrap();
                let task = wg.get_task_from_project("root", "check").unwrap();

                for (label, config) in [("vcs", vcs_config), ("glob", glob_config)] {
                    let result = generate_hash(&project, &task, &wg, &app, &config).await;

                    assert_eq!(get_input_files(result.inputs), expected, "{label} strategy");
                }
            }

            fn create_ignore_sandbox(ignore: &str, task: &str) -> Sandbox {
                let sandbox = create_sandbox("inputs");
                sandbox.create_file(".gitignore", ignore);
                sandbox.create_file(
                    "moon.yml",
                    format!("tasks:\n  check:\n    command: noop\n{task}"),
                );
                sandbox.enable_git();
                sandbox
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn excludes_files_matched_by_globs() {
                let sandbox =
                    create_ignore_sandbox("generated-*.txt\n", "    inputs: ['**/*.txt']\n");
                sandbox.create_file("generated-root.txt", "");
                sandbox.create_file("dir/generated-nested.txt", "");
                // Untracked, but not ignored
                sandbox.create_file("dir/new.txt", "");

                assert_inputs(
                    &sandbox,
                    &[
                        "1.txt",
                        "2.txt",
                        "3.txt",
                        "dir/abc.txt",
                        "dir/az.txt",
                        "dir/new.txt",
                        "dir/xyz.txt",
                    ],
                )
                .await;
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn excludes_files_in_ignored_dirs_matched_by_globs() {
                let sandbox = create_ignore_sandbox(
                    "dist/\n/build\nnode_modules\n",
                    "    inputs: ['**/*.txt']\n",
                );
                sandbox.create_file("dist/a.txt", "");
                sandbox.create_file("dir/dist/nested/b.txt", "");
                sandbox.create_file("build/c.txt", "");
                sandbox.create_file("node_modules/pkg/d.txt", "");

                assert_inputs(
                    &sandbox,
                    &[
                        "1.txt",
                        "2.txt",
                        "3.txt",
                        "dir/abc.txt",
                        "dir/az.txt",
                        "dir/xyz.txt",
                    ],
                )
                .await;
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn includes_negated_files_matched_by_globs() {
                let sandbox = create_ignore_sandbox(
                    "dir/*.txt\n!dir/az.txt\n",
                    "    inputs: ['dir/*.txt']\n",
                );

                sandbox.create_file("dir/new.txt", "");

                assert_inputs(&sandbox, &["dir/az.txt"]).await;
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn includes_explicit_files() {
                let sandbox = create_ignore_sandbox(
                    "*.log\ndist/\n",
                    "    inputs: ['debug.log', 'dist/meta.json', '1.txt']\n",
                );
                sandbox.create_file("debug.log", "");
                sandbox.create_file("dist/meta.json", "{}");

                assert_inputs(&sandbox, &["1.txt", "debug.log", "dist/meta.json"]).await;
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn includes_explicit_files_also_matched_by_globs() {
                let sandbox = create_ignore_sandbox(
                    "generated-*.txt\n",
                    "    inputs: ['generated-a.txt', '*.txt']\n",
                );
                sandbox.create_file("generated-a.txt", "");
                sandbox.create_file("generated-b.txt", "");

                assert_inputs(&sandbox, &["1.txt", "2.txt", "3.txt", "generated-a.txt"]).await;
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn includes_env_files() {
                let sandbox = create_ignore_sandbox(
                    ".env\n.env.*\n",
                    "    inputs: ['1.txt']\n    options:\n      envFile: ['.env', '.env.local']\n",
                );
                sandbox.create_file(".env", "A=1");
                sandbox.create_file(".env.local", "B=1");

                assert_inputs(&sandbox, &[".env", ".env.local", "1.txt"]).await;
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn includes_tracked_files_with_vcs_strategy() {
                let sandbox =
                    create_ignore_sandbox("forced-*.txt\n", "    inputs: ['forced-*.txt']\n");
                sandbox.create_file("forced-a.txt", "");
                sandbox.create_file("forced-b.txt", "");
                sandbox.run_git(|cmd| {
                    cmd.args(["add", "-f", "forced-a.txt"]);
                });

                let (wg, app) = mock_workspace(sandbox.path()).await;
                let (vcs_config, _) = create_hasher_configs();
                let project = wg.get_project("root").unwrap();
                let task = wg.get_task_from_project("root", "check").unwrap();
                let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

                assert_eq!(get_input_files(result.inputs), ["forced-a.txt"]);
            }

            // Otherwise the file would only be hashed while it has local changes,
            // and the hash would revert to the previous one once committed
            #[tokio::test(flavor = "multi_thread")]
            async fn excludes_tracked_files_with_glob_strategy_when_changed() {
                let sandbox = create_sandbox("projects");
                sandbox.create_file(".gitignore", "forced-*.txt\n");
                sandbox.create_file(
                    "lib/moon.yml",
                    "tasks:\n  check:\n    command: noop\n    inputs: ['forced-a.txt', '*.txt']\n",
                );
                sandbox.create_file("lib/file.txt", "");
                sandbox.create_file("lib/forced-a.txt", "");
                sandbox.create_file("lib/forced-b.txt", "");
                sandbox.enable_git();
                sandbox.run_git(|cmd| {
                    cmd.args(["add", "-f", "lib/forced-a.txt", "lib/forced-b.txt"]);
                });
                sandbox.run_git(|cmd| {
                    cmd.args(["commit", "-m", "Force add"]);
                });

                let (_, glob_config) = create_hasher_configs();

                for changed in [false, true] {
                    if changed {
                        sandbox.create_file("lib/file.txt", "changed");
                        sandbox.create_file("lib/forced-a.txt", "changed");
                        sandbox.create_file("lib/forced-b.txt", "changed");
                        // Untracked, but not ignored
                        sandbox.create_file("lib/new.txt", "");
                    }

                    let (wg, app) = mock_workspace(sandbox.path()).await;
                    let project = wg.get_project("lib").unwrap();
                    let task = wg.get_task_from_project("lib", "check").unwrap();
                    let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;
                    let mut expected = vec!["lib/file.txt", "lib/forced-a.txt"];

                    if changed {
                        expected.push("lib/new.txt");
                    }

                    assert_eq!(
                        get_input_files(result.inputs),
                        expected,
                        "changed: {changed}"
                    );
                }
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_parent_traversal_globs() {
            let sandbox = create_sandbox("projects");
            sandbox.create_file("package.json", "{}");
            sandbox.create_file("inputs/package.json", "{}");
            sandbox.create_file("inputs/nested/package.json", "{}");
            sandbox.create_file("external/package.json", "{}");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("inputs").unwrap();
            let task = wg
                .get_task_from_project("inputs", "parentTraversal")
                .unwrap();

            let expected = ["inputs/package.json", "package.json"];

            // VCS
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), expected);

            // Glob
            let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;

            assert_eq!(get_input_files(result.inputs), expected);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_include_external_project_using_file_group() {
            let sandbox = create_sandbox("projects");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let project = wg.get_project("inputs").unwrap();
            let task = wg.get_task_from_project("inputs", "projectGroup").unwrap();

            let hasher_config = HasherConfig::default();
            let result = generate_hash(&project, &task, &wg, &app, &hasher_config).await;

            assert_eq!(get_input_files(result.inputs), ["external/docs.md"]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_include_external_project_using_filter_globs() {
            let sandbox = create_sandbox("projects");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let project = wg.get_project("inputs").unwrap();
            let task = wg.get_task_from_project("inputs", "projectFilter").unwrap();

            let hasher_config = HasherConfig::default();
            let result = generate_hash(&project, &task, &wg, &app, &hasher_config).await;

            assert_eq!(get_input_files(result.inputs), ["external/data.json"]);
        }

        // The consumer `lib` has a source path (`lib`) that is a string prefix
        // of the dependency `lib-extra`'s source path, without a path-segment
        // boundary. The VCS walk strategy used to filter the dependency's input
        // glob out via a raw string `starts_with`, silently dropping all of its
        // files from the hash. Both walk strategies must include them.
        // See titon/moon#2554.
        #[tokio::test(flavor = "multi_thread")]
        async fn can_include_dependency_with_prefixed_source_via_scope() {
            let sandbox = create_sandbox("projects");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("lib").unwrap();
            let task = wg.get_task_from_project("lib", "prefixedDeps").unwrap();

            let expected = [
                "lib-extra/data.json",
                "lib-extra/index.ts",
                "lib-extra/moon.yml",
            ];

            // VCS (regressed before the fix: returned zero dependency files)
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), expected);

            // Glob
            let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;

            assert_eq!(get_input_files(result.inputs), expected);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_include_external_project_with_prefixed_source() {
            let sandbox = create_sandbox("projects");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("lib").unwrap();
            let task = wg.get_task_from_project("lib", "prefixedProject").unwrap();

            let expected = [
                "lib-extra/data.json",
                "lib-extra/index.ts",
                "lib-extra/moon.yml",
            ];

            // VCS (regressed before the fix: returned zero dependency files)
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), expected);

            // Glob
            let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;

            assert_eq!(get_input_files(result.inputs), expected);
        }

        // https://github.com/titon/moon/issues/2818 (rqk8s7)
        #[tokio::test(flavor = "multi_thread")]
        async fn includes_globs_in_a_project_with_glob_chars_in_its_source() {
            let sandbox = create_sandbox("projects");
            sandbox.create_file(
                "[lib]/moon.yml",
                "id: 'bracketed'\ntasks:\n  build:\n    command: noop\n    inputs: ['src/**/*']\n",
            );
            sandbox.create_file("[lib]/src/index.ts", "");
            sandbox.create_file("[lib]/src/debug.log", "");
            sandbox.create_file(".gitignore", "*.log\n");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, _) = create_hasher_configs();
            let project = wg.get_project("bracketed").unwrap();
            let task = wg.get_task_from_project("bracketed", "build").unwrap();

            // VCS (hashed the ignored file before the fix, as the project's globs
            // were walked on the file system, like workspace globs)
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), ["[lib]/src/index.ts"]);
        }
    }

    mod output_filtering {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn input_file_output_file() {
            let sandbox = create_sandbox("output-filters");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "inFileOutFile").unwrap();

            let expected = [".moon/toolchains.yml", "out/1", "out/3"];

            // VCS
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), expected);

            // Glob
            let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;

            assert_eq!(get_input_files(result.inputs), expected);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn input_file_output_dir() {
            let sandbox = create_sandbox("output-filters");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "inFileOutDir").unwrap();

            let expected = [".moon/toolchains.yml"];

            // VCS
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), expected);

            // Glob
            let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;

            assert_eq!(get_input_files(result.inputs), expected);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn input_file_output_glob() {
            let sandbox = create_sandbox("output-filters");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "inFileOutGlob").unwrap();

            let expected = [".moon/toolchains.yml"];

            // VCS
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), expected);

            // Glob
            let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;

            assert_eq!(get_input_files(result.inputs), expected);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn input_glob_output_file() {
            let sandbox = create_sandbox("output-filters");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "inGlobOutFile").unwrap();

            let expected = [
                ".gitignore",
                ".moon/toolchains.yml",
                ".moon/workspace.yml",
                "out/1",
                "out/3",
                "out/5",
                "package.json",
            ];

            // VCS
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), expected);

            // Glob
            let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;

            assert_eq!(get_input_files(result.inputs), expected);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn input_glob_output_dir() {
            let sandbox = create_sandbox("output-filters");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "inGlobOutDir").unwrap();

            let expected = [
                ".gitignore",
                ".moon/toolchains.yml",
                ".moon/workspace.yml",
                "package.json",
            ];

            // VCS
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), expected);

            // Glob
            let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;

            assert_eq!(get_input_files(result.inputs), expected);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn input_glob_output_glob() {
            let sandbox = create_sandbox("output-filters");
            sandbox.enable_git();

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, glob_config) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "inGlobOutGlob").unwrap();

            let expected = [
                ".gitignore",
                ".moon/toolchains.yml",
                ".moon/workspace.yml",
                "package.json",
            ];

            // VCS
            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;

            assert_eq!(get_input_files(result.inputs), expected);

            // Glob
            let result = generate_hash(&project, &task, &wg, &app, &glob_config).await;

            assert_eq!(get_input_files(result.inputs), expected);
        }
    }

    mod args {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn preserves_order() {
            let sandbox = create_sandbox("inputs");
            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, _) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();

            let mut task = wg
                .get_task_from_project("root", "envFile")
                .unwrap()
                .as_ref()
                .clone();
            task.args = vec!["b.txt".into(), "a.txt".into()];

            let extra_args = ["--out".to_string(), "c.txt".to_string()];

            let mut hasher = TaskHasher::new(&app, &project, &task, &vcs_config);
            hasher.hash_args(&extra_args);

            assert_eq!(hasher.hash().args, ["b.txt", "a.txt", "--out", "c.txt"]);
        }
    }

    mod env_override {
        use super::*;
        use moon_task::TaskOptionEnvOverride;

        async fn get_overridden_keys(
            env_override: TaskOptionEnvOverride,
            dep_env: &[(String, Option<String>)],
        ) -> Vec<String> {
            let sandbox = create_sandbox("inputs");
            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, _) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();

            let mut task = wg
                .get_task_from_project("root", "envFile")
                .unwrap()
                .as_ref()
                .clone();
            task.env.clear();
            task.env.insert("KEY".into(), Some("value".into()));
            task.env.insert("PATH".into(), Some("/bin".into()));
            task.env.insert("UNSET".into(), None);
            task.options.env_override = env_override;

            let mut hasher = TaskHasher::new(&app, &project, &task, &vcs_config);
            hasher.hash_env(dep_env.iter().map(|(key, value)| (key, value)));

            hasher
                .hash()
                .env_override
                .into_iter()
                .map(String::from)
                .collect()
        }

        // So that existing hashes are unchanged
        #[tokio::test(flavor = "multi_thread")]
        async fn empty_when_disabled() {
            assert!(
                get_overridden_keys(TaskOptionEnvOverride::Enabled(false), &[])
                    .await
                    .is_empty()
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_overridden_values() {
            assert_eq!(
                get_overridden_keys(TaskOptionEnvOverride::Enabled(true), &[]).await,
                ["KEY"]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_listed_values_that_exist() {
            assert_eq!(
                get_overridden_keys(
                    TaskOptionEnvOverride::Keys(vec!["KEY".into(), "MISSING".into()]),
                    &[]
                )
                .await,
                ["KEY"]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_dep_values() {
            assert_eq!(
                get_overridden_keys(
                    TaskOptionEnvOverride::Enabled(true),
                    &[("DEP".into(), Some("value".into()))]
                )
                .await,
                ["DEP", "KEY"]
            );
        }
    }

    mod input_env {
        use super::*;
        use moon_env_var::GlobalEnvBag;
        use moon_hash::ContentHasher;

        async fn serialize_input_env(name: &str, value: Option<&str>) -> String {
            let bag = GlobalEnvBag::instance();

            match value {
                Some(value) => bag.set(name, value),
                None => bag.remove(name),
            };

            let sandbox = create_sandbox("inputs");
            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, _) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();

            let mut task = wg
                .get_task_from_project("root", "envFile")
                .unwrap()
                .as_ref()
                .clone();
            task.input_env.clear();
            task.input_env.insert(name.into());

            let result = generate_hash(&project, &task, &wg, &app, &vcs_config).await;
            let mut hasher = ContentHasher::new("test");
            hasher.hash_content(&result.input_env).unwrap();
            hasher.serialize().unwrap().to_owned()
        }

        // https://github.com/titon/moon/issues/2818 (hjbima)
        #[tokio::test(flavor = "multi_thread")]
        async fn unset_and_empty_hash_differently() {
            let unset = serialize_input_env("MOON_HASHER_INPUT_ENV_A", None).await;
            let empty = serialize_input_env("MOON_HASHER_INPUT_ENV_A", Some("")).await;

            assert_eq!(unset, r#"[{"MOON_HASHER_INPUT_ENV_A":null}]"#);
            assert_eq!(
                empty,
                r#"[{"MOON_HASHER_INPUT_ENV_A":"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"}]"#
            );
        }

        // Values may be secrets, and the fingerprint is persisted to
        // the local cache and uploaded to remote caches, so only a
        // hash of the value is stored.
        // https://github.com/titon/moon/issues/2876
        #[tokio::test(flavor = "multi_thread")]
        async fn set_values_serialize_as_hashes() {
            let serialized = serialize_input_env("MOON_HASHER_INPUT_ENV_B", Some("value")).await;

            assert_eq!(
                serialized,
                r#"[{"MOON_HASHER_INPUT_ENV_B":"cd42404d52ad55ccfa9aca4adc828aa5800ad9d385a0671fbcbf724118320619"}]"#
            );
            assert!(!serialized.contains("value"));
        }

        // https://github.com/moonrepo/moon/issues/2818 (hjbima)
        #[tokio::test(flavor = "multi_thread")]
        async fn hashes_env_vars_substituted_in_env_file() {
            let mode_key = "MOON_HASHER_ENVFILE_MODE";
            let self_key = "MOON_HASHER_ENVFILE_SELF";
            let single_key = "MOON_HASHER_ENVFILE_SINGLE";
            let bag = GlobalEnvBag::instance();

            let sandbox = create_sandbox("inputs");
            sandbox.enable_git();
            sandbox.create_file(
                ".env",
                format!(
                    "LOCAL=1\nFROM_LOCAL=$LOCAL\nOTHER=${{{mode_key}-dflt}}\n{self_key}=${{{self_key}:-fallback}}\nSINGLE='${{{single_key}}}'\n"
                ),
            );

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, _) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();
            let task = wg.get_task_from_project("root", "envFile").unwrap();

            let serialize = |fp: &moon_task_hasher::TaskFingerprint<'_>| {
                let mut hasher = ContentHasher::new("test");
                hasher.hash_content(fp).unwrap();
                hasher.serialize().unwrap().to_owned()
            };

            bag.remove(mode_key);
            bag.remove(self_key);
            bag.remove(single_key);
            let unset = serialize(&generate_hash(&project, &task, &wg, &app, &vcs_config).await);

            bag.set(mode_key, "");
            let empty = serialize(&generate_hash(&project, &task, &wg, &app, &vcs_config).await);

            bag.set(mode_key, "super-secret-value");
            let set = serialize(&generate_hash(&project, &task, &wg, &app, &vcs_config).await);

            bag.set(single_key, "ignored-single-quoted");
            let single = serialize(&generate_hash(&project, &task, &wg, &app, &vcs_config).await);

            bag.remove(mode_key);
            bag.remove(self_key);
            bag.remove(single_key);

            assert_ne!(
                unset, empty,
                "unset and empty envFile var must hash differently"
            );
            assert_ne!(
                empty, set,
                "empty and set envFile var must hash differently"
            );
            assert_eq!(
                set, single,
                "single-quoted envFile vars are not substituted"
            );
            assert!(
                !set.contains("super-secret-value"),
                "raw secret value must not appear in fingerprint"
            );
            assert!(
                set.contains(mode_key) && set.contains(self_key),
                "expected external envFile vars in fingerprint: {set}"
            );
            assert!(
                !set.contains("LOCAL"),
                "file-local envFile vars should not be recorded as external: {set}"
            );
        }
    }
    mod env_file_vars {
        use super::*;
        use moon_config::Input;
        use moon_env_var::{DotEnvVars, GlobalEnvBag};
        use moon_hash::ContentHasher;

        struct Hashed {
            content: String,
            external_vars: Vec<String>,
            env_files: Option<DotEnvVars>,
        }

        async fn hash_env_files(
            files: &[&str],
            task_env: &[(&str, Option<&str>)],
            dep_env: &[(String, Option<String>)],
        ) -> Hashed {
            let sandbox = create_sandbox("inputs");
            let names = (1..=files.len())
                .map(|index| format!(".env.{index}"))
                .collect::<Vec<_>>();

            for (name, content) in names.iter().zip(files) {
                sandbox.create_file(name, content);
            }

            let (wg, app) = mock_workspace(sandbox.path()).await;
            let (vcs_config, _) = create_hasher_configs();
            let project = wg.get_project("root").unwrap();

            let mut task = wg
                .get_task_from_project("root", "envFile")
                .unwrap()
                .as_ref()
                .clone();
            task.env = task_env
                .iter()
                .map(|(key, value)| (key.to_string(), value.map(String::from)))
                .collect();
            task.options.env_files = Some(
                names
                    .iter()
                    .map(|name| Input::parse(name).unwrap())
                    .collect(),
            );

            let mut hasher = TaskHasher::new(&app, &project, &task, &vcs_config);
            hasher.hash_env(dep_env.iter().map(|(key, value)| (key, value)));
            hasher.hash_inputs().await.unwrap();

            let env_files = hasher.env_files.take();
            let fingerprint = hasher.hash();
            let external_vars = fingerprint.env_file_vars.keys().cloned().collect();

            let mut content_hasher = ContentHasher::new("test");
            content_hasher.hash_content(&fingerprint).unwrap();

            Hashed {
                content: content_hasher.serialize().unwrap().to_owned(),
                external_vars,
                env_files,
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn excludes_vars_from_task_env_and_previous_files() {
            let bag = GlobalEnvBag::instance();
            bag.set("HASHER_REF_TASK", "system");
            bag.set("HASHER_REF_PREV", "system");

            let hashed = hash_env_files(
                &[
                    "HASHER_REF_PREV=prev",
                    "A=$HASHER_REF_TASK\nB=$HASHER_REF_PREV\nC=$HASHER_REF_SYSTEM",
                ],
                &[("HASHER_REF_TASK", Some("task"))],
                &[],
            )
            .await;

            bag.remove("HASHER_REF_TASK");
            bag.remove("HASHER_REF_PREV");

            assert_eq!(hashed.external_vars, ["HASHER_REF_SYSTEM"]);

            let env_files = hashed.env_files.unwrap();

            assert_eq!(env_files["A"].as_deref(), Some("task"));
            assert_eq!(env_files["B"].as_deref(), Some("prev"));
            assert_eq!(env_files["C"].as_deref(), Some(""));
        }

        // Their values are only known by the command builder,
        // regardless of what else defines them
        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_reuse_when_referencing_moon_vars() {
            for name in ["MOON_TASK_ID", "PWD"] {
                let reference = format!("REF=${name}");
                let definition = format!("{name}=fake");
                let both = format!("{definition}\n{reference}");

                for (files, env) in [
                    (vec![reference.as_str()], vec![]),
                    (vec![reference.as_str()], vec![(name, Some("fake"))]),
                    (vec![reference.as_str()], vec![(name, None)]),
                    (vec![both.as_str()], vec![]),
                    (vec![definition.as_str(), reference.as_str()], vec![]),
                ] {
                    assert!(
                        hash_env_files(&files, &env, &[]).await.env_files.is_none(),
                        "{files:?} {env:?}"
                    );
                }
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn changes_when_referenced_task_env_changes() {
            let files = ["URL=https://$HOST"];
            let a = hash_env_files(&files, &[("HOST", Some("a"))], &[]).await;
            let b = hash_env_files(&files, &[("HOST", Some("b"))], &[]).await;

            assert_ne!(a.content, b.content);
        }

        // The process receives the dependent's value, but the file still
        // references the task's value
        #[tokio::test(flavor = "multi_thread")]
        async fn changes_when_referenced_task_env_is_overridden_by_dep_env() {
            let files = ["URL=https://$HOST"];
            let dep_env = [("HOST".into(), Some("dep".into()))];
            let a = hash_env_files(&files, &[("HOST", Some("a"))], &dep_env).await;
            let b = hash_env_files(&files, &[("HOST", Some("b"))], &dep_env).await;

            assert_ne!(a.content, b.content);
        }
    }
}
