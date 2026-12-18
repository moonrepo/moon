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

mod ci {
    use super::*;

    mod dependents {
        use super::*;

        #[test]
        fn doesnt_run_direct_dependents_by_default() {
            let sandbox = create_chain_sandbox();

            commit_files(&sandbox, ["a/a.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("ci").arg("a:build").arg("--base").arg("master");
            });

            let output = assert.output();

            assert!(predicate::str::contains("RunTask(a:build)").eval(&output));
            assert!(!predicate::str::contains("RunTask(b:build)").eval(&output));

            assert.success();
        }

        #[test]
        fn runs_direct_dependents_when_requested() {
            let sandbox = create_chain_sandbox();

            commit_files(&sandbox, ["a/a.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("ci")
                    .arg("a:build")
                    .arg("--base")
                    .arg("master")
                    .arg("--dependents")
                    .arg("direct");
            });

            let output = assert.output();

            assert!(predicate::str::contains("RunTask(a:build)").eval(&output));
            assert!(predicate::str::contains("RunTask(b:build)").eval(&output));
            assert!(!predicate::str::contains("RunTask(c:build)").eval(&output));

            assert.success();
        }

        #[test]
        fn runs_affected_dependents_within_targets() {
            let sandbox = create_chain_sandbox();

            commit_files(&sandbox, ["a/a.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("ci").arg("--base").arg("master");
            });

            let output = assert.output();

            assert!(predicate::str::contains("RunTask(a:build)").eval(&output));
            assert!(predicate::str::contains("RunTask(b:build)").eval(&output));
            assert!(predicate::str::contains("RunTask(c:build)").eval(&output));

            assert.success();
        }

        #[test]
        fn can_limit_affected_depth() {
            let sandbox = create_chain_sandbox();

            commit_files(&sandbox, ["a/a.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("ci")
                    .arg("--base")
                    .arg("master")
                    .arg("--affected-depth")
                    .arg("none");
            });

            let output = assert.output();

            assert!(predicate::str::contains("RunTask(a:build)").eval(&output));
            assert!(!predicate::str::contains("RunTask(b:build)").eval(&output));
            assert!(!predicate::str::contains("RunTask(c:build)").eval(&output));

            assert.success();
        }
    }

    mod jobs {
        use super::*;

        // Affected checks are disabled in a shallow clone, so an empty job
        // isn't empty because nothing is affected
        #[test]
        fn passes_in_a_shallow_clone_when_other_jobs_have_all_targets() {
            let sandbox = create_chain_sandbox();
            let head = std::fs::read_to_string(sandbox.path().join(".git/refs/heads/master"));

            sandbox.create_file(".git/shallow", head.unwrap());

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("ci").args(["--job", "1", "--job-total", "2"]);
            });

            let output = assert.output();

            assert!(predicate::str::contains("No tasks to run in this job").eval(&output));

            assert.success();
        }
    }

    mod plan {
        use super::*;

        #[test]
        fn runs_all_tasks_when_the_plan_has_no_targets() {
            let sandbox = create_persistent_sandbox();

            commit_files(&sandbox, ["app/build.txt", "app/server.txt"]);

            sandbox.create_file(
                "plan.json",
                r#"{ "pipeline": { "jobWeights": { "app:build": 5 } } }"#,
            );

            // Don't affect `app:e2e` through its dependency on `app:server`
            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("ci")
                    .args(["--plan", "plan.json"])
                    .args(["--base", "master"])
                    .args(["--affected-depth", "none"]);
            });

            let output = assert.output();

            assert!(predicate::str::contains("RunTask(app:build)").eval(&output));
            assert!(!predicate::str::contains("(app:server)").eval(&output));

            assert.success();
        }
    }

    mod persistent {
        use super::*;

        #[test]
        fn doesnt_run_on_its_own() {
            let sandbox = create_persistent_sandbox();

            commit_files(&sandbox, ["app/server.txt"]);

            // Don't affect `app:e2e` through its dependency on `app:server`
            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("ci")
                    .arg("--base")
                    .arg("master")
                    .arg("--affected-depth")
                    .arg("none");
            });

            let output = assert.output();

            assert!(predicate::str::contains("No tasks affected by changed files").eval(&output));
            assert!(!predicate::str::contains("RunPersistentTask(app:server)").eval(&output));

            assert.success();
        }

        #[test]
        fn doesnt_print_notice_when_quiet() {
            let sandbox = create_persistent_sandbox();

            commit_files(&sandbox, ["app/server.txt"]);

            // Don't affect `app:e2e` through its dependency on `app:server`,
            // so that no tasks are affected
            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("ci")
                    .arg("--base")
                    .arg("master")
                    .arg("--affected-depth")
                    .arg("none")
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
        fn runs_as_a_dependency_of_an_affected_dependent() {
            let sandbox = create_persistent_sandbox();

            commit_files(&sandbox, ["app/server.txt"]);

            // `app:e2e` is affected through its dependency on `app:server`
            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("ci").arg("--base").arg("master");
            });

            let output = assert.output();

            assert!(predicate::str::contains("RunTask(app:e2e)").eval(&output));
            assert!(predicate::str::contains("RunPersistentTask(app:server)").eval(&output));

            assert.success();
        }

        #[test]
        fn doesnt_run_as_a_dependent() {
            let sandbox = create_persistent_sandbox();

            commit_files(&sandbox, ["app/build.txt", "app/server.txt"]);

            let assert = sandbox.run_bin(|cmd| {
                cmd.arg("ci")
                    .arg("app:build")
                    .arg("--base")
                    .arg("master")
                    .arg("--dependents")
                    .arg("direct");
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
}
