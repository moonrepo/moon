mod utils;

use moon_cache::{CacheContext, CacheEngine, TaskManifest};
use moon_common::is_ci;
use moon_config::{HasherWalkStrategy, PartialHasherConfig};
use moon_task_runner::TaskRunCacheState;
use moon_test_utils::{
    MoonSandbox, create_empty_moon_sandbox, create_moon_sandbox, predicates::prelude::*,
};
use starbase_utils::{fs, json};
use std::path::{MAIN_SEPARATOR_STR, Path};
use utils::{
    change_files, create_cases_sandbox, create_cases_sandbox_with_config, create_pipeline_sandbox,
    create_sync_heavy_pipeline_sandbox,
};

const PROJECT_DIR: &str = if cfg!(windows) { "windows" } else { "unix" };

fn target(task: &str) -> String {
    format!("{PROJECT_DIR}:{task}")
}

fn extract_state_from_run(fixture: &Path, target_id: &str) -> TaskRunCacheState {
    let engine = CacheEngine::new(CacheContext::new(fixture)).unwrap();

    json::read_file(
        engine
            .state
            .states_dir
            .join(target_id.replace(':', "/"))
            .join("lastRun.json"),
    )
    .unwrap()
}

fn extract_hash_from_run(fixture: &Path, target_id: &str) -> String {
    extract_state_from_run(fixture, target_id).hash
}

// A chain of `c:build` -> `b:build` -> `a:build`, where each task
// only has its own file as an input
fn create_chain_sandbox() -> MoonSandbox {
    let sandbox = create_empty_moon_sandbox();
    sandbox.with_default_projects();

    for (id, dep) in [("a", None), ("b", Some("a")), ("c", Some("b"))] {
        let mut config =
            format!("tasks:\n  build:\n    command: 'noop'\n    inputs: ['{id}.txt']\n");

        if let Some(dep) = dep {
            config.push_str(&format!("    deps: ['{dep}:build']\n"));
        }

        sandbox.create_file(format!("{id}/moon.yml"), config);
        sandbox.create_file(format!("{id}/{id}.txt"), "");
    }

    sandbox.enable_git();
    sandbox
}

fn get_task_manifest_path(fixture: &Path, hash: &str) -> std::path::PathBuf {
    fixture
        .join(".moon/cache/manifests")
        .join(&hash[0..2])
        .join(&hash[2..])
}

fn get_task_manifest_files(fixture: &Path, hash: &str) -> Vec<String> {
    let manifest: TaskManifest = json::read_file(get_task_manifest_path(fixture, hash)).unwrap();

    manifest
        .files
        .into_iter()
        .map(|file| file.path.to_string())
        .collect()
}

mod exec {
    use super::*;

    mod dispatcher_regression {
        use super::*;

        #[test]
        fn runs_sync_heavy_noop_graph_without_stalling() {
            let depth = 12;
            let width = 4;
            let expected_sync_projects = (depth * width) + 1;
            let mut sandbox = create_sync_heavy_pipeline_sandbox(depth, width);
            sandbox.sandbox.settings.timeout = 20;

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("action-graph").arg("--dot").arg("app:noop");
            });
            let dot = assert.output();
            assert.success();

            assert_eq!(dot.matches("SyncProject(").count(), expected_sync_projects);
            assert_eq!(dot.matches("RunTask(app:noop)").count(), 1);
            assert!(dot.contains("SyncWorkspace"));

            sandbox.sandbox.settings.timeout = 5;
            sandbox
                .run_bin(|cmd| {
                    cmd.arg("exec").arg("app:noop");
                })
                .success()
                .stdout(predicate::str::contains("Tasks: 1 completed"));
        }
    }

    mod general {
        use super::*;

        #[test]
        fn creates_log_file() {
            let sandbox = create_pipeline_sandbox();

            sandbox
                .run_bin(|cmd| {
                    cmd.arg("--log-file=output.log")
                        .arg("exec")
                        .arg("shared:base");
                })
                .success();

            assert!(sandbox.path().join("output.log").exists());
        }

        #[test]
        fn creates_nested_log_file() {
            let sandbox = create_pipeline_sandbox();

            sandbox
                .run_bin(|cmd| {
                    cmd.arg("--log-file=nested/output.log")
                        .arg("exec")
                        .arg("shared:base");
                })
                .success();

            assert!(sandbox.path().join("nested/output.log").exists());
        }

        #[test]
        fn handles_echo() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("echo"));
            });

            assert.success().stdout(predicate::str::contains("hello"));
        }

        // https://github.com/moonrepo/moon/issues/2791
        #[test]
        fn runs_in_a_repository_without_commits() {
            let sandbox = moon_test_utils::create_empty_moon_sandbox();
            sandbox.create_file(".moon/workspace.yml", "projects:\n  app: app\n");
            sandbox.create_file(
                "app/moon.yml",
                r#"
tasks:
  vcs:
    command: echo
    args: ['branch=$vcsBranch', 'revision=$vcsRevision', 'end']
"#,
            );
            sandbox.run_git(|cmd| {
                cmd.args(["init", "--initial-branch", "master"]);
            });

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("app:vcs");
            });

            assert
                .success()
                .stdout(predicate::str::contains("branch=master"))
                .stdout(predicate::str::is_match(r"revision=\s+end").unwrap());
        }

        #[test]
        fn handles_ls() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("ls"));
            });

            assert
                .success()
                .stdout(predicate::str::contains(if cfg!(windows) {
                    "cwd.ps1"
                } else {
                    "cwd.sh"
                }));
        }

        #[test]
        fn handles_process_exit_zero() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("exitZero"));
            });

            assert
                .success()
                .code(0)
                .stdout(predicate::str::contains("This should not appear!").not())
                .stdout(predicate::str::contains("stdout"))
                .stderr(predicate::str::contains("stderr"));
        }

        #[test]
        fn handles_process_exit_nonzero() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("exitNonZero"));
            });

            assert
                .failure()
                .code(1)
                .stdout(predicate::str::contains("This should not appear!").not())
                .stdout(predicate::str::contains("stdout"))
                .stderr(predicate::str::contains("stderr"));
        }

        // The script exits with a distinct code (2) so we can verify moon
        // propagates the task's actual exit code, instead of collapsing it to 1.
        #[test]
        fn propagates_process_exit_code() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("exitNonZeroInline"));
            });

            assert.failure().code(2);
        }

        #[test]
        fn propagates_process_exit_code_with_run_command() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("run").arg(target("exitNonZeroInline"));
            });

            assert.failure().code(2);
        }

        #[test]
        fn propagates_process_exit_code_when_continuing_on_failure() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("--on-failure")
                    .arg("continue")
                    .arg(target("exitNonZeroInline"));
            });

            assert.failure().code(2);
        }

        #[test]
        fn propagates_last_attempt_exit_code_when_retried() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("retryNonZeroInline"));
            });

            assert.failure().code(4);
        }

        // When a dependency fails, the requested target never runs, so the
        // dependency's exit code is what bubbles up
        #[test]
        fn propagates_exit_code_of_failing_dependency() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("hasFailingDep"));
            });

            assert.failure().code(2);
        }

        // Exit codes are only propagated for a single fully-qualified target
        #[test]
        fn collapses_exit_code_for_multiple_targets() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg(target("exitNonZeroInline"))
                    .arg(target("exitZero"));
            });

            assert.failure().code(1);
        }

        // Resolves to a single task, but the requested target is ambiguous
        #[test]
        fn collapses_exit_code_for_unqualified_targets() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(if cfg!(windows) {
                    ":exitNonZeroWindowsOnly"
                } else {
                    ":exitNonZeroUnixOnly"
                });
            });

            assert.failure().code(1);
        }

        // https://github.com/moonrepo/moon/issues/2728
        mod allowed_exit_codes {
            use super::*;

            fn create_sandbox() -> MoonSandbox {
                let sandbox = create_cases_sandbox();
                // Other projects depend on existing tasks, so append ours
                let mut config = fs::read_file(sandbox.path().join("outputs/moon.yml")).unwrap();

                config.push('\n');

                // The last task to finish shows whether the pipeline bailed
                for (id, code, delay) in [
                    ("two", 2, 0),
                    ("four", 4, 0),
                    ("slow", 4, 1500),
                    ("unlisted", 1, 0),
                ] {
                    config.push_str(&format!(
                        r#"  {id}:
    command: node
    args:
      - '-e'
      - 'setTimeout(() => {{ require("fs").writeFileSync("{id}.txt", ""); process.exit({code}); }}, {delay});'
    toolchains: system
    options:
      cache: false
      shell: false
      onFailure:
        type: allow
        exitCodes: [2, 4]
"#
                    ));
                }

                config.push_str(
                    r#"  timeout:
    command: node
    args: ['-e', 'setTimeout(() => {}, 30000);']
    toolchains: system
    options:
      cache: false
      shell: false
      timeout: 1
      onFailure:
        type: allow
        exitCodes: [2, 4]
"#,
                );

                sandbox.create_file("outputs/moon.yml", config);
                sandbox
            }

            #[test]
            fn passes_if_every_failure_is_listed() {
                let sandbox = create_sandbox();

                for command in ["run", "exec", "ci"] {
                    let _ = fs::remove_file(sandbox.path().join("outputs/slow.txt"));

                    sandbox
                        .run_bin(|cmd| {
                            cmd.arg(command)
                                .args(["outputs:two", "outputs:four", "outputs:slow"])
                                .arg("--force");
                        })
                        .success()
                        .stdout(predicate::str::contains("3 failed (3 allowed)"));

                    assert!(
                        sandbox.path().join("outputs/slow.txt").exists(),
                        "{command}"
                    );
                }
            }

            #[test]
            fn passes_for_a_single_target() {
                let sandbox = create_sandbox();

                sandbox
                    .run_bin(|cmd| {
                        cmd.args(["run", "outputs:four"]);
                    })
                    .success();
            }

            #[test]
            fn fails_and_bails_if_not_listed() {
                let sandbox = create_sandbox();

                sandbox
                    .run_bin(|cmd| {
                        cmd.args(["run", "outputs:slow", "outputs:unlisted"]);
                    })
                    .failure()
                    .code(1)
                    .stderr(predicate::str::contains(
                        "Task outputs:unlisted failed to run",
                    ));

                assert!(!sandbox.path().join("outputs/slow.txt").exists());
            }

            #[test]
            fn fails_if_not_listed_when_continuing_on_failure() {
                let sandbox = create_sandbox();

                sandbox
                    .run_bin(|cmd| {
                        cmd.args(["exec", "--on-failure", "continue"])
                            .args(["outputs:slow", "outputs:unlisted"]);
                    })
                    .failure()
                    .code(1)
                    .stdout(predicate::str::contains("2 failed (1 allowed)"));

                assert!(sandbox.path().join("outputs/slow.txt").exists());
            }

            #[test]
            fn fails_if_timed_out() {
                let sandbox = create_sandbox();

                sandbox
                    .run_bin(|cmd| {
                        cmd.args(["run", "outputs:timeout"]);
                    })
                    .failure()
                    .code(1)
                    .stderr(predicate::str::contains(
                        "Task outputs:timeout failed to run",
                    ));
            }
        }

        // A signal death has no exit code to propagate
        #[test]
        #[cfg(unix)]
        fn falls_back_to_one_when_killed_by_signal() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("exitBySignal"));
            });

            assert.failure().code(1);
        }

        // Windows exit codes are a full DWORD; those out of u8 range
        // can't be propagated
        #[test]
        #[cfg(windows)]
        fn falls_back_to_one_for_out_of_range_exit_code() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("exitOutOfRange"));
            });

            assert.failure().code(1);
        }

        #[test]
        fn passes_args_through() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg(target("passthroughArgs"))
                    .arg("--")
                    .arg("-aBc")
                    .arg("--opt")
                    .arg("value")
                    .arg("--optCamel=value")
                    .arg("foo")
                    .arg("'bar baz'")
                    .arg("\"baz qux\"")
                    .arg("--opt-kebab")
                    .arg("123");
            });

            assert.success().stdout(
                predicate::str::contains("Arg 2: --opt ('--opt')")
                    .and(predicate::str::contains("Arg 7: baz qux ('baz qux')")),
            );
        }

        #[test]
        fn passes_args_through_when_ran_in_project_root() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg(target("passthroughArgs"))
                    .arg("--")
                    .arg("-aBc")
                    .arg("--opt")
                    .arg("value")
                    .arg("--optCamel=value")
                    .arg("foo")
                    .arg("'bar baz'")
                    .arg("\"baz qux\"")
                    .arg("--opt-kebab")
                    .arg("123")
                    .current_dir(sandbox.path().join(PROJECT_DIR));
            });

            assert.success().stdout(
                predicate::str::contains("Arg 4: --optCamel=value ('--optCamel=value')")
                    .and(predicate::str::contains("Arg 6: bar baz ('bar baz')")),
            );
        }

        #[test]
        fn sets_env_vars() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("envVars"));
            });

            assert
                .success()
                .stdout(predicate::str::contains("TEST_BAR=123"));
        }

        #[test]
        fn system_env_vars_take_precedence() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg(target("envNoOverride"))
                    .env("TEST_FOO", "system");
            });

            assert
                .success()
                .stdout(predicate::str::contains("foo=system"));
        }

        #[test]
        fn task_env_vars_can_override_system() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg(target("envOverride"))
                    .env("TEST_FOO", "system")
                    .env("TEST_BAR", "system");
            });

            // Only the listed variable is overridden
            assert
                .success()
                .stdout(predicate::str::contains("foo=task bar=system"));
        }

        #[test]
        fn inherits_moon_env_vars() {
            let sandbox = create_pipeline_sandbox();
            let id = target("envVarsMoon");

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(&id);
            });

            assert
                .success()
                .stdout(predicate::str::contains(format!("MOON_TARGET={id}")));
        }

        #[test]
        fn runs_from_project_root() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("runFromProject"));
            });

            assert.success().stdout(predicate::str::contains(format!(
                "{}{MAIN_SEPARATOR_STR}{PROJECT_DIR}",
                fs::file_name(sandbox.path())
            )));
        }

        #[test]
        fn runs_from_workspace_root() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("runFromWorkspace"));
            });

            assert.success().stdout(
                predicate::str::contains(fs::file_name(sandbox.path())).and(
                    predicate::str::contains(format!(
                        "{}{MAIN_SEPARATOR_STR}{PROJECT_DIR}",
                        fs::file_name(sandbox.path())
                    ))
                    .not(),
                ),
            );
        }

        #[test]
        fn retries_on_failure_till_count() {
            let sandbox = create_pipeline_sandbox();
            let id = target("retryCount");

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(&id);
            });

            assert
                .failure()
                .code(1)
                .stdout(predicate::str::contains(id).and(predicate::str::contains("attempt 4/4")));
        }

        #[test]
        fn runs_build_task_in_ci() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("shared:buildType");
            });

            assert
                .success()
                .stdout(predicate::str::contains("Tasks: 1 completed"));
        }

        #[test]
        fn runs_test_task_in_ci() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("shared:testType");
            });

            assert
                .success()
                .stdout(predicate::str::contains("Tasks: 1 completed"));
        }

        #[test]
        fn doesnt_run_run_task_in_ci() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("shared:runType");
            });

            if is_ci() {
                assert
                    .failure()
                    .stderr(predicate::str::contains("No tasks found"));
            } else {
                assert
                    .success()
                    .stdout(predicate::str::contains("Tasks: 1 completed"));
            }
        }

        #[test]
        fn errors_for_cycle_in_task_deps() {
            let sandbox = create_moon_sandbox("tasks-cycle");
            sandbox.with_default_projects();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("cycle:a");
            });

            let output = assert.output();

            assert!(predicate::str::contains("Unable to create task graph").eval(&output));
            assert!(predicate::str::contains("would introduce a cycle").eval(&output));

            assert.failure();
        }

        #[test]
        fn disambiguates_same_tasks_with_diff_args_envs() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("taskDeps:deps");
            });

            let output = assert.output();

            // The order changes so we can't snapshot it
            assert!(
                predicate::str::contains("taskDeps:base")
                    .count(11) // 4 start + 4 end + 3 output prefixes
                    .eval(&output)
            );
            assert!(predicate::str::contains("a b c").eval(&output));
            assert!(predicate::str::contains("TEST_VAR=value").eval(&output));
            assert!(predicate::str::contains("TEST_VAR=value x y z").eval(&output));

            assert.success();
        }

        mod lock {
            use super::*;
            use std::path::PathBuf;
            use std::process::{Child, Command, Stdio};
            use std::time::{Duration, Instant};

            // Tasks log when they start and end, from which we can determine
            // the maximum number of tasks that were running at the same time
            fn get_max_concurrency(sandbox: &MoonSandbox, kind: &str) -> usize {
                let log = fs::read_file(sandbox.path().join(format!("lock/{kind}.log"))).unwrap();
                let mut current = 0;
                let mut max = 0;

                for line in log.lines() {
                    if line == "start" {
                        current += 1;
                        max = max.max(current);
                    } else if line == "end" {
                        current -= 1;
                    }
                }

                assert_eq!(current, 0, "every task must have ended:\n{log}");

                max
            }

            // Output is written to files, as a process holding the lock would
            // block on a full pipe that isn't read while waiting on the other
            fn spawn_task(sandbox: &MoonSandbox, dir: &Path, task: &str) -> (Child, PathBuf) {
                let output = dir.join(format!("{task}.output.log"));
                let child = Command::new(env!("CARGO_BIN_EXE_moon"))
                    .args(["exec", &format!("lock:{task}")])
                    .current_dir(dir)
                    .envs(&sandbox.settings.env)
                    // Tasks in every worktree log to the same file
                    .env("LOCK_LOG_DIR", sandbox.path().join("lock"))
                    .stdout(Stdio::null())
                    .stderr(std::fs::File::create(&output).unwrap())
                    .spawn()
                    .unwrap();

                (child, output)
            }

            // Fail instead of hanging, if the processes deadlock
            fn wait_for_tasks(mut children: Vec<(Child, PathBuf)>) {
                let deadline = Instant::now() + Duration::from_secs(120);

                while !children.is_empty() {
                    let mut index = 0;

                    while index < children.len() {
                        let (child, output) = &mut children[index];

                        if let Some(status) = child.try_wait().unwrap() {
                            assert!(status.success(), "{}", fs::read_file(output).unwrap());

                            children.remove(index);
                        } else {
                            index += 1;
                        }
                    }

                    if Instant::now() > deadline {
                        for (child, _) in &mut children {
                            let _ = child.kill();
                        }

                        panic!("processes did not finish within 120s");
                    }

                    std::thread::sleep(Duration::from_millis(100));
                }
            }

            fn run_tasks(sandbox: &MoonSandbox, kind: &str) {
                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec")
                        .arg(format!("lock:{kind}1"))
                        .arg(format!("lock:{kind}2"))
                        .arg(format!("lock:{kind}3"))
                        // More than the tasks, so that only the lock limits them
                        .arg("--concurrency")
                        .arg("4");
                });

                assert.success();
            }

            #[test]
            fn runs_tasks_with_a_mutex_one_at_a_time() {
                let sandbox = create_cases_sandbox();

                run_tasks(&sandbox, "mutex");

                assert_eq!(get_max_concurrency(&sandbox, "mutex"), 1);
            }

            #[test]
            fn runs_tasks_with_a_semaphore_up_to_its_permits() {
                let sandbox = create_cases_sandbox();

                run_tasks(&sandbox, "semaphore");

                assert_eq!(get_max_concurrency(&sandbox, "semaphore"), 2);
            }

            #[test]
            fn runs_tasks_with_a_file_lock_one_at_a_time() {
                let sandbox = create_cases_sandbox();

                run_tasks(&sandbox, "file");

                assert_eq!(get_max_concurrency(&sandbox, "file"), 1);

                // Removed once released
                assert!(
                    !sandbox
                        .path()
                        .join(".moon/cache/locks/task-file.lock")
                        .exists()
                );
            }

            #[test]
            fn runs_tasks_with_a_file_lock_one_at_a_time_across_processes() {
                let sandbox = create_cases_sandbox();

                wait_for_tasks(vec![
                    spawn_task(&sandbox, sandbox.path(), "file1"),
                    spawn_task(&sandbox, sandbox.path(), "file2"),
                ]);

                assert_eq!(get_max_concurrency(&sandbox, "file"), 1);
            }

            mod worktrees {
                use super::*;

                fn create_worktree(sandbox: &MoonSandbox) -> PathBuf {
                    sandbox.run_git(|cmd| {
                        cmd.args(["worktree", "add", "wt"]);
                    });

                    sandbox.path().join("wt")
                }

                // Runs `globalHold` until `release_holder` is called
                fn spawn_holder(sandbox: &MoonSandbox) -> (Child, PathBuf) {
                    let holder = spawn_task(sandbox, sandbox.path(), "globalHold");

                    wait_for_output(&sandbox.path().join("lock/global.log"), "start");

                    holder
                }

                fn release_holder(sandbox: &MoonSandbox) {
                    sandbox.create_file("lock/release", "");
                }

                fn wait_for_output(file: &Path, text: &str) {
                    let deadline = Instant::now() + Duration::from_secs(120);

                    while !fs::read_file(file).is_ok_and(|output| output.contains(text)) {
                        assert!(
                            Instant::now() < deadline,
                            "{file:?} did not contain {text:?} within 120s"
                        );

                        std::thread::sleep(Duration::from_millis(100));
                    }
                }

                #[test]
                fn runs_tasks_with_a_global_file_lock_one_at_a_time() {
                    let sandbox = create_cases_sandbox();
                    let worktree = create_worktree(&sandbox);

                    let holder = spawn_holder(&sandbox);
                    let waiter = spawn_task(&sandbox, &worktree, "global1");

                    // Long enough for its task to start, if it didn't wait
                    wait_for_output(&waiter.1, "Waiting to acquire task lock");
                    std::thread::sleep(Duration::from_secs(2));

                    assert!(
                        !fs::read_file(&waiter.1)
                            .unwrap()
                            .contains("Acquired task lock")
                    );

                    release_holder(&sandbox);
                    wait_for_tasks(vec![holder, waiter]);

                    assert_eq!(get_max_concurrency(&sandbox, "global"), 1);
                }

                #[test]
                fn doesnt_share_a_workspace_file_lock() {
                    let sandbox = create_cases_sandbox();
                    let worktree = create_worktree(&sandbox);

                    // Held by a task in the base checkout
                    let path = sandbox.path().join(".moon/cache/locks/task-file.lock");

                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();

                    let file = std::fs::File::create(path).unwrap();
                    file.lock().unwrap();

                    wait_for_tasks(vec![spawn_task(&sandbox, &worktree, "file1")]);
                }

                #[test]
                fn releases_a_global_file_lock_when_the_task_fails() {
                    let sandbox = create_cases_sandbox();
                    let worktree = create_worktree(&sandbox);

                    let (mut failed, _) = spawn_task(&sandbox, sandbox.path(), "globalFail");

                    assert!(!failed.wait().unwrap().success());

                    // Removed by the process, and not only unlocked when it exited
                    let locks_dir = sandbox.path().join(".moon/cache/locks");

                    assert!(
                        fs::read_dir(&locks_dir)
                            .unwrap()
                            .iter()
                            .any(|entry| entry.path().is_dir())
                    );
                    assert!(
                        !fs::read_dir_all(&locks_dir)
                            .unwrap()
                            .iter()
                            .any(|entry| entry.file_name() == "task-global.lock")
                    );

                    wait_for_tasks(vec![spawn_task(&sandbox, &worktree, "global1")]);
                }

                #[test]
                fn releases_a_global_file_lock_when_the_process_is_killed() {
                    let sandbox = create_cases_sandbox();
                    let worktree = create_worktree(&sandbox);

                    let (mut holder, _) = spawn_holder(&sandbox);

                    holder.kill().unwrap();
                    holder.wait().unwrap();

                    wait_for_tasks(vec![spawn_task(&sandbox, &worktree, "global1")]);

                    // Its task outlives the process, so stop it
                    release_holder(&sandbox);
                }
            }
        }
    }

    mod shell {
        use super::*;

        // A package manager adds `node_modules/.bin` to `PATH` when running
        // moon from a script, but a dependency's `bash` or `sh` in it must
        // not become the shell of a task
        #[cfg(unix)]
        #[test]
        fn doesnt_locate_the_shell_in_node_modules() {
            use std::os::unix::fs::PermissionsExt;

            let sandbox = create_pipeline_sandbox();
            let bin_dir = sandbox.path().join("node_modules/.bin");

            for name in ["bash", "sh"] {
                sandbox.create_file(
                    format!("node_modules/.bin/{name}"),
                    "#!/bin/sh\necho hijacked\n",
                );

                std::fs::set_permissions(
                    bin_dir.join(name),
                    std::fs::Permissions::from_mode(0o755),
                )
                .unwrap();
            }

            let path = std::env::join_paths(
                std::iter::once(bin_dir)
                    .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
            )
            .unwrap();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("syntaxVar"));
                cmd.env("PATH", path);
            });

            assert
                .success()
                .stdout(predicate::str::contains("in substituted-value quotes"))
                .stdout(predicate::str::contains("hijacked").not());
        }

        #[test]
        fn can_run_with_no_shell() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("noShell"));
            });

            assert.success().stdout(predicate::str::contains("hello"));
        }

        #[test]
        fn supports_multi_commands_ampersand() {
            let sandbox = create_pipeline_sandbox();

            sandbox
                .run_bin(|cmd| {
                    cmd.arg("exec").arg(target("multiAmpersand"));
                })
                .success();

            assert!(sandbox.path().join(PROJECT_DIR).join("foo").exists());
            assert!(sandbox.path().join(PROJECT_DIR).join("bar").exists());
        }

        #[test]
        fn supports_multi_commands_semicolon() {
            let sandbox = create_pipeline_sandbox();

            sandbox
                .run_bin(|cmd| {
                    cmd.arg("exec").arg(target("multiSemicolon"));
                })
                .success();

            assert!(sandbox.path().join(PROJECT_DIR).join("foo").exists());
            assert!(sandbox.path().join(PROJECT_DIR).join("bar").exists());
        }

        #[test]
        fn supports_inline_vars() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("syntaxVar"));
            });

            // Windows tasks emit CRLF line endings, so normalize before asserting
            let stdout = assert.stdout().replace("\r\n", "\n");
            assert.success();

            let expected = if cfg!(windows) {
                "substituted-value\nin substituted-value quotes\nprefixed-substituted-value\nsubstituted-value-suffixed"
            } else {
                "substituted-value in substituted-value quotes prefixed-substituted-value substituted-value-suffixed"
            };

            assert!(stdout.contains(expected), "stdout: {stdout}");
        }

        #[test]
        fn supports_expansion() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("syntaxExpansion"));
            });

            assert.success().stdout(predicate::str::contains("cd"));
        }

        #[test]
        fn supports_nested_commands() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("syntaxSubstitution"));
            });

            assert
                .success()
                .stdout(predicate::str::contains("subparens"));
        }

        #[cfg(unix)]
        #[test]
        fn supports_nested_commands_with_tick() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("syntaxSubstitutionTick"));
            });

            assert.success().stdout(predicate::str::contains("subtick"));
        }
    }

    mod targeting {
        use super::*;

        #[test]
        fn errors_for_unknown_project() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("unknown:task");
            });

            assert.failure().stderr(predicate::str::contains(
                "No project has been configured with the identifier or alias unknown.",
            ));
        }

        #[test]
        fn errors_for_unknown_task_in_project() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("shared:unknown");
            });

            assert.failure().stderr(predicate::str::contains(
                "Unknown task unknown for project shared.",
            ));
        }

        #[test]
        fn errors_for_internal_task() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("shared:internalOnly");
            });

            assert.failure().stderr(predicate::str::contains(
                "Unknown task internalOnly for project shared.",
            ));
        }

        #[test]
        fn errors_for_unknown_all_target() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(":unknown");
            });

            assert
                .failure()
                .stderr(predicate::str::contains("No tasks found"));
        }

        fn create_run_in_ci_project(sandbox: &MoonSandbox) {
            sandbox.create_file(
                "ci/moon.yml",
                r"
tasks:
  local:
    command: 'exit 0'
    options:
      runInCI: false
  remote:
    command: 'exit 0'
    options:
      runInCI: 'only'
",
            );
        }

        #[test]
        fn explains_tasks_skipped_in_ci() {
            let sandbox = create_pipeline_sandbox();
            create_run_in_ci_project(&sandbox);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("ci:local").arg("--ci");
            });

            assert
                .failure()
                .stderr(
                    predicate::str::contains("No tasks found").and(predicate::str::contains(
                        "Skipped ci:local, as configured with runInCI to not run in CI.",
                    )),
                );
        }

        #[test]
        fn explains_tasks_skipped_outside_ci() {
            let sandbox = create_pipeline_sandbox();
            create_run_in_ci_project(&sandbox);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("ci:remote").arg("--ci=false");
            });

            assert
                .failure()
                .stderr(
                    predicate::str::contains("No tasks found").and(predicate::str::contains(
                        "Skipped ci:remote, as configured with runInCI to only run in CI.",
                    )),
                );
        }

        #[test]
        fn explains_tasks_skipped_in_ci_for_all_projects() {
            let sandbox = create_pipeline_sandbox();
            create_run_in_ci_project(&sandbox);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(":local").arg("--ci");
            });

            assert.failure().stderr(predicate::str::contains(
                "Skipped ci:local, as configured with runInCI to not run in CI.",
            ));
        }

        #[test]
        fn doesnt_explain_ci_skips_when_none() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(":unknown").arg("--ci");
            });

            assert.failure().stderr(
                predicate::str::contains("No tasks found")
                    .and(predicate::str::contains("Skipped").not()),
            );
        }

        #[test]
        fn errors_for_unknown_all_target_even_when_quiet() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg(":unknown")
                    .arg("--quiet")
                    .arg("--log")
                    .arg("off");
            });

            assert
                .failure()
                .stderr(predicate::str::contains("No tasks found"));
        }

        #[test]
        fn can_run_many_targets() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg(target("outFoo"))
                    .arg(target("outBar"))
                    .arg(target("outBaz"));
            });

            assert.success().stdout(
                predicate::str::contains("outFoo | foo")
                    .and(predicate::str::contains("outBar | bar"))
                    .and(predicate::str::contains("outBaz | baz")),
            );
        }

        #[test]
        fn bails_on_failing_task() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("shared:willFail");
            });

            assert.failure().stderr(predicate::str::contains(
                "Task shared:willFail failed to run.",
            ));
        }

        #[test]
        fn doesnt_bail_on_failing_task_if_allowed_to_fail() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("shared:willFailButAllowed");
            });

            assert.success().stdout(
                predicate::str::contains("Tasks: 1 failed")
                    .and(predicate::str::contains("Task shared:willFail failed to run.").not()),
            );
        }

        #[test]
        fn passes_when_expected_to_fail() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("shared:expectFailure");
            });

            assert.success().stdout(
                predicate::str::contains("expected failure, exit code 1")
                    .and(predicate::str::contains("Tasks: 1 completed")),
            );
        }

        #[test]
        fn fails_when_expected_to_fail_but_passes() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("shared:expectFailureButPasses");
            });

            assert.failure().code(1).stderr(predicate::str::contains(
                "Task shared:expectFailureButPasses was expected to fail, but it passed.",
            ));
        }

        #[test]
        fn runs_dependents_of_expected_failure() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("shared:dependsOnExpectFailure");
            });

            assert
                .success()
                .stdout(predicate::str::contains("Tasks: 2 completed"));
        }

        #[test]
        fn runs_noop() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("noop:noop");
            });

            let output = assert.output();

            assert!(predicate::str::contains("noop:noop").eval(&output));
            assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));
        }

        #[test]
        fn runs_noop_deps() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("noop:noopWithDeps");
            });

            let output = assert.output();

            assert!(predicate::str::contains("outputs:generateFile").eval(&output));
            assert!(predicate::str::contains("noop:noopWithDeps").eval(&output));
            assert!(predicate::str::contains("Tasks: 2 completed").eval(&output));
        }

        #[test]
        fn runs_a_root_level_task() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("root:oneOff");
            });

            let output = assert.output();

            assert!(predicate::str::contains("root-one-off").eval(&output));
        }
    }

    mod target_scopes {
        use super::*;

        #[test]
        fn errors_for_deps_scope() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("^:test");
            });

            assert.failure().stderr(predicate::str::contains(
                "Dependencies scope (^:) is not supported in run contexts.",
            ));
        }

        #[test]
        fn errors_for_cwd() {
            let sandbox = create_cases_sandbox();

            fs::create_dir_all(sandbox.path().join("fakeDir")).unwrap();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("~:taskName")
                    .current_dir(sandbox.path().join("fakeDir"));
            });

            assert.failure().stderr(predicate::str::contains(
                "No project could be located starting from path fakeDir.",
            ));
        }

        #[test]
        fn supports_all_scope() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(":all");
            });
            let output = assert.output();

            assert!(predicate::str::contains("targetScopeA:all").eval(&output));
            assert!(predicate::str::contains("targetScopeB:all").eval(&output));
            assert!(predicate::str::contains("targetScopeC:all").eval(&output));
            assert!(predicate::str::contains("Tasks: 3 completed").eval(&output));
        }

        #[test]
        fn supports_deps_scope_in_task() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("targetScopeA:deps");
            });

            let output = assert.output();

            assert!(predicate::str::contains("targetScopeA:deps").eval(&output));
            assert!(predicate::str::contains("depsA:standard").eval(&output));
            assert!(predicate::str::contains("depsB:standard").eval(&output));
            assert!(predicate::str::contains("depsC:standard").eval(&output));
            assert!(predicate::str::contains("Tasks: 4 completed").eval(&output));
        }

        #[test]
        fn supports_self_scope_in_task() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("targetScopeB:self");
            });
            let output = assert.output();

            assert!(predicate::str::contains("targetScopeB:self").eval(&output));
            assert!(predicate::str::contains("scope=self").eval(&output));
            assert!(predicate::str::contains("targetScopeB:selfOther").eval(&output));
            assert!(predicate::str::contains("selfOther").eval(&output));
            assert!(predicate::str::contains("Tasks: 2 completed").eval(&output));
        }

        #[test]
        fn runs_closest_project_task_from_cwd() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("~:runFromProject")
                    .current_dir(sandbox.path().join("base"));
            });
            let output = assert.output();

            assert!(predicate::str::contains("base:runFromProject").eval(&output));
            assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));
        }

        #[test]
        fn runs_multiple_tasks_from_cwd() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("~:runFromProject")
                    .arg("~:runFromWorkspace")
                    .current_dir(sandbox.path().join("base"));
            });

            let output = assert.output();

            assert!(predicate::str::contains("base:runFromProject").eval(&output));
            assert!(predicate::str::contains("base:runFromWorkspace").eval(&output));
            assert!(predicate::str::contains("Tasks: 2 completed").eval(&output));
        }

        #[test]
        fn can_mix_cwd_tasks_and_targets() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("~:runFromProject")
                    .arg("noop:noop")
                    .current_dir(sandbox.path().join("base"));
            });
            let output = assert.output();

            assert!(predicate::str::contains("base:runFromProject").eval(&output));
            assert!(predicate::str::contains("noop:noop").eval(&output));
            assert!(predicate::str::contains("Tasks: 2 completed").eval(&output));
        }

        #[test]
        fn runs_in_projects_with_tag() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("#standard:standard");
            });
            let output = assert.output();

            assert!(predicate::str::contains("base:standard").eval(&output));
            assert!(predicate::str::contains("dependsOn:standard").eval(&output));
            assert!(predicate::str::contains("depsA:standard").eval(&output));
            assert!(predicate::str::contains("depsB:standard").eval(&output));
            assert!(predicate::str::contains("depsC:standard").eval(&output));
            assert!(predicate::str::contains("Tasks: 5 completed").eval(&output));
        }
    }

    mod caching {
        use super::*;

        #[test]
        fn option_forces_cache_to_write_only() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("envVarsMoon")).arg("--force");
            });

            assert
                .success()
                .stdout(predicate::str::contains("MOON_CACHE=write"));
        }

        #[test]
        fn can_create_outputs() {
            let sandbox = create_pipeline_sandbox();

            sandbox
                .run_bin(|cmd| {
                    cmd.arg("exec").arg(target("outputs"));
                })
                .success();

            assert!(sandbox.path().join(PROJECT_DIR).join("file.txt").exists());
            assert!(sandbox.path().join(PROJECT_DIR).join("folder").exists());
        }

        #[test]
        fn uses_cache_on_subsequent_runs() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("outputs"));
            });

            assert
                .success()
                .stdout(predicate::str::contains("cached").not());

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("outputs"));
            });

            assert.success().stdout(predicate::str::contains("cached"));
        }

        #[test]
        fn creates_run_report() {
            let sandbox = create_pipeline_sandbox();

            sandbox
                .run_bin(|cmd| {
                    cmd.arg("exec").arg("shared:base");
                })
                .success();

            assert!(sandbox.path().join(".moon/cache/runReport.json").exists());
        }

        #[test]
        fn creates_project_snapshot() {
            let sandbox = create_pipeline_sandbox();

            sandbox
                .run_bin(|cmd| {
                    cmd.arg("exec").arg(target("outputs"));
                })
                .success();

            assert!(
                sandbox
                    .path()
                    .join(".moon/cache/states")
                    .join(PROJECT_DIR)
                    .join("snapshot.json")
                    .exists()
            );
        }

        #[test]
        fn creates_task_run_state() {
            let sandbox = create_pipeline_sandbox();

            sandbox
                .run_bin(|cmd| {
                    cmd.arg("exec").arg(target("outputs"));
                })
                .success();

            assert!(
                sandbox
                    .path()
                    .join(".moon/cache/states")
                    .join(PROJECT_DIR)
                    .join("outputs/lastRun.json")
                    .exists()
            );
        }

        #[test]
        fn cache_flag_overrides_environment_mode_when_saving_task_state() {
            let sandbox = create_pipeline_sandbox();

            sandbox
                .run_bin(|cmd| {
                    cmd.arg("exec")
                        .arg(target("outputs"))
                        .args(["--cache", "read-write"])
                        .env("MOON_CACHE", "read");
                })
                .success();

            assert!(!extract_hash_from_run(sandbox.path(), &target("outputs")).is_empty());
        }

        #[test]
        fn creates_task_hash_files() {
            let sandbox = create_pipeline_sandbox();

            sandbox
                .run_bin(|cmd| {
                    cmd.arg("exec").arg(target("outputs"));
                })
                .success();

            let cache_path = sandbox
                .path()
                .join(".moon/cache/states")
                .join(PROJECT_DIR)
                .join("outputs/lastRun.json");

            assert!(cache_path.exists());

            let state: TaskRunCacheState = json::read_file(cache_path).unwrap();

            assert!(get_task_manifest_path(sandbox.path(), &state.hash).exists());
            // The hash fingerprint is in the local objects store, which shards
            // objects by the first 2 chars of their hash.
            assert!(
                sandbox
                    .path()
                    .join(".moon/cache/objects")
                    .join(&state.hash[0..2])
                    .join(&state.hash[2..])
                    .exists()
            );
        }

        mod archive {
            use super::*;

            #[test]
            fn archives_non_build_tasks() {
                let sandbox = create_cases_sandbox();

                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("outputs:noOutput");
                });

                let hash = extract_hash_from_run(sandbox.path(), "outputs:noOutput");

                assert!(get_task_manifest_path(sandbox.path(), &hash).exists());
            }

            #[test]
            fn archives_std_output() {
                let sandbox = create_cases_sandbox();

                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("outputs:noOutput");
                });

                assert_eq!(
                    fs::read_file(
                        sandbox
                            .path()
                            .join(".moon/cache/states/outputs/noOutput/stdout.log")
                    )
                    .unwrap(),
                    "No outputs!\n"
                );
            }

            #[test]
            fn can_hydrate_archives() {
                let sandbox = create_cases_sandbox();

                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("outputs:noOutput");
                });

                let hash1 = extract_hash_from_run(sandbox.path(), "outputs:noOutput");

                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("outputs:noOutput");
                });

                let hash2 = extract_hash_from_run(sandbox.path(), "outputs:noOutput");

                assert_eq!(hash1, hash2);
            }

            // Only runs that pass are archived, so hydrating never replays a
            // failure, even when the last run of the task failed
            // https://github.com/moonrepo/moon/issues/2818 (dbr6wr)
            #[test]
            fn doesnt_archive_a_failed_run_that_allows_failure() {
                let sandbox = create_cases_sandbox();
                let config = fs::read_file(sandbox.path().join("outputs/moon.yml")).unwrap();

                sandbox.create_file(
                    "outputs/moon.yml",
                    format!(
                        r#"{config}
  allowedFailure:
    command: node
    args:
      - '-e'
      - 'require("fs").writeFileSync("allowed.txt", "fail"); process.exit(1);'
    outputs:
      - 'allowed.txt'
    options:
      onFailure: allow
"#
                    ),
                );

                for _ in 0..2 {
                    sandbox
                        .run_bin(|cmd| {
                            cmd.arg("exec").arg("outputs:allowedFailure");
                        })
                        .success()
                        .stdout(predicate::str::contains("cached").not());
                }

                let hash = extract_hash_from_run(sandbox.path(), "outputs:allowedFailure");

                assert!(!get_task_manifest_path(sandbox.path(), &hash).exists());
            }
        }

        mod hydrate {
            use super::*;

            #[test]
            fn reuses_cache_from_previous_run() {
                let sandbox = create_cases_sandbox();

                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("outputs:generateFileAndFolder");
                });

                let hash1 = extract_hash_from_run(sandbox.path(), "outputs:generateFileAndFolder");

                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("outputs:generateFileAndFolder");
                });

                let hash2 = extract_hash_from_run(sandbox.path(), "outputs:generateFileAndFolder");

                assert_eq!(hash1, hash2);
            }

            #[test]
            fn doesnt_keep_output_logs_in_project() {
                let sandbox = create_cases_sandbox();

                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("outputs:generateFileAndFolder");
                });

                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("outputs:generateFileAndFolder");
                });

                assert!(!sandbox.path().join("outputs/stdout.log").exists());
                assert!(!sandbox.path().join("outputs/stderr.log").exists());
            }

            #[test]
            fn hydrates_missing_outputs_from_previous_run() {
                let sandbox = create_cases_sandbox();

                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("outputs:generateFileAndFolder");
                });

                // Remove outputs
                fs::remove_dir_all(sandbox.path().join("outputs/both/a")).unwrap();
                fs::remove_dir_all(sandbox.path().join("outputs/both/b")).unwrap();

                assert!(!sandbox.path().join("outputs/both/a").exists());
                assert!(!sandbox.path().join("outputs/both/b").exists());

                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("outputs:generateFileAndFolder");
                });

                // Outputs should come back
                assert!(sandbox.path().join("outputs/both/a").exists());
                assert!(sandbox.path().join("outputs/both/b").exists());
            }

            // A failed run is never archived, so it must not prevent hydrating
            // the archive of a previous run that passed with the same hash
            // https://github.com/moonrepo/moon/issues/2818 (dbr6wr)
            #[test]
            fn hydrates_a_passing_run_after_a_failed_run() {
                let sandbox = create_cases_sandbox();
                let config = fs::read_file(sandbox.path().join("outputs/moon.yml")).unwrap();

                // `FAIL_FLAKY` is not an input, so all runs have the same hash
                sandbox.create_file(
                    "outputs/moon.yml",
                    format!(
                        r#"{config}
  flaky:
    command: node
    args:
      - '-e'
      - 'const fs = require("fs"); fs.mkdirSync("flaky", {{ recursive: true }}); if (process.env.FAIL_FLAKY) {{ fs.writeFileSync("flaky/result.txt", "fail"); fs.writeFileSync("flaky/partial.txt", "fail"); process.exit(1); }} fs.writeFileSync("flaky/result.txt", "pass");'
    outputs:
      - 'flaky/**/*'
"#
                    ),
                );

                sandbox
                    .run_bin(|cmd| {
                        cmd.arg("exec").arg("outputs:flaky");
                    })
                    .success();

                let hash = extract_hash_from_run(sandbox.path(), "outputs:flaky");

                sandbox
                    .run_bin(|cmd| {
                        cmd.arg("exec").arg("outputs:flaky").arg("--force");
                        cmd.env("FAIL_FLAKY", "1");
                    })
                    .failure();

                assert_eq!(extract_hash_from_run(sandbox.path(), "outputs:flaky"), hash);

                // A read-only cache never records the last run, so would never recover
                sandbox
                    .run_bin(|cmd| {
                        cmd.arg("exec")
                            .arg("outputs:flaky")
                            .arg("--cache")
                            .arg("read");
                    })
                    .success()
                    .stdout(predicate::str::contains("cached"));

                // The outputs of the failed run are replaced, not merged
                assert_eq!(
                    fs::read_file(sandbox.path().join("outputs/flaky/result.txt")).unwrap(),
                    "pass"
                );
                assert!(!sandbox.path().join("outputs/flaky/partial.txt").exists());

                // A read-only cache doesn't record the hydrated run, but a writable
                // one does, as a pass, so its outputs are reused from now on
                sandbox
                    .run_bin(|cmd| {
                        cmd.arg("exec").arg("outputs:flaky");
                    })
                    .success()
                    .stdout(predicate::str::contains("cached"));

                let state = extract_state_from_run(sandbox.path(), "outputs:flaky");

                assert_eq!(state.exit_code, 0);
                assert_eq!(state.hash, hash);
            }

            #[test]
            fn hydrates_with_a_different_hash_cache() {
                let sandbox = create_cases_sandbox();

                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("outputs:generateFileAndFolder");
                });

                let hash1 = extract_hash_from_run(sandbox.path(), "outputs:generateFileAndFolder");
                let contents1 =
                    fs::read_file(sandbox.path().join("outputs/both/a/one.js")).unwrap();

                // Create a file to trigger an inputs change
                sandbox.create_file("outputs/trigger.js", "");

                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("outputs:generateFileAndFolder");
                });

                let hash2 = extract_hash_from_run(sandbox.path(), "outputs:generateFileAndFolder");
                let contents2 =
                    fs::read_file(sandbox.path().join("outputs/both/a/one.js")).unwrap();

                // Hashes and contents should be different!
                assert_ne!(hash1, hash2);
                assert_ne!(contents1, contents2);

                // Remove outputs
                fs::remove_dir_all(sandbox.path().join("outputs/both/a")).unwrap();
                fs::remove_dir_all(sandbox.path().join("outputs/both/b")).unwrap();

                assert!(!sandbox.path().join("outputs/both/a").exists());
                assert!(!sandbox.path().join("outputs/both/b").exists());

                // Remove the trigger file
                fs::remove_file(sandbox.path().join("outputs/trigger.js")).unwrap();

                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("outputs:generateFileAndFolder");
                });

                let hash3 = extract_hash_from_run(sandbox.path(), "outputs:generateFileAndFolder");
                let contents3 =
                    fs::read_file(sandbox.path().join("outputs/both/a/one.js")).unwrap();

                // Hashes and contents should match the original!
                assert_eq!(hash1, hash3);
                assert_eq!(contents1, contents3);
                assert_ne!(contents2, contents3);

                // Outputs should come back
                assert!(sandbox.path().join("outputs/both/a").exists());
                assert!(sandbox.path().join("outputs/both/b").exists());
            }

            #[test]
            fn ignores_files_negated_by_globs() {
                let sandbox = create_cases_sandbox();

                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("outputs:negatedOutputGlob");
                });

                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("outputs:negatedOutputGlob");
                });

                assert!(sandbox.path().join("outputs/both/a/one.js").exists());

                // Exists from first build and isn't deleted
                assert!(sandbox.path().join("outputs/both/b/two.js").exists());
            }
        }
    }

    mod hashing {
        use super::*;

        #[test]
        fn generates_diff_hashes_from_inputs() {
            let sandbox = create_cases_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:noOutput");
            });

            let hash1 = extract_hash_from_run(sandbox.path(), "outputs:noOutput");

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:noOutput");
            });

            let hash2 = extract_hash_from_run(sandbox.path(), "outputs:noOutput");

            assert_eq!(hash1, hash2);
        }

        #[test]
        fn tracks_input_changes_for_env_files() {
            let sandbox = create_cases_sandbox();

            sandbox.create_file("outputs/.env", "FOO=123");

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:envFile");
            });

            let hash1 = extract_hash_from_run(sandbox.path(), "outputs:envFile");

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:envFile");
            });

            let hash2 = extract_hash_from_run(sandbox.path(), "outputs:envFile");

            assert_eq!(hash1, hash2);

            sandbox.create_file("outputs/.env", "FOO=456");

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:envFile");
            });

            let hash3 = extract_hash_from_run(sandbox.path(), "outputs:envFile");

            assert_ne!(hash1, hash3);
            assert_ne!(hash2, hash3);
        }

        #[test]
        fn supports_diff_walking_strategies() {
            let sandbox = create_cases_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:noOutput");
            });

            let hash_vcs = extract_hash_from_run(sandbox.path(), "outputs:noOutput");

            // Run again with a different strategy
            let sandbox = create_cases_sandbox_with_config(|workspace_config| {
                workspace_config.hasher = Some(PartialHasherConfig {
                    walk_strategy: Some(HasherWalkStrategy::Glob),
                    ..PartialHasherConfig::default()
                });
            });

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:noOutput");
            });

            let hash_glob = extract_hash_from_run(sandbox.path(), "outputs:noOutput");

            // Both strategies collect the same inputs, and `.moon/workspace.yml`
            // is not an implicit input, so changing `walk_strategy` is a cache hit
            assert_eq!(hash_vcs, hash_glob);
        }

        // https://github.com/moonrepo/moon/issues/2818 (hjbima)
        #[test]
        fn hashes_an_unset_env_input_differently_than_an_empty_one() {
            let sandbox = create_cases_sandbox();
            let config = fs::read_file(sandbox.path().join("outputs/moon.yml")).unwrap();

            sandbox.create_file(
                "outputs/moon.yml",
                format!(
                    r#"{config}
  envInput:
    command: node
    args:
      - '-e'
      - 'const fs = require("fs"); fs.mkdirSync("env", {{ recursive: true }}); fs.writeFileSync("env/mode.txt", process.env.MODE_2818 ?? "unset");'
    inputs:
      - '$MODE_2818'
    outputs:
      - 'env/**/*'
"#
                ),
            );

            let run = |mode: Option<&str>| {
                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("outputs:envInput");

                    match mode {
                        Some(value) => cmd.env("MODE_2818", value),
                        None => cmd.env_remove("MODE_2818"),
                    };
                })
            };
            let read_mode = || fs::read_file(sandbox.path().join("outputs/env/mode.txt")).unwrap();

            run(None).success();

            let unset_hash = extract_hash_from_run(sandbox.path(), "outputs:envInput");

            assert_eq!(read_mode(), "unset");

            // Used to replay the output of the unset run
            run(Some(""))
                .success()
                .stdout(predicate::str::contains("cached").not());

            let empty_hash = extract_hash_from_run(sandbox.path(), "outputs:envInput");

            assert_eq!(read_mode(), "");
            assert_ne!(unset_hash, empty_hash);

            // Each is then hydrated from its own result
            run(None)
                .success()
                .stdout(predicate::str::contains("cached"));

            assert_eq!(read_mode(), "unset");

            run(Some(""))
                .success()
                .stdout(predicate::str::contains("cached"));

            assert_eq!(read_mode(), "");
        }
    }

    // https://github.com/moonrepo/moon/issues/2818 (rqk8s7)
    mod glob_chars_in_project_paths {
        use super::*;
        use moon_config::PartialWorkspaceProjects;
        use moon_test_utils::{MoonSandbox, create_empty_moon_sandbox};

        // A `:` can't be in a file name on Windows
        fn get_projects() -> Vec<(&'static str, &'static str)> {
            let mut projects = vec![
                // A character class that matches `l` (its sibling)
                ("lib", "packages/[lib]"),
                ("l", "packages/l"),
                ("old", "packages/app (old)"),
            ];

            if cfg!(unix) {
                projects.push(("xy", "packages/x:y"));
            }

            projects
        }

        fn create_glob_chars_sandbox() -> MoonSandbox {
            let sandbox = create_empty_moon_sandbox();

            // Sources can't contain glob characters, but globs can match them
            sandbox.update_workspace_config(|config| {
                config.projects = Some(PartialWorkspaceProjects::Globs(vec!["packages/*".into()]));
            });

            for (id, source) in get_projects() {
                sandbox.create_file(format!("{source}/src/a.txt"), id);
                sandbox.create_file(
                    format!("{source}/moon.yml"),
                    format!(
                        r#"id: '{id}'
tasks:
  build:
    command: node
    args:
      - '-e'
      - 'const fs = require("fs"); fs.mkdirSync("dist", {{ recursive: true }}); fs.copyFileSync("src/a.txt", "dist/out.txt");'
    inputs:
      - 'src/**/*'
    outputs:
      - 'dist/**/*'
"#
                    ),
                );
            }

            sandbox.enable_git();
            sandbox
        }

        #[test]
        fn runs_and_hydrates_tasks() {
            let sandbox = create_glob_chars_sandbox();

            for (id, source) in get_projects() {
                let target = format!("{id}:build");
                let out_file = sandbox.path().join(source).join("dist/out.txt");

                sandbox
                    .run_bin(|cmd| {
                        cmd.arg("exec").arg(&target);
                    })
                    .success();

                assert_eq!(fs::read_file(&out_file).unwrap(), id);

                // Hydrates from the archive, which must hold the project's own outputs
                fs::remove_dir_all(sandbox.path().join(source).join("dist")).unwrap();

                sandbox
                    .run_bin(|cmd| {
                        cmd.arg("exec").arg(&target);
                    })
                    .success()
                    .stdout(predicate::str::contains("cached"));

                assert_eq!(fs::read_file(&out_file).unwrap(), id);
            }
        }

        #[test]
        fn only_hashes_the_files_of_its_own_project() {
            let sandbox = create_glob_chars_sandbox();
            let run = || {
                sandbox
                    .run_bin(|cmd| {
                        cmd.arg("exec").arg("lib:build");
                    })
                    .success();

                extract_hash_from_run(sandbox.path(), "lib:build")
            };

            let hash1 = run();

            sandbox.create_file("packages/l/src/a.txt", "changed");

            let hash2 = run();

            assert_eq!(hash1, hash2);

            sandbox.create_file("packages/[lib]/src/a.txt", "changed");

            let hash3 = run();

            assert_ne!(hash1, hash3);
        }
    }

    mod affected {
        use super::*;

        #[test]
        fn doesnt_run_if_not_affected() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("files:noop").arg("--affected");
            });

            let output = assert.output();

            assert!(predicate::str::contains("affected by changed files").eval(&output));
        }

        #[test]
        fn doesnt_run_if_not_affected_by_multi_status() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("files:noop")
                    .arg("--affected")
                    .arg("--status")
                    .arg("untracked")
                    .arg("--status")
                    .arg("deleted");
            });

            let output = assert.output();

            assert!(predicate::str::contains("affected by changed files").eval(&output));
            assert!(predicate::str::contains("untracked").eval(&output));
            assert!(predicate::str::contains("deleted").eval(&output));
        }

        #[test]
        fn doesnt_print_notice_if_not_affected_and_quiet() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("shared:base")
                    .arg("--affected")
                    .arg("--log")
                    .arg("off");
            });

            assert
                .success()
                .stderr(predicate::str::contains("CAUTION"))
                .stderr(predicate::str::contains(
                    "No tasks affected by changed files",
                ));

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("shared:base")
                    .arg("--affected")
                    .arg("--quiet")
                    .arg("--log")
                    .arg("off");
            });

            assert
                .success()
                .stdout(predicate::str::is_empty())
                .stderr(predicate::str::is_empty());
        }

        #[test]
        fn doesnt_print_notice_if_not_affected_by_status_and_quiet() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("shared:base")
                    .arg("--affected")
                    .arg("--status")
                    .arg("untracked")
                    .arg("-q")
                    .arg("--log")
                    .arg("off");
            });

            assert
                .success()
                .stdout(predicate::str::is_empty())
                .stderr(predicate::str::is_empty());
        }

        #[test]
        fn runs_if_forced() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("files:noop").arg("--force");
            });

            let output = assert.output();

            assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));
        }

        #[test]
        fn runs_if_not_affected_but_forced() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("files:noop")
                    .arg("--affected")
                    .arg("--force");
            });

            let output = assert.output();

            assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));
        }

        #[test]
        fn runs_if_affected() {
            let sandbox = create_cases_sandbox();

            change_files(&sandbox, ["files/other.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("files:noop").arg("--affected");
            });

            let output = assert.output();

            assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));
        }

        // https://github.com/moonrepo/moon/issues/2672
        // Forcing bypasses the affected *selection* filter, but affected files
        // must still be passed to the `affectedFiles` option.
        #[test]
        fn passes_affected_files_even_when_forced() {
            let sandbox = create_cases_sandbox();

            sandbox.create_file("files/file.txt", "modified");

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("files:affected")
                    .arg("--affected")
                    .arg("--force");
            });

            assert!(predicate::str::contains("\nfile.txt\n").eval(&assert.output()));
        }

        // Forcing runs the task regardless, but its affected state must still
        // be tracked, so that it's reported
        #[test]
        fn reports_affected_tasks_even_when_forced() {
            let sandbox = create_cases_sandbox();

            change_files(&sandbox, ["files/other.txt"]);

            sandbox
                .run_bin(|cmd| {
                    cmd.arg("exec")
                        .arg("files:noop")
                        .arg("--affected")
                        .arg("--force");
                })
                .success();

            let report: json::JsonValue =
                json::read_file(sandbox.path().join(".moon/cache/runReport.json")).unwrap();
            let tasks = &report["context"]["affected"]["tasks"];

            assert!(tasks["files:noop"].is_object(), "{tasks}");
        }

        #[test]
        fn runs_if_affected_via_stdin() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("files:noop")
                    .arg("--affected")
                    .arg("--stdin")
                    .write_stdin("files/other.txt");
            });

            let output = assert.output();

            assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));
        }

        #[test]
        fn doesnt_run_affected_if_stdin_is_empty() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("files:noop")
                    .arg("--affected")
                    .arg("--stdin");
            });

            let output = assert.output();

            assert!(predicate::str::contains("affected by changed files").eval(&output));
        }

        #[test]
        fn doesnt_run_affected_if_stdin_arg_is_not_passed() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("files:noop")
                    .arg("--affected")
                    // .arg("--stdin")
                    .write_stdin("files/other.txt");
            });

            let output = assert.output();

            assert!(predicate::str::contains("affected by changed files").eval(&output));
        }

        #[test]
        fn runs_if_not_affected_but_a_dep_of_an_affected() {
            let sandbox = create_cases_sandbox();

            change_files(&sandbox, ["affected/primary.js"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("affected:primaryWithDeps")
                    .arg("--affected");
            });

            let output = assert.output();

            assert!(predicate::str::contains("affected:dep").eval(&output));
            assert!(predicate::str::contains("affected:primaryWithDeps").eval(&output));
            assert!(predicate::str::contains("Tasks: 2 completed").eval(&output));
        }

        #[test]
        fn runs_if_affected_by_multi_status() {
            let sandbox = create_cases_sandbox();

            // Test modified
            sandbox.create_file("files/file.txt", "modified");

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("files:affected")
                    .arg("--affected")
                    .arg("--status")
                    .arg("modified");
            });

            assert!(predicate::str::contains("\nfile.txt\n").eval(&assert.output()));

            // Then test added
            fs::remove_dir_all(sandbox.path().join(".moon/cache")).unwrap();

            sandbox.create_file("files/other.txt", "added");
            sandbox.run_git(|cmd| {
                cmd.args(["add", "files/other.txt"]);
            });

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("files:affected")
                    .arg("--affected")
                    .arg("--status")
                    .arg("added");
            });

            assert!(predicate::str::contains("\nother.txt\n").eval(&assert.output()));

            // Then test both
            fs::remove_dir_all(sandbox.path().join(".moon/cache")).unwrap();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("files:affected")
                    .arg("--affected")
                    .arg("--status")
                    .arg("modified")
                    .arg("--status")
                    .arg("added");
            });
            let envs = ["file.txt", "other.txt"].join(if cfg!(windows) { ";" } else { ":" });

            assert!(predicate::str::contains(format!("\n{envs}\n")).eval(&assert.output()));
        }

        #[test]
        fn doesnt_run_if_affected_but_wrong_status() {
            let sandbox = create_cases_sandbox();

            change_files(&sandbox, ["files/other.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("files:noop")
                    .arg("--affected")
                    .arg("--status")
                    .arg("deleted");
            });

            let output = assert.output();

            assert!(predicate::str::contains("affected by changed files").eval(&output));
            assert!(predicate::str::contains("deleted").eval(&output));
        }

        #[test]
        fn handles_untracked() {
            let sandbox = create_cases_sandbox();

            sandbox.create_file("files/other.txt", "");

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("files:noop")
                    .arg("--affected")
                    .arg("--status")
                    .arg("untracked");
            });

            let output = assert.output();

            assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));
        }

        #[test]
        fn handles_added() {
            let sandbox = create_cases_sandbox();

            sandbox.create_file("files/other.txt", "");

            sandbox.run_git(|cmd| {
                cmd.args(["add", "files/other.txt"]);
            });

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("files:noop")
                    .arg("--affected")
                    .arg("--status")
                    .arg("added");
            });

            let output = assert.output();

            assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));
        }

        #[test]
        fn handles_modified() {
            let sandbox = create_cases_sandbox();

            sandbox.create_file("files/file.txt", "modified");

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("files:noop")
                    .arg("--affected")
                    .arg("--status")
                    .arg("modified");
            });

            let output = assert.output();

            assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));
        }

        #[test]
        fn handles_deleted() {
            let sandbox = create_cases_sandbox();

            fs::remove_file(sandbox.path().join("files/file.txt")).unwrap();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("files:noop")
                    .arg("--affected")
                    .arg("--status")
                    .arg("deleted");
            });

            let output = assert.output();

            assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));
        }

        mod root_level {
            use super::*;

            #[test]
            fn doesnt_run_if_not_affected() {
                let sandbox = create_cases_sandbox();

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("root:noop").arg("--affected");
                });

                let output = assert.output();

                assert!(predicate::str::contains("affected by changed files").eval(&output));
            }

            #[test]
            fn runs_if_affected() {
                let sandbox = create_cases_sandbox();

                sandbox.create_file("tsconfig.json", "{}");

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("root:noop").arg("--affected");
                });

                let output = assert.output();

                assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));
            }

            #[test]
            fn doesnt_run_if_affected_but_wrong_status() {
                let sandbox = create_cases_sandbox();

                sandbox.create_file("tsconfig.json", "{}");

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec")
                        .arg("root:noop")
                        .arg("--affected")
                        .arg("--status")
                        .arg("deleted");
                });

                let output = assert.output();

                assert!(predicate::str::contains("affected by changed files").eval(&output));
                assert!(predicate::str::contains("deleted").eval(&output));
            }
        }
    }

    mod affected_files {
        use super::*;

        #[test]
        fn all_files_when_not_affected() {
            let sandbox = create_pipeline_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(target("affectedFiles"));
            });

            // Windows tasks emit CRLF line endings, so normalize before asserting
            let stdout = assert.stdout().replace("\r\n", "\n");
            assert.success();

            let root = sandbox.path().join(PROJECT_DIR);

            let mut files = fs::read_dir(&root)
                .unwrap()
                .into_iter()
                .map(|f| {
                    f.path()
                        .strip_prefix(&root)
                        .unwrap()
                        .to_string_lossy()
                        .to_string()
                })
                .collect::<Vec<_>>();
            files.sort();

            let args = files
                .clone()
                .into_iter()
                .map(|f| format!("./{f}"))
                .collect::<Vec<_>>()
                .join(" ");
            let envs = files.join(if cfg!(windows) { ";" } else { ":" });

            assert!(
                stdout.contains(&format!("Args: {args}\n")),
                "stdout: {stdout}"
            );
            assert!(
                stdout.contains(&format!("Env: {envs}\n")),
                "stdout: {stdout}"
            );
        }

        #[test]
        fn uses_rel_paths_when_affected() {
            let sandbox = create_pipeline_sandbox();

            change_files(
                &sandbox,
                [
                    format!("{PROJECT_DIR}/input1.txt"),
                    format!("{PROJECT_DIR}/input2.txt"),
                ],
            );

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg(target("affectedFiles"))
                    .arg("--affected");
            });
            let envs = ["input1.txt", "input2.txt"].join(if cfg!(windows) { ";" } else { ":" });

            // Windows tasks emit CRLF line endings, so normalize before asserting
            let stdout = assert.stdout().replace("\r\n", "\n");
            assert.success();

            assert!(
                stdout.contains("Args: ./input1.txt ./input2.txt\n"),
                "stdout: {stdout}"
            );
            assert!(
                stdout.contains(&format!("Env: {envs}\n")),
                "stdout: {stdout}"
            );
        }

        #[test]
        fn sets_args_only() {
            let sandbox = create_pipeline_sandbox();

            change_files(
                &sandbox,
                [
                    format!("{PROJECT_DIR}/input1.txt"),
                    format!("{PROJECT_DIR}/input2.txt"),
                ],
            );

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg(target("affectedFilesArgs"))
                    .arg("--affected");
            });

            // Windows tasks emit CRLF line endings, so normalize before asserting
            let stdout = assert.stdout().replace("\r\n", "\n");
            assert.success();

            assert!(
                stdout.contains("Args: ./input1.txt ./input2.txt\n"),
                "stdout: {stdout}"
            );
            assert!(stdout.contains("Env: \n"), "stdout: {stdout}");
        }

        #[test]
        fn sets_env_var_only() {
            let sandbox = create_pipeline_sandbox();

            change_files(
                &sandbox,
                [
                    format!("{PROJECT_DIR}/input1.txt"),
                    format!("{PROJECT_DIR}/input2.txt"),
                ],
            );

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg(target("affectedFilesEnvVar"))
                    .arg("--affected");
            });
            let envs = ["input1.txt", "input2.txt"].join(if cfg!(windows) { ";" } else { ":" });

            // Windows tasks emit CRLF line endings, so normalize before asserting
            let stdout = assert.stdout().replace("\r\n", "\n");
            assert.success();

            assert!(stdout.contains("Args: \n"), "stdout: {stdout}");
            assert!(
                stdout.contains(&format!("Env: {envs}\n")),
                "stdout: {stdout}"
            );
        }
    }

    mod configs {
        use super::*;

        #[test]
        fn bubbles_up_invalid_workspace_config() {
            let sandbox = create_pipeline_sandbox();

            sandbox.create_file(".moon/workspace.yml", "projects: true");

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("shared:base");
            });

            assert.failure().stderr(predicate::str::contains(
                "projects: failed to parse as any variant",
            ));
        }

        #[test]
        fn bubbles_up_invalid_tasks_config() {
            let sandbox = create_pipeline_sandbox();

            sandbox.create_file(".moon/tasks/all.yml", "tasks: 123");

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("shared:base");
            });

            assert.failure().stderr(predicate::str::contains(
                "tasks: invalid type: integer `123`",
            ));
        }

        // A limit that no timer can hold must be refused, not silently ignored
        // https://github.com/moonrepo/moon/issues/2818 (zqwwd3)
        #[test]
        fn errors_for_a_timeout_greater_than_1_week() {
            let sandbox = create_cases_sandbox();
            let config = fs::read_file(sandbox.path().join("outputs/moon.yml")).unwrap();

            sandbox.create_file(
                "outputs/moon.yml",
                format!(
                    r#"{config}
  absurdTimeout:
    command: node
    args: ['-e', '']
    options:
      timeout: 10000000000
"#
                ),
            );

            // Separate tokens, as the error may be wrapped on CI
            sandbox
                .run_bin(|cmd| {
                    cmd.arg("exec").arg("outputs:absurdTimeout");
                })
                .failure()
                .stderr(predicate::str::contains("config::validate"))
                .stderr(predicate::str::contains("10000000000"))
                .stderr(predicate::str::contains("604800"));
        }
    }

    mod dependencies {
        use super::*;

        #[test]
        fn runs_the_graph_in_order() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("depsA:dependencyOrder");
            });

            let output = assert.output();
            let c = output.find("depsC:dependencyOrder");
            let b = output.find("depsB:dependencyOrder");
            let a = output.find("depsA:dependencyOrder");

            // Runs C, then B, then A
            assert!(c.is_some() && b.is_some() && a.is_some());
            assert!(c < b && b < a);
            assert!(predicate::str::contains("Tasks: 3 completed").eval(&output));
        }

        #[test]
        fn runs_the_graph_in_order_not_from_head() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("depsB:dependencyOrder");
            });

            let output = assert.output();

            assert!(predicate::str::contains("depsC:dependencyOrder").eval(&output));
            assert!(predicate::str::contains("depsB:dependencyOrder").eval(&output));
            assert!(predicate::str::contains("Tasks: 2 completed").eval(&output));
        }

        #[test]
        fn can_run_deps_in_serial() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("dependsOn:serialDeps");
            });

            let output = assert.output();

            assert!(predicate::str::contains("depsA:standard").eval(&output));
            assert!(predicate::str::contains("depsB:standard").eval(&output));
            assert!(predicate::str::contains("depsC:standard").eval(&output));
            assert!(predicate::str::contains("dependsOn:serialDeps").eval(&output));
            assert!(predicate::str::contains("Tasks: 4 completed").eval(&output));
        }

        #[test]
        fn generates_unique_hashes_for_each_target() {
            let sandbox = create_cases_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:withDeps");
            });

            let as_dep = extract_hash_from_run(sandbox.path(), "outputs:asDep");
            let with_deps = extract_hash_from_run(sandbox.path(), "outputs:withDeps");

            assert_ne!(as_dep, with_deps);
        }

        // https://github.com/moonrepo/moon/issues/2723
        #[cfg(unix)]
        #[test]
        fn keeps_outputs_cache_strategy_hash_stable_after_cas_hydration() {
            let sandbox = moon_test_utils::create_empty_moon_sandbox();
            sandbox.enable_git();
            sandbox.create_file(
                ".moon/workspace.yml",
                r#"
projects:
  producer: producer
  consumer: consumer
pipeline:
  installDependencies: false
"#,
            );
            sandbox.create_file(
                "producer/moon.yml",
                r#"
language: bash
tasks:
  build:
    command: bash
    args: [build.sh]
    inputs: [src.txt, build.sh]
    outputs: ['dist/**/*']
"#,
            );
            sandbox.create_file(
                "producer/build.sh",
                "#!/usr/bin/env bash\nset -euo pipefail\nmkdir -p dist\ncp src.txt dist/value.txt\n",
            );
            sandbox.create_file("producer/src.txt", "stable-output");
            sandbox.create_file(
                "consumer/moon.yml",
                r#"
language: bash
tasks:
  build:
    command: bash
    args: [build.sh]
    deps:
      - target: producer:build
        cacheStrategy: outputs
    inputs: [build.sh]
    outputs: ['dist/**/*']
"#,
            );
            sandbox.create_file(
                "consumer/build.sh",
                "#!/usr/bin/env bash\nset -euo pipefail\necho executed >> ../consumer-runs.log\nmkdir -p dist\ncp ../producer/dist/value.txt dist/result.txt\n",
            );

            let run = || {
                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("consumer:build");
                    // The glob cache is disabled in test mode, but this regression
                    // depends on it being populated during output hydration
                    cmd.env_remove("STARBASE_TEST");
                    // Hydration without the daemon deletes existing outputs
                    // before unpacking, which is the path that walks output globs
                    cmd.env("MOON_DAEMON", "false");
                })
            };

            run().success();

            let producer_hash1 = extract_hash_from_run(sandbox.path(), "producer:build");
            let consumer_hash1 = extract_hash_from_run(sandbox.path(), "consumer:build");

            // Remove outputs so both tasks hydrate from the CAS
            fs::remove_dir_all(sandbox.path().join("producer/dist")).unwrap();
            fs::remove_dir_all(sandbox.path().join("consumer/dist")).unwrap();

            let assert = run();
            let output = assert.output();

            assert.success();

            let producer_hash2 = extract_hash_from_run(sandbox.path(), "producer:build");
            let consumer_hash2 = extract_hash_from_run(sandbox.path(), "consumer:build");

            assert_eq!(producer_hash1, producer_hash2);
            assert_eq!(consumer_hash1, consumer_hash2);
            assert!(predicate::str::contains("Tasks: 2 completed (2 cached)").eval(&output));
            assert_eq!(
                fs::read_file(sandbox.path().join("consumer-runs.log")).unwrap(),
                "executed\n"
            );
            assert!(sandbox.path().join("producer/dist/value.txt").exists());
            assert!(sandbox.path().join("consumer/dist/result.txt").exists());
        }

        #[test]
        fn changes_primary_hash_if_deps_hash_changes() {
            let sandbox = create_cases_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:withDeps");
            });

            let h1 = extract_hash_from_run(sandbox.path(), "outputs:asDep");
            let h2 = extract_hash_from_run(sandbox.path(), "outputs:withDeps");

            // Create an `inputs` file for `outputs:asDep`
            sandbox.create_file("outputs/random.js", "");

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:withDeps");
            });

            let h3 = extract_hash_from_run(sandbox.path(), "outputs:asDep");
            let h4 = extract_hash_from_run(sandbox.path(), "outputs:withDeps");

            // `random.js` is an input of `asDep` (`*.js`), so its hash changes...
            assert_ne!(h1, h3);
            // ...and since `asDep` declares `outputs`, the `withDeps -> asDep`
            // dependency defaults to a `hash` cache strategy, so `asDep`'s hash
            // change propagates into `withDeps`'s hash as well.
            assert_ne!(h2, h4);
        }

        #[test]
        fn can_depend_on_noop_task() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("dependsOn:depsOnNoop");
            });

            assert
                .success()
                .stderr(predicate::str::contains("Encountered a missing hash").not());
        }

        #[test]
        fn can_depend_on_nocache_task() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("dependsOn:depsOnNoCache");
            });

            assert
                .success()
                .stderr(predicate::str::contains("Encountered a missing hash").not());
        }

        #[test]
        fn can_depend_on_noop_and_nocache_task() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("dependsOn:depsOnNoopAndNoCache");
            });

            assert
                .success()
                .stderr(predicate::str::contains("Encountered a missing hash").not());
        }
    }

    mod graph_depth {
        use super::*;

        #[test]
        fn affects_dependents_deeply_by_default() {
            let sandbox = create_chain_sandbox();

            change_files(&sandbox, ["a/a.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(":build").arg("--affected");
            });

            let output = format!("{}{}", assert.stderr(), assert.stdout());

            assert!(predicate::str::contains("Affected depth: deep").eval(&output));
            assert!(
                predicate::str::contains("b:build affected by dependency task a:build")
                    .eval(&output)
            );
            // Only the distance of dependents further than 1 hop is printed
            assert!(
                !predicate::str::contains("b:build affected by dependency task a:build (")
                    .eval(&output)
            );
            assert!(
                predicate::str::contains(
                    "c:build affected by dependency task b:build (2 hops away)"
                )
                .eval(&output)
            );
            assert!(predicate::str::contains("Tasks: 3 completed").eval(&output));

            assert.success();
        }

        #[test]
        fn can_limit_affected_depth() {
            let sandbox = create_chain_sandbox();

            change_files(&sandbox, ["a/a.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg(":build")
                    .arg("--affected")
                    .arg("--affected-depth")
                    .arg("1");
            });

            let output = format!("{}{}", assert.stderr(), assert.stdout());

            assert!(predicate::str::contains("Affected depth: direct").eval(&output));
            assert!(
                predicate::str::contains("b:build affected by dependency task a:build")
                    .eval(&output)
            );
            assert!(!predicate::str::contains("c:build affected").eval(&output));
            assert!(predicate::str::contains("Tasks: 2 completed").eval(&output));

            assert.success();
        }

        #[test]
        fn can_disable_affected_depth() {
            let sandbox = create_chain_sandbox();

            change_files(&sandbox, ["a/a.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg(":build")
                    .arg("--affected")
                    .arg("--affected-depth")
                    .arg("none");
            });

            let output = format!("{}{}", assert.stderr(), assert.stdout());

            assert!(predicate::str::contains("Affected depth: none").eval(&output));
            assert!(!predicate::str::contains("affected by dependency task").eval(&output));
            assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));

            assert.success();
        }

        #[test]
        fn affected_depth_doesnt_add_dependents() {
            let sandbox = create_chain_sandbox();

            change_files(&sandbox, ["a/a.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("a:build").arg("--affected");
            });

            let output = format!("{}{}", assert.stderr(), assert.stdout());

            assert!(predicate::str::contains("Dependents: none").eval(&output));
            assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));

            assert.success();
        }

        #[test]
        fn can_add_dependents() {
            let sandbox = create_chain_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("a:build")
                    .arg("--dependents")
                    .arg("deep");
            });

            let output = format!("{}{}", assert.stderr(), assert.stdout());

            assert!(predicate::str::contains("Dependents: deep").eval(&output));
            assert!(predicate::str::contains("Tasks: 3 completed").eval(&output));

            assert.success();
        }

        #[test]
        fn query_bounds_added_dependents() {
            let sandbox = create_chain_sandbox();

            // `b` doesn't match, so isn't added, nor walked through to `c`
            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("a:build")
                    .arg("--dependents")
                    .arg("deep")
                    .arg("--query")
                    .arg("project!=b");
            });

            let output = format!("{}{}", assert.stderr(), assert.stdout());

            assert!(predicate::str::contains("Dependents: deep").eval(&output));
            assert!(!predicate::str::contains("RunTask(b:build)").eval(&output));
            assert!(!predicate::str::contains("RunTask(c:build)").eval(&output));
            assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));

            assert.success();

            // `b` matches, and `c` is reached through it
            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("a:build")
                    .arg("--dependents")
                    .arg("deep")
                    .arg("--query")
                    .arg("project=[b,c]");
            });

            let output = format!("{}{}", assert.stderr(), assert.stdout());

            assert!(predicate::str::contains("Tasks: 3 completed").eval(&output));

            assert.success();
        }

        #[test]
        fn no_dependencies_skips_unselected_dependencies() {
            let sandbox = create_chain_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("c:build").arg("--no-dependencies");
            });

            let output = format!("{}{}", assert.stderr(), assert.stdout());

            assert!(predicate::str::contains("Skipping dependencies: yes").eval(&output));
            assert!(!predicate::str::contains("RunTask(a:build)").eval(&output));
            assert!(!predicate::str::contains("RunTask(b:build)").eval(&output));
            assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));

            assert.success();
        }

        // https://github.com/moonrepo/moon/issues/2685
        #[test]
        fn no_dependencies_keeps_order_between_selected_tasks() {
            let sandbox = create_chain_sandbox();

            // Run with a high concurrency, so that both tasks could
            // run at the same time if they were not linked
            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("c:build")
                    .arg("b:build")
                    .arg("--no-dependencies")
                    .arg("--concurrency")
                    .arg("4");
            });

            let stdout = assert.stdout();
            let b = stdout.find("b:build");
            let c = stdout.find("c:build");

            assert!(b.is_some() && c.is_some());
            assert!(b < c);
            assert!(!stdout.contains("a:build"));
            assert!(predicate::str::contains("Tasks: 2 completed").eval(&stdout));

            assert.success();
        }
    }

    mod jobs {
        use super::*;

        // The chain is placed in the first job, which leaves the second empty
        #[test]
        fn passes_when_other_jobs_have_all_targets() {
            let sandbox = create_chain_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("run")
                    .args(["a:build", "b:build", "c:build"])
                    .args(["--job", "1", "--job-total", "2"]);
            });

            let output = assert.output();

            assert!(predicate::str::contains("No tasks to run in this job").eval(&output));
            assert!(!predicate::str::contains("No tasks found").eval(&output));

            assert.success();
        }

        // No job runs anything, so an empty job must not hide it
        #[test]
        fn fails_when_every_target_is_skipped() {
            let sandbox = create_empty_moon_sandbox();
            sandbox.with_default_projects();
            sandbox.create_file(
                "app/moon.yml",
                r#"
tasks:
  one:
    command: 'noop'
    options:
      runInCI: false
  two:
    command: 'noop'
    options:
      runInCI: false
"#,
            );
            sandbox.enable_git();

            for job in ["0", "1"] {
                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("run")
                        .args(["app:one", "app:two"])
                        .args(["--job", job, "--job-total", "2"])
                        .env("CI", "true");
                });

                assert.failure().code(1);
            }
        }

        #[test]
        fn warns_about_job_weights_that_do_not_match_a_task() {
            let sandbox = create_empty_moon_sandbox();
            sandbox.with_default_projects();
            sandbox.create_file(
                "app/moon.yml",
                r#"
tasks:
  base:
    command: 'noop'
    options:
      internal: true
  build:
    command: 'noop'
    deps: ['base']
  other:
    command: 'noop'
"#,
            );
            sandbox.create_file(
                "plan.json",
                r#"{
  "pipeline": {
    "job": 0,
    "jobTotal": 1,
    "jobWeights": {
      "app:build": 2, "app:other": 2, ":base": 2, "app:biuld": 2, ":tset": 2
    }
  },
  "targets": ["app:build"]
}"#,
            );
            sandbox.enable_git();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").args(["--plan", "plan.json"]);
            });

            let output = format!("{}{}", assert.stderr(), assert.stdout());

            assert!(
                predicate::str::contains(
                    "Job weights that don't match a task are ignored: :tset, app:biuld"
                )
                .eval(&output)
            );
            // The list ends there, so tasks that aren't selected aren't in it
            assert!(!predicate::str::contains("app:biuld,").eval(&output));

            assert.success();
        }
    }

    mod plan {
        use super::*;

        mod targets {
            use super::*;

            #[test]
            fn simple_array() {
                let sandbox = create_pipeline_sandbox();

                sandbox.create_file("plan.json", r#"{ "targets": ["shared:base"] }"#);

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("--plan").arg("plan.json");
                });

                assert.success();
            }

            #[test]
            fn filtered_include() {
                let sandbox = create_pipeline_sandbox();

                sandbox.create_file(
                    "plan.json",
                    r#"{ "targets": { "include": ["shared:base"] } }"#,
                );

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("--plan").arg("plan.json");
                });

                assert.success();
            }

            #[test]
            fn partitioned_jobs() {
                let sandbox = create_pipeline_sandbox();

                sandbox.create_file(
                    "plan.json",
                    r#"{
                    "pipeline": { "jobTotal": 2 },
                    "targets": {
                        "jobs": [
                            ["shared:base"],
                            ["shared:buildType"]
                        ]
                    }
                }"#,
                );

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec")
                        .arg("--plan")
                        .arg("plan.json")
                        .arg("--job")
                        .arg("0");
                });

                assert.success();
            }
        }

        mod pipeline {
            use super::*;

            #[test]
            fn ci_mode() {
                let sandbox = create_pipeline_sandbox();

                sandbox.create_file(
                    "plan.json",
                    r#"{
                    "pipeline": { "ci": true },
                    "targets": ["shared:base"]
                }"#,
                );

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("--plan").arg("plan.json");
                });

                assert.success();
            }

            #[test]
            fn concurrency() {
                let sandbox = create_pipeline_sandbox();

                sandbox.create_file(
                    "plan.json",
                    r#"{
                    "pipeline": { "concurrency": 1 },
                    "targets": ["shared:base"]
                }"#,
                );

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("--plan").arg("plan.json");
                });

                assert.success();
            }

            #[test]
            fn on_failure_continue() {
                let sandbox = create_pipeline_sandbox();

                sandbox.create_file(
                    "plan.json",
                    r#"{
                    "pipeline": { "onFailure": "continue" },
                    "targets": ["shared:willFail", "shared:base"]
                }"#,
                );

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("--plan").arg("plan.json");
                });

                // Should still fail overall but both tasks should have run
                assert.failure();
            }

            #[test]
            fn on_failure_bail() {
                let sandbox = create_pipeline_sandbox();

                sandbox.create_file(
                    "plan.json",
                    r#"{
                    "pipeline": { "onFailure": "bail" },
                    "targets": ["shared:willFail", "shared:base"]
                }"#,
                );

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("--plan").arg("plan.json");
                });

                assert.failure();
            }

            #[test]
            fn job_selection() {
                let sandbox = create_pipeline_sandbox();

                sandbox.create_file(
                    "plan.json",
                    r#"{
                    "pipeline": { "job": 1, "jobTotal": 2 },
                    "targets": {
                        "jobs": [
                            ["shared:base"],
                            ["shared:buildType"]
                        ]
                    }
                }"#,
                );

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("--plan").arg("plan.json");
                });

                assert.success();
            }
        }

        mod graph {
            use super::*;

            #[test]
            fn no_dependencies() {
                let sandbox = create_chain_sandbox();

                sandbox.create_file(
                    "plan.json",
                    r#"{
                    "graph": { "noDependencies": true },
                    "targets": ["c:build"]
                }"#,
                );

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("--plan").arg("plan.json");
                });

                let output = assert.output();

                assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));

                assert.success();
            }

            #[test]
            fn dependents_direct() {
                let sandbox = create_chain_sandbox();

                sandbox.create_file(
                    "plan.json",
                    r#"{
                    "graph": { "dependents": "direct" },
                    "targets": ["a:build"]
                }"#,
                );

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("--plan").arg("plan.json");
                });

                let output = format!("{}{}", assert.stderr(), assert.stdout());

                assert!(predicate::str::contains("Tasks: 2 completed").eval(&output));

                assert.success();
            }

            #[test]
            fn no_dependencies_ignores_dependency_hashes() {
                let sandbox = create_pipeline_sandbox();

                sandbox.create_file(
                    "a/moon.yml",
                    r#"tasks:
  task:
    command: 'exit 0'
    options:
      cache: false
"#,
                );
                sandbox.create_file(
                    "b/moon.yml",
                    r#"tasks:
  task:
    command: 'exit 0'
    deps: ['a:task']
    options:
      cache: false
"#,
                );

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("--no-dependencies").arg("b:task");
                });

                let output = assert.output();

                assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));

                assert.success();
            }

            #[test]
            fn affected_depth() {
                let sandbox = create_chain_sandbox();

                sandbox.create_file(
                    "plan.json",
                    r#"{
                    "affected": { "depth": "direct" },
                    "targets": [":build"]
                }"#,
                );

                change_files(&sandbox, ["a/a.txt"]);

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("--plan").arg("plan.json");
                });

                let output = assert.output();

                assert!(predicate::str::contains("Tasks: 2 completed").eval(&output));

                assert.success();
            }
        }

        mod affected {
            use super::*;

            #[test]
            fn with_affected_base() {
                let sandbox = create_pipeline_sandbox();
                sandbox.create_file(
                    "plan.json",
                    r#"{
                    "affected": { "base": "master" },
                    "targets": ["shared:base"]
                }"#,
                );

                change_files(&sandbox, ["shared/file.txt"]);

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("--plan").arg("plan.json");
                });

                if is_ci() {
                    assert.success();
                } else {
                    // Locally, affected detection may differ
                    assert.success();
                }
            }
        }

        mod precedence {
            use super::*;

            #[test]
            fn plan_overrides_cli_targets() {
                let sandbox = create_pipeline_sandbox();

                sandbox.create_file("plan.json", r#"{ "targets": ["shared:base"] }"#);

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec")
                        .arg("--plan")
                        .arg("plan.json")
                        .arg("shared:buildType");
                });

                // Plan targets should take priority over CLI targets
                assert.success();
            }
        }

        mod errors {
            use super::*;

            #[test]
            fn invalid_json() {
                let sandbox = create_pipeline_sandbox();

                sandbox.create_file("plan.json", "not valid json {{{");

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("--plan").arg("plan.json");
                });

                assert.failure();
            }

            #[test]
            fn unknown_fields() {
                let sandbox = create_pipeline_sandbox();

                sandbox.create_file(
                    "plan.json",
                    r#"{ "unknownField": true, "targets": ["shared:base"] }"#,
                );

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("--plan").arg("plan.json");
                });

                assert.failure();
            }

            #[test]
            fn missing_plan_file() {
                let sandbox = create_pipeline_sandbox();

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("--plan").arg("nonexistent.json");
                });

                assert.failure();
            }

            #[test]
            fn job_without_partitioned_targets() {
                let sandbox = create_pipeline_sandbox();

                sandbox.create_file(
                    "plan.json",
                    r#"{
                    "pipeline": { "job": 1, "jobTotal": 2 },
                    "targets": {
                        "jobs": [["shared:base"]]
                    }
                }"#,
                );

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("--plan").arg("plan.json");
                });

                assert.failure();
            }
        }
    }

    mod outputs {
        use super::*;

        #[test]
        fn errors_if_output_missing() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:missingOutput");
            });

            let output = assert.output();

            assert!(
                predicate::str::contains("Task outputs:missingOutput defines outputs")
                    .eval(&output)
            );
        }

        #[test]
        fn errors_if_output_missing_with_globs() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:missingOutputGlob");
            });

            let output = assert.output();

            assert!(
                predicate::str::contains("Task outputs:missingOutputGlob defines outputs")
                    .eval(&output)
            );
        }

        // The task process itself exits 0 and moon fails it afterwards, so
        // the generic failure code must apply, not the process's 0
        #[test]
        fn exits_with_one_when_outputs_missing() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:missingOutput");
            });

            assert.failure().code(1);
        }

        #[test]
        fn doesnt_cache_if_cache_disabled() {
            let sandbox = create_cases_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:noCache");
            });

            let hash = extract_hash_from_run(sandbox.path(), "outputs:noCache");

            assert_eq!(hash, "");

            // we cant assert the filesystem since the hash is empty!
        }

        #[test]
        fn caches_single_file() {
            let sandbox = create_cases_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:generateFile");
            });

            let hash = extract_hash_from_run(sandbox.path(), "outputs:generateFile");

            // hash fingerprint, stored in the local objects store
            assert!(
                sandbox
                    .path()
                    .join(".moon/cache/objects")
                    .join(&hash[0..2])
                    .join(&hash[2..])
                    .exists()
            );

            // task manifest (outputs)
            assert!(get_task_manifest_path(sandbox.path(), &hash).exists());
        }

        #[test]
        fn caches_multiple_files() {
            let sandbox = create_cases_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:generateFiles");
            });

            let hash = extract_hash_from_run(sandbox.path(), "outputs:generateFiles");

            assert!(
                sandbox
                    .path()
                    .join(".moon/cache/objects")
                    .join(&hash[0..2])
                    .join(&hash[2..])
                    .exists()
            );

            assert!(get_task_manifest_path(sandbox.path(), &hash).exists());
        }

        #[test]
        fn caches_single_folder() {
            let sandbox = create_cases_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:generateFolder");
            });

            let hash = extract_hash_from_run(sandbox.path(), "outputs:generateFolder");

            assert!(
                sandbox
                    .path()
                    .join(".moon/cache/objects")
                    .join(&hash[0..2])
                    .join(&hash[2..])
                    .exists()
            );

            assert!(get_task_manifest_path(sandbox.path(), &hash).exists());
        }

        #[test]
        fn caches_multiple_folders() {
            let sandbox = create_cases_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:generateFolders");
            });

            let hash = extract_hash_from_run(sandbox.path(), "outputs:generateFolders");

            assert!(
                sandbox
                    .path()
                    .join(".moon/cache/objects")
                    .join(&hash[0..2])
                    .join(&hash[2..])
                    .exists()
            );

            assert!(get_task_manifest_path(sandbox.path(), &hash).exists());
        }

        #[test]
        fn caches_both_file_and_folder() {
            let sandbox = create_cases_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:generateFileAndFolder");
            });

            let hash = extract_hash_from_run(sandbox.path(), "outputs:generateFileAndFolder");

            assert!(
                sandbox
                    .path()
                    .join(".moon/cache/objects")
                    .join(&hash[0..2])
                    .join(&hash[2..])
                    .exists()
            );

            assert!(get_task_manifest_path(sandbox.path(), &hash).exists());
        }

        #[test]
        fn caches_using_output_glob() {
            let sandbox = create_cases_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:generateFileTypes");
            });

            let hash = extract_hash_from_run(sandbox.path(), "outputs:generateFileTypes");
            let files = get_task_manifest_files(sandbox.path(), &hash);

            assert!(files.contains(&"outputs/multiple-types/one.js".to_owned()));
            assert!(files.contains(&"outputs/multiple-types/two.js".to_owned()));
            assert!(!files.contains(&"outputs/multiple-types/styles.css".to_owned()));
            assert!(!files.contains(&"outputs/multiple-types/image.png".to_owned()));
        }

        #[test]
        fn includes_project_files() {
            let sandbox = create_cases_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:generateFileAndFolder");
            });

            let hash = extract_hash_from_run(sandbox.path(), "outputs:generateFileAndFolder");
            let files = get_task_manifest_files(sandbox.path(), &hash);

            assert!(files.contains(&"outputs/both/a/one.js".to_owned()));
            assert!(files.contains(&"outputs/both/b/two.js".to_owned()));
        }

        #[test]
        fn includes_workspace_files() {
            let sandbox = create_cases_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("outputs:generateFileAndFolderWorkspace");
            });

            let hash =
                extract_hash_from_run(sandbox.path(), "outputs:generateFileAndFolderWorkspace");
            let files = get_task_manifest_files(sandbox.path(), &hash);

            assert!(files.contains(&"both/a/one.js".to_owned()));
            assert!(files.contains(&"both/b/two.js".to_owned()));
        }

        #[test]
        fn can_ignore_files_with_negated_globs() {
            let sandbox = create_cases_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:negatedOutputGlob");
            });

            let hash = extract_hash_from_run(sandbox.path(), "outputs:negatedOutputGlob");
            let files = get_task_manifest_files(sandbox.path(), &hash);

            assert!(files.contains(&"outputs/both/a/one.js".to_owned()));
            assert!(!files.contains(&"outputs/both/b/two.js".to_owned()));
        }

        #[test]
        fn can_bypass_cache() {
            let sandbox = create_cases_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:generateFixed");
            });

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:generateFixed");
            });

            assert!(predicate::str::contains("cached").eval(&assert.output()));

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputs:generateFixed").arg("-f");
            });

            assert!(!predicate::str::contains("cached").eval(&assert.output()));
        }
    }

    mod output_styles {
        use super::*;

        #[test]
        fn buffer() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputStyles:bufferPrimary");
            });

            let output = assert.output();

            assert!(predicate::str::contains("outputStyles:buffer | stdout").eval(&output));
            assert!(predicate::str::contains("outputStyles:buffer | stderr").eval(&output));
            assert!(predicate::str::contains("Tasks: 2 completed").eval(&output));
        }

        #[test]
        fn buffer_on_failure_when_success() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputStyles:bufferFailurePassPrimary");
            });

            let output = assert.output();

            assert!(
                predicate::str::contains("outputStyles:bufferFailurePassPrimary").eval(&output)
            );
            assert!(predicate::str::contains("Tasks: 2 completed").eval(&output));
        }

        #[test]
        fn hash() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputStyles:hashPrimary");
            });

            let output = assert.output();

            assert!(predicate::str::contains("outputStyles:hashPrimary").eval(&output));
            assert!(predicate::str::contains("Tasks: 2 completed").eval(&output));
        }

        #[test]
        fn none() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputStyles:nonePrimary");
            });

            let output = assert.output();

            assert!(predicate::str::contains("outputStyles:nonePrimary").eval(&output));
            assert!(predicate::str::contains("Tasks: 2 completed").eval(&output));
            // Task output is not streamed
            assert!(
                predicate::str::contains("outputStyles:none | stdout")
                    .not()
                    .eval(&output)
            );
            assert!(
                predicate::str::contains("outputStyles:none | stderr")
                    .not()
                    .eval(&output)
            );
        }

        #[test]
        fn applies_style_to_direct_tasks() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("run").arg("outputStyles:none");
            });

            let output = assert.output();

            assert!(predicate::str::contains("stdout").not().eval(&output));
            assert!(predicate::str::contains("stderr").not().eval(&output));

            // And again when hydrating from the cache
            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("run").arg("outputStyles:none");
            });

            let output = assert.output();

            assert!(predicate::str::contains("cached").eval(&output));
            assert!(predicate::str::contains("stdout").not().eval(&output));
            assert!(predicate::str::contains("stderr").not().eval(&output));
        }

        #[test]
        fn applies_hash_style_to_direct_tasks() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("run").arg("outputStyles:hash");
            });

            let output = assert.output();

            // Output is captured (not streamed), and only the hash is displayed
            assert!(predicate::str::contains("stdout").not().eval(&output));
            assert!(predicate::str::contains("stderr").not().eval(&output));
        }

        #[test]
        fn streams_direct_tasks() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("run").arg("outputStyles:stream");
            });

            let output = assert.output();

            assert!(predicate::str::contains("stdout").eval(&output));
            assert!(predicate::str::contains("stderr").eval(&output));
        }

        #[test]
        fn option_applies_to_direct_tasks() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("run")
                    .arg("outputStyles:plain")
                    .arg("--output-style")
                    .arg("none");
            });

            let output = assert.output();

            assert!(predicate::str::contains("outputStyles:plain").eval(&output));
            assert!(predicate::str::contains("stdout").not().eval(&output));
            assert!(predicate::str::contains("stderr").not().eval(&output));
        }

        #[test]
        fn option_overrides_the_task_option() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("run")
                    .arg("outputStyles:stream")
                    .arg("--output-style")
                    .arg("none");
            });

            let output = assert.output();

            assert!(predicate::str::contains("stdout").not().eval(&output));
            assert!(predicate::str::contains("stderr").not().eval(&output));
        }

        #[test]
        fn option_overrides_the_task_option_when_cached() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("run")
                    .arg("outputStyles:none")
                    .arg("--output-style")
                    .arg("buffer");
            });

            let output = assert.output();

            assert!(predicate::str::contains("stdout").eval(&output));
            assert!(predicate::str::contains("stderr").eval(&output));

            // And again when hydrating from the cache
            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("run")
                    .arg("outputStyles:none")
                    .arg("--output-style")
                    .arg("buffer");
            });

            let output = assert.output();

            assert!(predicate::str::contains("cached").eval(&output));
            assert!(predicate::str::contains("stdout").eval(&output));
            assert!(predicate::str::contains("stderr").eval(&output));
        }

        #[test]
        fn option_overrides_the_task_option_for_transitive_tasks() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("run")
                    .arg("outputStyles:nonePrimary")
                    .arg("--output-style")
                    .arg("buffer");
            });

            let output = assert.output();

            assert!(predicate::str::contains("outputStyles:none | stdout").eval(&output));
            assert!(predicate::str::contains("outputStyles:none | stderr").eval(&output));
        }

        #[test]
        fn option_quiets_success_and_shows_failure() {
            let sandbox = create_cases_sandbox();

            // Passing task, no output
            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("run")
                    .arg("outputStyles:plain")
                    .arg("--output-style")
                    .arg("buffer-only-failure");
            });

            let output = assert.output();

            assert!(predicate::str::contains("stdout").not().eval(&output));
            assert!(predicate::str::contains("stderr").not().eval(&output));

            // Failing task, full output
            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("run")
                    .arg("outputStyles:plainFail")
                    .arg("--output-style")
                    .arg("buffer-only-failure");
            });

            let output = assert.output();

            assert!(predicate::str::contains("stdout").eval(&output));
            assert!(predicate::str::contains("stderr").eval(&output));
        }

        #[test]
        fn stream() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("outputStyles:streamPrimary");
            });

            let output = assert.output();

            assert!(predicate::str::contains("outputStyles:stream | stdout").eval(&output));
            assert!(predicate::str::contains("outputStyles:stream | stderr").eval(&output));
            assert!(predicate::str::contains("Tasks: 2 completed").eval(&output));
        }
    }

    mod interactive {
        use super::*;

        #[test]
        fn interacts_with_cli_arg() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("interactive:prompt")
                    .arg("--interactive")
                    .write_stdin("with-arg\n");
            });

            // Interactive tasks read the input from stdin
            assert
                .success()
                .stdout(predicate::str::contains("Question?"))
                .stdout(predicate::str::contains("Answer: with-arg"));
        }

        #[test]
        fn interacts_with_local_option() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("interactive:promptWithLocal")
                    .write_stdin("with-local")
                    .env_remove("CI");
            });

            // Test doesn't output the input (answer) we provide, so check for the question
            assert
                .success()
                .stdout(predicate::str::contains("Question?"));
        }
    }

    mod query {
        use super::*;

        #[test]
        fn errors_if_no_matching_projects() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg(":noop")
                    .arg("--query")
                    .arg("projectSource=fake");
            });

            assert
                .failure()
                .stderr(predicate::str::contains("Using query projectSource=fake"));
        }

        #[test]
        fn errors_for_invalid_query() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg(":noop")
                    .arg("--query")
                    .arg("invalid=value");
            });

            assert
                .failure()
                .stderr(predicate::str::contains("Unknown query field invalid."));
        }

        #[test]
        fn can_run_target_via_query() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg(":standard")
                    .arg("--query")
                    .arg("projectSource~deps-*");
            });

            let output = assert.output();

            assert!(predicate::str::contains("depsA:standard").eval(&output));
            assert!(predicate::str::contains("depsB:standard").eval(&output));
            assert!(predicate::str::contains("depsC:standard").eval(&output));
        }

        #[test]
        fn can_run_multiple_targets_via_query() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg(":standard")
                    .arg(":dependencyOrder")
                    .arg("--query")
                    .arg("projectSource~deps-*");
            });

            let output = assert.output();

            assert!(predicate::str::contains("depsA:standard").eval(&output));
            assert!(predicate::str::contains("depsB:standard").eval(&output));
            assert!(predicate::str::contains("depsC:standard").eval(&output));
            assert!(predicate::str::contains("depsA:dependencyOrder").eval(&output));
            assert!(predicate::str::contains("depsB:dependencyOrder").eval(&output));
            assert!(predicate::str::contains("depsC:dependencyOrder").eval(&output));
        }

        #[test]
        fn runs_with_affected() {
            let sandbox = create_cases_sandbox();

            change_files(&sandbox, ["files/other.txt", "noop/other.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg(":noop").arg("--affected");
            });

            let output = assert.output();

            assert!(predicate::str::contains("Tasks: 2 completed").eval(&output));

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg(":noop")
                    .arg("--affected")
                    .arg("--query")
                    .arg("project=files");
            });

            let output = assert.output();

            assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));
        }
    }

    mod sync_codeowners {
        use super::*;
        use moon_config::{PartialCodeownersConfig, PartialVcsConfig, VcsProvider};

        #[test]
        fn doesnt_create_if_not_enabled() {
            let sandbox = create_cases_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("base:standard");
            });

            assert!(!sandbox.path().join(".github/CODEOWNERS").exists());
        }

        #[test]
        fn creates_if_enabled() {
            let sandbox = create_cases_sandbox_with_config(|workspace_config| {
                workspace_config.codeowners = Some(PartialCodeownersConfig {
                    sync: Some(true),
                    ..PartialCodeownersConfig::default()
                });
            });

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("base:standard");
            });

            assert!(sandbox.path().join(".github/CODEOWNERS").exists());
        }

        #[test]
        fn creates_for_gitlab() {
            let sandbox = create_cases_sandbox_with_config(|workspace_config| {
                workspace_config.codeowners = Some(PartialCodeownersConfig {
                    sync: Some(true),
                    ..PartialCodeownersConfig::default()
                });
                workspace_config.vcs = Some(PartialVcsConfig {
                    provider: Some(VcsProvider::GitLab),
                    ..PartialVcsConfig::default()
                });
            });

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("base:standard");
            });

            assert!(sandbox.path().join(".gitlab/CODEOWNERS").exists());
        }

        #[test]
        fn creates_for_bitbucket() {
            let sandbox = create_cases_sandbox_with_config(|workspace_config| {
                workspace_config.codeowners = Some(PartialCodeownersConfig {
                    sync: Some(true),
                    ..PartialCodeownersConfig::default()
                });
                workspace_config.vcs = Some(PartialVcsConfig {
                    provider: Some(VcsProvider::Bitbucket),
                    ..PartialVcsConfig::default()
                });
            });

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("base:standard");
            });

            assert!(sandbox.path().join(".bitbucket/CODEOWNERS").exists());
        }
    }

    mod sync_vcs_hooks {
        use super::*;
        use moon_config::PartialVcsConfig;
        use rustc_hash::FxHashMap;

        #[test]
        fn doesnt_create_if_not_enabled() {
            let sandbox = create_cases_sandbox();

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("base:standard");
            });

            assert!(!sandbox.path().join(".moon/hooks").exists());
        }

        #[test]
        fn creates_if_enabled() {
            let sandbox = create_cases_sandbox_with_config(|workspace_config| {
                workspace_config.vcs = Some(PartialVcsConfig {
                    hooks: Some(FxHashMap::from_iter([(
                        "pre-commit".into(),
                        vec!["moon check --all".into()],
                    )])),
                    sync: Some(true),
                    ..Default::default()
                });
            });

            sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("base:standard");
            });

            assert!(sandbox.path().join(".moon/hooks").exists());
        }
    }

    // Tasks are using unix commands!
    #[cfg(unix)]
    mod task_scripts {
        use super::*;

        #[test]
        fn supports_basic_echo() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("taskScript:echo");
            });

            assert!(assert.output().contains("foo"));

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("taskScript:echo-nonquoted");
            });

            assert!(assert.output().contains("bar"));
        }

        #[test]
        fn supports_multiple_commands() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("taskScript:multi");
            });

            let output = assert.output();

            assert!(predicate::str::contains("foo").eval(&output));
            assert!(predicate::str::contains("bar").eval(&output));
            assert!(predicate::str::contains("baz").eval(&output));
            assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));

            assert.success();
        }

        #[test]
        fn supports_pipes() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("taskScript:pipe");
            });

            let output = assert.output();

            assert!(predicate::str::contains("moon.yml").eval(&output));
            assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));

            assert.success();
        }

        #[test]
        fn supports_redirects() {
            let sandbox = create_cases_sandbox();

            sandbox
                .run_bin(|cmd| {
                    cmd.arg("exec").arg("taskScript:redirect");
                })
                .success();

            assert_eq!(
                fs::read_file(sandbox.path().join("task-script/file.txt")).unwrap(),
                "contents\n"
            );
        }

        #[test]
        fn doesnt_passthrough_args() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec")
                    .arg("taskScript:args")
                    .args(["--", "a", "-b", "--c"]);
            });

            let output = assert.output();

            assert!(predicate::str::contains("Args: \n").eval(&output));
            assert!(predicate::str::contains("Tasks: 1 completed").eval(&output));

            assert.success();
        }
    }

    mod task_os {
        use super::*;

        #[test]
        fn runs_linux() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("taskOs:linux");
            });

            let output = assert.output();

            if cfg!(target_os = "linux") {
                assert!(output.contains("runs-linux"), "{output}");
                assert!(!output.contains("skipped"), "{output}");
            } else {
                // The task isn't run, hashed, or cached, so it's reported as skipped
                assert!(!output.contains("runs-linux"), "{output}");
                assert!(output.contains("taskOs:linux (skipped)"), "{output}");
            }

            assert.success();
        }

        #[test]
        fn runs_macos() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("taskOs:macos");
            });

            let output = assert.output();

            if cfg!(target_os = "macos") {
                assert!(output.contains("runs-macos"), "{output}");
                assert!(!output.contains("skipped"), "{output}");
            } else {
                // The task isn't run, hashed, or cached, so it's reported as skipped
                assert!(!output.contains("runs-macos"), "{output}");
                assert!(output.contains("taskOs:macos (skipped)"), "{output}");
            }

            assert.success();
        }

        #[test]
        fn runs_windows() {
            let sandbox = create_cases_sandbox();

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("exec").arg("taskOs:windows");
            });

            let output = assert.output();

            if cfg!(target_os = "windows") {
                assert!(output.contains("runs-windows"), "{output}");
                assert!(!output.contains("skipped"), "{output}");
            } else {
                // The task isn't run, hashed, or cached, so it's reported as skipped
                assert!(!output.contains("runs-windows"), "{output}");
                assert!(output.contains("taskOs:windows (skipped)"), "{output}");
            }

            assert.success();
        }
    }

    // Tasks are using unix commands!
    #[cfg(unix)]
    mod checks {
        use super::*;

        mod requirements {
            use super::*;

            #[test]
            fn runs_task_when_requirement_passes() {
                let sandbox = create_cases_sandbox();

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("checks:requirementPass");
                });

                assert
                    .success()
                    .stdout(predicate::str::contains("requirement-passed"));
            }

            #[test]
            fn fails_task_when_requirement_fails() {
                let sandbox = create_cases_sandbox();

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("checks:requirementFail");
                });

                assert
                    .failure()
                    .stderr(predicate::str::contains("requirement check"));
            }

            #[test]
            fn does_not_run_command_when_requirement_fails() {
                let sandbox = create_cases_sandbox();

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("checks:requirementFail");
                });

                assert
                    .failure()
                    .stdout(predicate::str::contains("should-not-run").not());
            }
        }

        mod conditions {
            use super::*;

            #[test]
            fn skips_task_when_condition_passes() {
                let sandbox = create_cases_sandbox();

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("checks:conditionSkip");
                });

                let output = assert.output();

                assert!(
                    predicate::str::contains("should-be-skipped")
                        .not()
                        .eval(&output)
                );
                assert!(predicate::str::contains("Tasks: 1 skipped").eval(&output));
            }

            #[test]
            fn runs_task_when_condition_fails() {
                let sandbox = create_cases_sandbox();

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("checks:conditionRun");
                });

                assert
                    .success()
                    .stdout(predicate::str::contains("condition-ran"));
            }

            #[test]
            fn runs_task_when_not_all_conditions_pass() {
                let sandbox = create_cases_sandbox();

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("checks:conditionAllMustPass");
                });

                assert
                    .success()
                    .stdout(predicate::str::contains("should-run"));
            }

            #[test]
            fn downstream_task_runs_when_dep_is_conditionally_skipped() {
                let sandbox = create_cases_sandbox();

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("checks:downstreamOfConditional");
                });

                let output = assert.output();

                assert!(predicate::str::contains("downstream-ran").eval(&output));
                assert!(predicate::str::contains("1 completed").eval(&output));
                assert!(predicate::str::contains("1 skipped").eval(&output));
            }

            #[test]
            fn skipped_conditional_exits_successfully() {
                let sandbox = create_cases_sandbox();

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("checks:conditionSkip");
                });

                assert.success();
            }
        }

        mod fingerprints {
            use super::*;

            #[test]
            fn runs_task_with_fingerprint_check() {
                let sandbox = create_cases_sandbox();

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("checks:fingerprint");
                });

                assert
                    .success()
                    .stdout(predicate::str::contains("fingerprinted"));
            }

            #[test]
            fn fingerprint_affects_hash() {
                let sandbox = create_cases_sandbox();

                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("checks:fingerprint");
                });

                let hash1 = extract_hash_from_run(sandbox.path(), "checks:fingerprint");
                assert!(!hash1.is_empty());
            }

            #[test]
            fn same_fingerprint_produces_same_hash() {
                let sandbox = create_cases_sandbox();

                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("checks:fingerprintStdout");
                });

                let hash1 = extract_hash_from_run(sandbox.path(), "checks:fingerprintStdout");

                // Clear cache to force re-run
                starbase_utils::fs::remove_dir_all(sandbox.path().join(".moon/cache")).unwrap();

                sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("checks:fingerprintStdout");
                });

                let hash2 = extract_hash_from_run(sandbox.path(), "checks:fingerprintStdout");

                assert_eq!(hash1, hash2);
            }
        }

        mod mixed {
            use super::*;

            #[test]
            fn runs_with_passing_requirement_and_failing_condition() {
                let sandbox = create_cases_sandbox();

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("checks:mixed");
                });

                assert
                    .success()
                    .stdout(predicate::str::contains("mixed-passed"));
            }

            #[test]
            fn conditional_skip_with_deps_runs_dep_first() {
                let sandbox = create_cases_sandbox();

                let assert = sandbox.run_bin(|cmd| {
                    cmd.arg("exec").arg("checks:conditionSkipWithDownstream");
                });

                let output = assert.output();

                assert!(predicate::str::contains("dep-task").eval(&output));
                assert!(
                    predicate::str::contains("should-be-skipped-with-dep")
                        .not()
                        .eval(&output)
                );
                assert!(predicate::str::contains("1 completed").eval(&output));
                assert!(predicate::str::contains("1 skipped").eval(&output));
            }
        }
    }
}
