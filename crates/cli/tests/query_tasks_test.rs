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

    mod exclude_cached {
        use super::*;
        use httpmock::prelude::*;
        use moon_cache::{CacheContext, CacheEngine};
        use moon_task_runner::TaskRunCacheState;
        use starbase_utils::json;

        fn create_cache_sandbox() -> MoonSandbox {
            let sandbox = create_query_sandbox();

            sandbox.create_file("cache/src.txt", "source");
            sandbox.create_file("cache/test.txt", "test");
            sandbox.create_file(
                "cache/moon.yml",
                r#"tasks:
  build:
    command: 'noop'
    inputs: ['src.txt']
  test:
    command: 'noop'
    inputs: ['test.txt']
    deps: ['build']
  uncached:
    command: 'noop'
    inputs: ['src.txt']
    options:
      cache: false
  writes:
    script: 'echo built > out.txt'
    inputs: ['src.txt']
    outputs: ['out.txt']
  consumes:
    command: 'noop'
    inputs: ['test.txt']
    deps:
      - target: 'writes'
        cacheStrategy: 'outputs'
"#,
            );

            sandbox
        }

        fn query_targets(sandbox: &MoonSandbox, exclude_cached: bool) -> Vec<String> {
            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("query").arg("tasks").args(["--project", "cache"]);

                if exclude_cached {
                    cmd.arg("--exclude-cached");
                }
            });

            let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();

            if exclude_cached {
                assert!(json.options.exclude_cached);
            } else {
                assert!(!json.options.exclude_cached);
            }

            extract_targets(&json)
        }

        #[test]
        fn excludes_a_task_cached_only_on_the_remote() {
            let sandbox = create_cache_sandbox();
            sandbox
                .run_bin(|cmd| {
                    cmd.arg("run").arg("cache:writes");
                })
                .success();

            let engine = CacheEngine::new(CacheContext::new(sandbox.path())).unwrap();
            let state: TaskRunCacheState =
                json::read_file(engine.state.states_dir.join("cache/writes/lastRun.json")).unwrap();
            assert!(!state.hash.is_empty());
            let output = sandbox.path().join("cache/out.txt");
            std::fs::remove_file(&output).unwrap();
            std::fs::rename(
                sandbox.path().join(".moon/cache"),
                sandbox.path().join(".moon/previous-cache"),
            )
            .unwrap();

            assert!(query_targets(&sandbox, true).contains(&"cache:writes".to_owned()));

            let server = MockServer::start();
            let status = server.mock(|when, then| {
                when.method(GET).path("/status");
                then.status(200);
            });
            let remote_hit = server.mock(|when, then| {
                when.method(GET)
                    .path(format!("/query-test/ac/{}", state.hash));
                then.status(200)
                    .header("content-type", "application/json")
                    .body(r#"{"exitCode":0}"#);
            });

            let assert = sandbox.run_bin(|cmd| {
                cmd.args(["query", "tasks", "--project", "^cache$", "--id", "^writes$"])
                    .arg("--exclude-cached")
                    .env("MOON_REMOTE_API", "http")
                    .env("MOON_REMOTE_HOST", server.base_url())
                    .env("MOON_REMOTE_CACHE_INSTANCE_NAME", "query-test");
            });
            let result: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();

            assert.success();
            assert!(result.options.exclude_cached);
            assert!(extract_targets(&result).is_empty());
            assert!(!output.exists());
            status.assert_calls(1);
            remote_hit.assert_calls(1);
        }

        #[test]
        fn retains_cached_tasks_with_fingerprint_checks_without_running_the_checks() {
            let sandbox = create_cache_sandbox();
            sandbox.create_file(
                "fingerprint/moon.yml",
                r#"tasks:
  build:
    command: 'noop'
    inputs: ['src.txt']
    checks:
      - check: fingerprint
        script: 'echo fingerprint > marker.txt'
"#,
            );
            sandbox.create_file("fingerprint/src.txt", "source");
            sandbox
                .run_bin(|cmd| {
                    cmd.arg("run").arg("fingerprint:build");
                })
                .success();
            let marker = sandbox.path().join("fingerprint/marker.txt");
            std::fs::remove_file(&marker).unwrap();

            let assert = sandbox.run_bin(|cmd| {
                cmd.args([
                    "query",
                    "tasks",
                    "--project",
                    "fingerprint",
                    "--exclude-cached",
                ]);
            });
            let result: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();

            assert.success();
            assert_eq!(extract_targets(&result), ["fingerprint:build"]);
            assert!(!marker.exists());
        }

        #[test]
        fn leaves_results_unchanged_without_the_flag() {
            let sandbox = create_cache_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("run").arg("cache:build");
            });

            assert_eq!(
                query_targets(&sandbox, false),
                [
                    "cache:build",
                    "cache:consumes",
                    "cache:test",
                    "cache:uncached",
                    "cache:writes"
                ]
            );
        }

        #[test]
        fn excludes_tasks_that_have_already_been_cached() {
            let sandbox = create_cache_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("run").arg("cache:build").arg("cache:test");
            });

            assert_eq!(
                query_targets(&sandbox, true),
                ["cache:consumes", "cache:uncached", "cache:writes"]
            );
        }

        #[test]
        fn includes_a_task_again_after_its_inputs_change() {
            let sandbox = create_cache_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("run").arg("cache:build").arg("cache:test");
            });

            sandbox.create_file("cache/src.txt", "changed");

            let targets = query_targets(&sandbox, true);

            // `build` reads `src.txt`, so its hash changed. `test` only reads
            // `test.txt`, and its dependency on `build` is ignored because
            // `build` declares no outputs, so `test` stays cached.
            assert!(targets.contains(&"cache:build".to_string()));
            assert!(!targets.contains(&"cache:test".to_string()));
            assert!(targets.contains(&"cache:uncached".to_string()));
        }

        #[test]
        fn keeps_tasks_that_disable_caching() {
            let sandbox = create_cache_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("run").arg("cache:uncached");
            });

            assert!(query_targets(&sandbox, true).contains(&"cache:uncached".to_string()));
        }

        #[test]
        fn keeps_a_dependent_when_output_files_are_missing() {
            let sandbox = create_cache_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("run").arg("cache:writes").arg("cache:consumes");
            });

            assert!(!query_targets(&sandbox, true).contains(&"cache:consumes".to_string()));

            std::fs::remove_file(sandbox.path().join("cache/out.txt")).unwrap();

            let targets = query_targets(&sandbox, true);

            assert!(targets.contains(&"cache:consumes".to_string()));
        }

        #[test]
        fn works_with_affected() {
            let sandbox = create_cache_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("run").arg("cache:build").arg("cache:test");
            });

            change_files(&sandbox, ["cache/src.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("query").arg("tasks").args([
                    "--project",
                    "cache",
                    "--affected",
                    "--dependents",
                    "deep",
                    "--exclude-cached",
                ]);
            });

            let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
            let targets = extract_targets(&json);

            assert!(targets.contains(&"cache:build".to_string()));
            assert!(!targets.contains(&"cache:test".to_string()));
        }

        #[test]
        fn keeps_a_dependent_when_dependency_outputs_are_from_another_hash() {
            let sandbox = create_query_sandbox();

            sandbox.create_file(
                "stale/moon.yml",
                r#"tasks:
  writes:
    command: cp src.txt out.txt
    inputs: ['src.txt']
    outputs: ['out.txt']
  consumes:
    command: cp out.txt final.txt
    inputs: []
    outputs: ['final.txt']
    deps:
      - target: '~:writes'
        cacheStrategy: outputs
"#,
            );
            sandbox.create_file("stale/src.txt", "B");

            sandbox.run_bin(|cmd| {
                cmd.arg("run").arg("stale:writes");
            });

            sandbox.create_file("stale/src.txt", "A");

            sandbox.run_bin(|cmd| {
                cmd.arg("run").arg("stale:consumes");
            });

            sandbox.create_file("stale/src.txt", "B");

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("query")
                    .arg("tasks")
                    .args(["--project", "stale", "--exclude-cached"]);
            });

            let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
            let targets = extract_targets(&json);

            assert!(!targets.contains(&"stale:writes".to_string()));
            assert!(targets.contains(&"stale:consumes".to_string()));
        }

        #[test]
        fn keeps_a_dependent_when_the_dependency_is_not_cached() {
            let sandbox = create_query_sandbox();

            sandbox.create_file(
                "miss/moon.yml",
                r#"tasks:
  writes:
    command: cp src.txt out.txt
    inputs: ['src.txt']
    outputs: ['out.txt']
  consumes:
    command: cp out.txt final.txt
    inputs: []
    outputs: ['final.txt']
    deps:
      - target: '~:writes'
        cacheStrategy: outputs
"#,
            );
            sandbox.create_file("miss/src.txt", "A");

            sandbox.run_bin(|cmd| {
                cmd.arg("run").arg("miss:consumes");
            });

            sandbox.create_file("miss/src.txt", "C");

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("query")
                    .arg("tasks")
                    .args(["--project", "miss", "--exclude-cached"]);
            });

            let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
            let targets = extract_targets(&json);

            assert!(targets.contains(&"miss:writes".to_string()));
            assert!(targets.contains(&"miss:consumes".to_string()));
        }

        #[test]
        fn excludes_a_dependent_of_an_uncached_dependency() {
            let sandbox = create_query_sandbox();

            sandbox.create_file("hashdep/in.txt", "in");
            sandbox.create_file("hashdep/dep.txt", "dep");
            sandbox.create_file(
                "hashdep/moon.yml",
                r#"tasks:
  dep:
    command: cp dep.txt out.txt
    inputs: ['dep.txt']
    outputs: ['out.txt']
    options:
      cache: false
  parent:
    command: 'noop'
    inputs: ['in.txt']
    deps: ['dep']
"#,
            );

            sandbox.run_bin(|cmd| {
                cmd.arg("run").arg("hashdep:parent");
            });

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("query")
                    .arg("tasks")
                    .args(["--project", "hashdep", "--exclude-cached"]);
            });

            let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
            let targets = extract_targets(&json);

            assert!(targets.contains(&"hashdep:dep".to_string()));
            assert!(!targets.contains(&"hashdep:parent".to_string()));
        }

        #[test]
        fn keeps_a_dependent_when_ci_skips_the_dependency() {
            let sandbox = create_query_sandbox();

            sandbox.create_file("ciskip/in.txt", "in");
            sandbox.create_file("ciskip/dep.txt", "dep");
            sandbox.create_file(
                "ciskip/moon.yml",
                r#"tasks:
  dep:
    script: 'echo dep > out.txt'
    inputs: ['dep.txt']
    outputs: ['out.txt']
    options:
      runInCI: skip
  parent:
    command: 'noop'
    inputs: ['in.txt']
    deps: ['dep']
"#,
            );

            // Seed the cache with the dependency enabled, even on a CI runner.
            sandbox
                .run_bin(|cmd| {
                    cmd.arg("run")
                        .arg("ciskip:parent")
                        .env_remove("CI")
                        .env_remove("CI_NAME")
                        .env_remove("AZURE_PIPELINES")
                        .env_remove("GITHUB_ACTIONS");
                })
                .success();
            assert!(sandbox.path().join("ciskip/out.txt").is_file());

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("query")
                    .arg("tasks")
                    .args(["--project", "ciskip", "--exclude-cached"])
                    .env("CI", "true");
            });

            let json: QueryTasksResult = serde_json::from_str(assert.stdout().trim()).unwrap();
            let targets = extract_targets(&json);

            assert.success();
            assert!(targets.contains(&"ciskip:parent".to_string()));
        }
    }
}
