mod utils;

use moon_app::queries::tasks::QueryTasksResult;
use moon_common::is_ci;
use moon_test_utils::MoonSandbox;
use starbase_utils::json::serde_json;
use utils::{change_files, create_query_sandbox, create_tasks_sandbox};

fn extract_targets(result: &QueryTasksResult) -> Vec<String> {
    result.tasks.iter().fold(vec![], |mut acc, (_, tasks)| {
        acc.extend(tasks.values().map(|t| t.target.to_string()));
        acc
    })
}

fn create_task_deps_sandbox() -> MoonSandbox {
    let sandbox = create_query_sandbox();

    sandbox.create_file(
        "metadata/moon.yml",
        r#"tasks:
  build:
    command: 'noop'
    inputs: ['build.txt']
  test:
    command: 'noop'
    deps: ['build']
    inputs: ['test.txt']
"#,
    );

    sandbox.run_git(|cmd| {
        cmd.args(["add", "--all", "."]);
    });

    sandbox.run_git(|cmd| {
        cmd.args(["commit", "-m", "Task deps"]);
    });

    sandbox
}

mod query_tasks {
    use super::*;

    mod graph_depth {
        use super::*;

        #[test]
        fn doesnt_include_dependencies_or_dependents_by_default() {
            let sandbox = create_task_deps_sandbox();

            change_files(&sandbox, ["metadata/test.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("query").arg("tasks").arg("--affected");
            });

            let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();

            assert_eq!(extract_targets(&json), ["metadata:test"]);
        }

        #[test]
        fn can_include_dependencies() {
            let sandbox = create_task_deps_sandbox();

            change_files(&sandbox, ["metadata/test.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("query")
                    .arg("tasks")
                    .arg("--affected")
                    .arg("--dependencies")
                    .arg("direct");
            });

            let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();

            assert_eq!(extract_targets(&json), ["metadata:build", "metadata:test"]);
        }

        #[test]
        fn can_include_dependents() {
            let sandbox = create_task_deps_sandbox();

            change_files(&sandbox, ["metadata/build.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("query")
                    .arg("tasks")
                    .arg("--affected")
                    .arg("--dependents")
                    .arg("direct");
            });

            let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();

            assert_eq!(extract_targets(&json), ["metadata:build", "metadata:test"]);
        }
    }

    #[test]
    fn returns_all_by_default() {
        let sandbox = create_query_sandbox();

        let assert = sandbox.run_bin(|cmd| {
            cmd.arg("query").arg("tasks");
        });

        let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
        let tasks = json
            .tasks
            .get("tasks")
            .unwrap()
            .keys()
            .map(|k| k.to_owned())
            .collect::<Vec<_>>();
        let mut projects = json.tasks.into_keys().collect::<Vec<_>>();

        projects.sort();

        assert_eq!(tasks, ["lint", "test"]);
        assert_eq!(
            projects,
            ["advanced", "basic", "metadata", "tasks", "toolchains"]
        );
    }

    #[test]
    fn can_filter_by_affected() {
        let sandbox = create_query_sandbox();

        change_files(&sandbox, ["metadata/file.txt"]);

        let assert = sandbox.run_bin(|cmd| {
            cmd.arg("query").arg("tasks").arg("--affected");
        });

        let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
        let targets = extract_targets(&json);

        assert_eq!(targets, ["metadata:build", "metadata:test"]);
        assert!(json.options.affected.is_some());
    }

    #[test]
    fn can_filter_by_affected_via_stdin() {
        let sandbox = create_query_sandbox();

        change_files(&sandbox, ["metadata/file.txt"]);

        let query = sandbox.run_bin(|cmd| {
            cmd.arg("query").arg("changed-files");

            if !is_ci() {
                cmd.arg("--local");
            }
        });

        let assert = sandbox.run_bin(|cmd| {
            cmd.arg("query")
                .arg("tasks")
                .arg("--affected")
                .write_stdin(query.stdout());
        });

        let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
        let targets = extract_targets(&json);

        assert_eq!(targets, ["metadata:build", "metadata:test"]);
        assert!(json.options.affected.is_some());
    }

    #[test]
    fn can_filter_by_affected_respects_run_in_ci() {
        let sandbox = create_query_sandbox();

        sandbox.create_file(
            "tasks/moon.yml",
            r#"tasks:
  default:
    command: echo default
    inputs: ['file.txt']
  ci-only:
    command: echo only
    inputs: ['file.txt']
    options:
      runInCI: only
  ci-disabled:
    command: echo never
    inputs: ['file.txt']
    options:
      runInCI: false
"#,
        );

        change_files(&sandbox, ["tasks/file.txt"]);

        // When in CI
        let assert_ci = sandbox.run_bin(|cmd| {
            cmd.arg("query")
                .arg("tasks")
                .arg("--affected")
                .env("CI", "true");
        });

        let json_ci: QueryTasksResult = serde_json::from_str(assert_ci.stdout().trim()).unwrap();
        let targets_ci = extract_targets(&json_ci);

        assert!(targets_ci.contains(&"tasks:default".to_string()));
        assert!(targets_ci.contains(&"tasks:ci-only".to_string()));
        assert!(!targets_ci.contains(&"tasks:ci-disabled".to_string()));

        // When NOT in CI (local mode checks uncommitted changes)
        sandbox.create_file("tasks/file.txt", "uncommitted change");

        let assert_local = sandbox.run_bin(|cmd| {
            cmd.arg("query")
                .arg("tasks")
                .arg("--affected")
                .env_remove("CI")
                .env_remove("CI_NAME")
                .env_remove("AZURE_PIPELINES")
                .env_remove("GITHUB_ACTIONS");
        });

        let json_local: QueryTasksResult =
            serde_json::from_str(assert_local.stdout().trim()).unwrap();
        let targets_local = extract_targets(&json_local);

        assert!(targets_local.contains(&"tasks:default".to_string()));
        assert!(!targets_local.contains(&"tasks:ci-only".to_string()));
        assert!(targets_local.contains(&"tasks:ci-disabled".to_string()));
    }

    #[test]
    fn can_filter_by_id() {
        let sandbox = create_query_sandbox();

        let assert = sandbox.run_bin(|cmd| {
            cmd.arg("query").arg("tasks").args(["--id", "te(st|m)"]);
        });

        let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
        let targets = extract_targets(&json);

        assert_eq!(
            targets,
            ["metadata:test", "tasks:test", "toolchains:system"]
        );
        assert_eq!(json.options.id.unwrap(), "te(st|m)".to_string());
    }

    #[test]
    fn can_filter_by_command() {
        let sandbox = create_query_sandbox();

        let assert = sandbox.run_bin(|cmd| {
            cmd.arg("query").arg("tasks").args(["--command", "noop"]);
        });

        let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
        let targets = extract_targets(&json);

        assert_eq!(
            targets,
            ["metadata:build", "metadata:test", "toolchains:system"]
        );
        assert_eq!(json.options.command.unwrap(), "noop".to_string());
    }

    #[test]
    fn can_filter_by_script() {
        let sandbox = create_query_sandbox();

        sandbox.create_file(
            "tasks/moon.yml",
            r#"tasks:
  build:
    script: 'echo bundle'
  test:
    script: 'echo test'
  lint:
    command: 'echo bundle'
"#,
        );

        let assert = sandbox.run_bin(|cmd| {
            cmd.arg("query").arg("tasks").args(["--script", "bundle"]);
        });

        let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();

        assert_eq!(extract_targets(&json), ["tasks:build"]);
        assert_eq!(json.options.script.unwrap(), "bundle".to_string());
    }

    #[test]
    fn can_filter_by_toolchain() {
        // Projects sandbox doesn't have toolchains enabled
        let sandbox = create_tasks_sandbox();
        sandbox.enable_git();

        let assert = sandbox.run_bin(|cmd| {
            cmd.arg("query")
                .arg("tasks")
                .args(["--toolchain", "(system|type)"]);
        });

        let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
        let targets = extract_targets(&json);

        assert_eq!(targets, ["basic:build", "basic:lint", "basic:test"]);
        assert_eq!(json.options.toolchain.unwrap(), "(system|type)".to_string());
    }

    #[test]
    fn can_filter_by_project() {
        let sandbox = create_query_sandbox();

        let assert = sandbox.run_bin(|cmd| {
            cmd.arg("query").arg("tasks").args(["--project", "a(d|i)"]);
        });

        let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
        let targets = extract_targets(&json);

        assert_eq!(
            targets,
            [
                "advanced:build",
                "metadata:build",
                "metadata:test",
                "toolchains:node",
                "toolchains:system"
            ]
        );
        assert_eq!(json.options.project.unwrap(), "a(d|i)".to_string());
    }

    #[test]
    fn can_filter_by_type() {
        let sandbox = create_query_sandbox();

        let assert = sandbox.run_bin(|cmd| {
            cmd.arg("query").arg("tasks").args(["--type", "build"]);
        });

        let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
        let targets = extract_targets(&json);

        assert_eq!(targets, ["advanced:build", "tasks:lint"]);
        assert_eq!(json.options.type_of.unwrap(), "build".to_string());
    }

    #[test]
    fn can_filter_by_tags() {
        let sandbox = create_query_sandbox();

        let assert = sandbox.run_bin(|cmd| {
            cmd.arg("query").arg("tasks").args(["--tags", "lint"]);
        });

        let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
        let mut targets = extract_targets(&json);
        targets.sort();

        assert_eq!(targets, ["tasks:lint"]);
        assert_eq!(json.options.tags.unwrap(), "lint".to_string());
    }

    #[test]
    fn can_filter_by_tags_multiple() {
        let sandbox = create_query_sandbox();

        let assert = sandbox.run_bin(|cmd| {
            cmd.arg("query").arg("tasks").args(["--tags", "lint|test"]);
        });

        let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
        let mut targets = extract_targets(&json);
        targets.sort();

        assert_eq!(targets, ["metadata:test", "tasks:lint", "tasks:test"]);
        assert_eq!(json.options.tags.unwrap(), "lint|test".to_string());
    }

    #[test]
    fn can_filter_by_shared_tag() {
        // Tag shared across multiple tasks in different projects
        let sandbox = create_query_sandbox();

        let assert = sandbox.run_bin(|cmd| {
            cmd.arg("query").arg("tasks").args(["--tags", "quality"]);
        });

        let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
        let mut targets = extract_targets(&json);
        targets.sort();

        assert_eq!(targets, ["metadata:test", "tasks:lint", "tasks:test"]);
    }

    #[test]
    fn can_filter_by_tags_no_match() {
        let sandbox = create_query_sandbox();

        let assert = sandbox.run_bin(|cmd| {
            cmd.arg("query")
                .arg("tasks")
                .args(["--tags", "nonexistent"]);
        });

        let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
        let targets = extract_targets(&json);

        assert!(targets.is_empty());
    }

    mod mql {
        use super::*;

        #[test]
        fn can_filter_with_query() {
            let sandbox = create_query_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("query").arg("tasks").arg("task=test");
            });

            let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
            let targets = extract_targets(&json);

            assert_eq!(targets, ["metadata:test", "tasks:test"]);
            assert_eq!(json.options.query.unwrap(), "task=test".to_string());
        }

        #[test]
        fn can_filter_by_affected_with_query() {
            let sandbox = create_query_sandbox();

            change_files(&sandbox, ["metadata/file.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("query")
                    .arg("tasks")
                    .arg("task=test")
                    .arg("--affected");
            });

            let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
            let targets = extract_targets(&json);

            assert_eq!(targets, ["metadata:test"]);
            assert_eq!(json.options.query.unwrap(), "task=test".to_string());
        }

        #[test]
        fn can_filter_by_task_tag_with_query() {
            let sandbox = create_query_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("query").arg("tasks").arg("taskTag=quality");
            });

            let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
            let targets = extract_targets(&json);

            assert_eq!(targets, ["metadata:test", "tasks:lint", "tasks:test"]);
        }

        #[test]
        fn can_filter_by_task_tag_glob_with_query() {
            let sandbox = create_query_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("query").arg("tasks").arg("taskTag~li*");
            });

            let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
            let targets = extract_targets(&json);

            assert_eq!(targets, ["tasks:lint"]);
        }
    }
}
