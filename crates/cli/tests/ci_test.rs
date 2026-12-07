mod utils;

use moon_test_utils::{MoonSandbox, create_empty_moon_sandbox, predicates::prelude::*};
use utils::change_branch;

// The persistent tasks have no command, so that they complete instead
// of running forever, as a failing test would otherwise never finish
fn create_persistent_sandbox() -> MoonSandbox {
    let sandbox = create_empty_moon_sandbox();
    sandbox.with_default_projects();
    sandbox.create_file(
        "app/moon.yml",
        r#"
tasks:
  build:
    command: 'noop'
    inputs:
      - 'build.txt'
  server:
    command: 'noop'
    deps:
      - 'build'
    inputs:
      - 'server.txt'
    options:
      persistent: true
      runInCI: true
  e2e:
    command: 'noop'
    deps:
      - target: 'server'
        type: 'wait'
    inputs:
      - 'e2e.txt'
"#,
    );
    sandbox.enable_git();
    sandbox
}

// `moon ci` compares revisions, and not the working tree
fn commit_files<I: IntoIterator<Item = V>, V: AsRef<str>>(sandbox: &MoonSandbox, files: I) {
    change_branch(sandbox, "branch");

    for file in files {
        sandbox.create_file(file.as_ref(), "contents");
    }

    sandbox.run_git(|cmd| {
        cmd.args(["add", "--all", "."]);
    });

    sandbox.run_git(|cmd| {
        cmd.args(["commit", "-m", "Change"]);
    });
}

mod ci {
    use super::*;

    mod persistent {
        use super::*;

        #[test]
        fn doesnt_run_on_its_own() {
            let sandbox = create_persistent_sandbox();

            commit_files(&sandbox, ["app/server.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("ci").arg("--base").arg("master");
            });

            let output = assert.output();

            assert!(predicate::str::contains("No tasks affected by changed files").eval(&output));
            assert!(!predicate::str::contains("RunPersistentTask(app:server)").eval(&output));

            assert.success();
        }

        #[test]
        fn doesnt_run_as_a_dependent() {
            let sandbox = create_persistent_sandbox();

            commit_files(&sandbox, ["app/build.txt", "app/server.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("ci").arg("app:build").arg("--base").arg("master");
            });

            let output = assert.output();

            assert!(predicate::str::contains("RunTask(app:build)").eval(&output));
            assert!(!predicate::str::contains("RunPersistentTask(app:server)").eval(&output));

            assert.success();
        }

        #[test]
        fn runs_as_a_dependency() {
            let sandbox = create_persistent_sandbox();

            commit_files(&sandbox, ["app/e2e.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("ci").arg("--base").arg("master");
            });

            let output = assert.output();

            assert!(predicate::str::contains("RunTask(app:e2e)").eval(&output));
            assert!(predicate::str::contains("RunPersistentTask(app:server)").eval(&output));

            assert.success();
        }

        #[test]
        fn runs_when_requested() {
            let sandbox = create_persistent_sandbox();

            commit_files(&sandbox, ["app/server.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("ci").arg("app:server").arg("--base").arg("master");
            });

            let output = assert.output();

            assert!(predicate::str::contains("RunPersistentTask(app:server)").eval(&output));

            assert.success();
        }
    }

    // https://github.com/moonrepo/moon/issues/2791
    mod no_commits {
        use super::*;

        #[test]
        fn runs_tasks_affected_by_uncommitted_files() {
            let sandbox = create_empty_moon_sandbox();
            sandbox.with_default_projects();
            sandbox.create_file(
                "app/moon.yml",
                r#"
tasks:
  build:
    command: 'noop'
"#,
            );
            sandbox.run_git(|cmd| {
                cmd.args(["init", "--initial-branch", "master"]);
            });

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("ci");
            });

            let output = assert.output();

            assert!(predicate::str::contains("RunTask(app:build)").eval(&output));

            assert.success();
        }
    }

    mod sharding {
        use super::*;

        fn create_sharding_sandbox() -> MoonSandbox {
            let sandbox = create_empty_moon_sandbox();
            sandbox.with_default_projects();
            sandbox.create_file(
                "app/moon.yml",
                r#"
tasks:
  setup:
    command: 'noop'
    options:
      ciWeight: 5
  test-a:
    command: 'noop'
    deps: ['setup']
    options:
      ciWeight: 10
  test-b:
    command: 'noop'
    deps: ['setup']
    options:
      ciWeight: 10
  lint:
    command: 'noop'
    options:
      ciWeight: 15
  typecheck:
    command: 'noop'
    options:
      ciWeight: 10
"#,
            );
            sandbox.enable_git();
            sandbox
        }

        #[test]
        fn groups_shared_dependencies_and_balances_weights_across_jobs() {
            let sandbox = create_sharding_sandbox();

            commit_files(&sandbox, ["app/file.txt"]);

            let job0 = sandbox.run_bin(|cmd| {
                cmd.args(["ci", "--base", "master", "--job", "0", "--job-total", "2"]);
            });
            let out0 = job0.output();
            job0.success();

            let job1 = sandbox.run_bin(|cmd| {
                cmd.args(["ci", "--base", "master", "--job", "1", "--job-total", "2"]);
            });
            let out1 = job1.output();
            job1.success();

            // Shared `app:setup` + its dependents (`test-a`, `test-b`) stay together in job 0
            assert!(predicate::str::contains("RunTask(app:setup)").eval(&out0));
            assert!(predicate::str::contains("RunTask(app:test-a)").eval(&out0));
            assert!(predicate::str::contains("RunTask(app:test-b)").eval(&out0));

            // Job 1 runs the independent tasks without duplicating `app:setup`
            assert!(!predicate::str::contains("RunTask(app:setup)").eval(&out1));
            assert!(predicate::str::contains("RunTask(app:lint)").eval(&out1));
            assert!(predicate::str::contains("RunTask(app:typecheck)").eval(&out1));
        }

        #[test]
        fn handles_more_jobs_than_components_cleanly() {
            let sandbox = create_sharding_sandbox();

            commit_files(&sandbox, ["app/file.txt"]);

            // Only 3 connected components (`{setup,test-a,test-b}`, `{lint}`, `{typecheck}`),
            // so job 3 of 4 receives 0 tasks and exits cleanly.
            let job3 = sandbox.run_bin(|cmd| {
                cmd.args(["ci", "--base", "master", "--job", "3", "--job-total", "4"]);
            });
            let out3 = job3.output();

            assert!(predicate::str::contains("No tasks assigned to job 3 of 4").eval(&out3));
            job3.success();
        }

        #[test]
        fn reports_and_fails_on_duplicate_targets_in_partitioned_plan() {
            let sandbox = create_sharding_sandbox();

            sandbox.create_file(
                "plan.json",
                r#"{
                    "pipeline": { "jobTotal": 2 },
                    "targets": {
                        "jobs": [
                            ["app:test-a"],
                            ["app:test-b"]
                        ]
                    }
                }"#,
            );

            // Default warns about duplicated shared dependency `app:setup` and succeeds
            let warn_assert = sandbox.run_bin(|cmd| {
                cmd.args(["exec", "--plan", "plan.json", "--job", "0"]);
            });
            let warn_output = warn_assert.output();

            assert!(predicate::str::contains("more than one job").eval(&warn_output));
            assert!(predicate::str::contains("app:setup").eval(&warn_output));
            warn_assert.success();

            // `--fail-on-duplicate` fails with an error
            let fail_assert = sandbox.run_bin(|cmd| {
                cmd.args([
                    "exec",
                    "--plan",
                    "plan.json",
                    "--job",
                    "0",
                    "--fail-on-duplicate",
                ]);
            });
            let fail_output = fail_assert.output();

            assert!(predicate::str::contains("app:setup").eval(&fail_output));
            fail_assert.failure();
        }
    }
}
