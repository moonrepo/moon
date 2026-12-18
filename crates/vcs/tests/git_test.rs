use moon_common::path::{RelativePath, RelativePathBuf, WorkspaceRelativePathBuf};
use moon_vcs::{ChangedFiles, ChangedStatus, Vcs, git::*};
use rustc_hash::FxHashMap;
use soft_canonicalize::soft_canonicalize;
use starbase_sandbox::{Sandbox, create_empty_sandbox, create_sandbox};
use std::fs;
use std::sync::Arc;

fn create_git_test_sandbox(bare: bool) -> Sandbox {
    let sandbox = create_empty_sandbox();

    sandbox.run_git(|cmd| {
        cmd.args([
            "clone",
            "https://github.com/moonrepo/git-test.git",
            ".",
            "--recurse-submodules",
        ]);

        if bare {
            cmd.arg("--bare");
        }
    });

    sandbox
}

fn create_root_sandbox(bare: bool) -> (Sandbox, Git) {
    let sandbox = create_git_test_sandbox(bare);
    let git = Git::load(sandbox.path(), "master", &["origin".into()]).unwrap();

    (sandbox, git)
}

fn create_worktree_sandbox(bare: bool) -> (Sandbox, Git) {
    let sandbox = create_git_test_sandbox(bare);

    sandbox.run_git(|cmd| {
        cmd.args(["worktree", "add", "trees/one", "-b", "one"]);
    });

    sandbox.run_git(|cmd| {
        cmd.args(["submodule", "update"])
            .current_dir(sandbox.path().join("trees/one"));
    });

    let git = Git::load(
        sandbox.path().join("trees/one"),
        "master",
        &["origin".into()],
    )
    .unwrap();

    (sandbox, git)
}

fn create_git_sandbox(fixture: &str) -> (Sandbox, Git) {
    let sandbox = create_sandbox(fixture);
    sandbox.enable_git();

    let git = Git::load(sandbox.path(), "master", &["origin".into()]).unwrap();

    (sandbox, git)
}

fn create_git_sandbox_with_ignored(fixture: &str) -> (Sandbox, Git) {
    let sandbox = create_sandbox(fixture);
    sandbox.enable_git();
    sandbox.create_file(".gitignore", "foo/*.txt");

    let git = Git::load(sandbox.path(), "master", &["origin".into()]).unwrap();

    (sandbox, git)
}

fn create_nested_git_sandbox() -> (Sandbox, Git) {
    let sandbox = create_sandbox("nested");
    sandbox.enable_git();

    let git = Git::load(
        sandbox.path().join("frontend"),
        "master",
        &["origin".into()],
    )
    .unwrap();

    (sandbox, git)
}

// Simulate a clone whose object database is unreachable: refs still point
// at commits, but no objects can be read. This happens with partial or
// reference clones whose borrowed objects (via alternates or promisor
// packs) are no longer accessible.
fn make_objects_unreachable(sandbox: &Sandbox) {
    let git_dir = sandbox.path().join(".git");

    fs::rename(git_dir.join("objects"), git_dir.join("objects-unreachable")).unwrap();
    fs::create_dir_all(git_dir.join("objects/info")).unwrap();
    fs::create_dir_all(git_dir.join("objects/pack")).unwrap();
}

fn create_changed_map<
    S: IntoIterator<Item = ChangedStatus>,
    I: IntoIterator<Item = V>,
    V: AsRef<str>,
>(
    statuses: S,
    files: I,
) -> FxHashMap<WorkspaceRelativePathBuf, Vec<ChangedStatus>> {
    let statuses = statuses.into_iter().collect::<Vec<_>>();

    FxHashMap::from_iter(
        files
            .into_iter()
            .map(|v| (WorkspaceRelativePathBuf::from(v.as_ref()), statuses.clone())),
    )
}

mod git {
    use super::*;

    #[tokio::test]
    async fn bin_version() {
        let (_sandbox, git) = create_git_sandbox("vcs");

        assert_eq!(git.get_version().await.unwrap().major, 2);
    }

    mod root {
        use super::*;

        #[test]
        fn supports_sha256() {
            let sandbox = create_git_test_sandbox(false);

            sandbox.run_git(|cmd| {
                cmd.args(["config", "core.repositoryFormatVersion", "1"]);
            });

            sandbox.run_git(|cmd| {
                cmd.args(["config", "extensions.objectFormat", "sha256"]);
            });

            Git::load(sandbox.path(), "master", &["origin".into()]).unwrap();
        }

        #[test]
        fn loads_trees() {
            let (sandbox, git) = create_root_sandbox(false);

            assert_eq!(git.repository_root, sandbox.path());
            assert_eq!(git.workspace_root, sandbox.path());
            assert_eq!(git.worktree.git_dir, sandbox.path().join(".git"));
            assert_eq!(git.worktree.work_dir, sandbox.path());
            assert_eq!(git.worktree.path.as_str(), "");
            assert_eq!(git.worktree.type_of, GitTreeType::Root);
            assert_eq!(
                git.submodules,
                vec![
                    Arc::new(GitTree {
                        git_dir: sandbox.path().join(".git/modules/submodules/mono"),
                        path: "submodules/mono".into(),
                        type_of: GitTreeType::Submodule,
                        work_dir: sandbox.path().join("submodules/mono"),
                        ..Default::default()
                    }),
                    Arc::new(GitTree {
                        git_dir: sandbox.path().join(".git/modules/submodules/poly"),
                        path: "submodules/poly".into(),
                        type_of: GitTreeType::Submodule,
                        work_dir: sandbox.path().join("submodules/poly"),
                        ..Default::default()
                    })
                ]
            )
        }

        #[test]
        fn loads_trees_when_bare() {
            let (sandbox, git) = create_root_sandbox(true);

            assert_eq!(git.repository_root, sandbox.path());
            assert_eq!(git.workspace_root, sandbox.path());
            assert_eq!(git.worktree.git_dir, sandbox.path());
            assert_eq!(git.worktree.work_dir, sandbox.path());
            assert_eq!(git.worktree.path.as_str(), "");
            assert_eq!(git.worktree.type_of, GitTreeType::Root);
            // Bare clones don't materialize submodule worktrees on disk,
            // so they're filtered out (otherwise spawning git in a missing
            // dir fails with ENOENT).
            assert!(git.submodules.is_empty());
        }

        #[test]
        fn loads_without_gitmodules_when_objects_unreachable() {
            let sandbox = create_sandbox("vcs");
            sandbox.enable_git();

            make_objects_unreachable(&sandbox);

            // Without a `.gitmodules` file, submodule enumeration must be
            // skipped entirely, since resolving it through the index or
            // HEAD tree requires reading the missing objects.
            let git = Git::load(sandbox.path(), "master", &["origin".into()]).unwrap();

            assert!(git.submodules.is_empty());
        }

        #[test]
        fn loads_with_gitmodules_when_objects_unreachable() {
            let sandbox = create_sandbox("vcs");
            sandbox.create_file(
                ".gitmodules",
                r#"
[submodule "vendored"]
	path = vendored
	url = https://example.com/vendored.git
"#,
            );
            sandbox.enable_git();

            make_objects_unreachable(&sandbox);

            // A `.gitmodules` file in the worktree is parsed directly,
            // without touching the object database. The declared submodule
            // is never checked out, so it's filtered out.
            let git = Git::load(sandbox.path(), "master", &["origin".into()]).unwrap();

            assert!(git.submodules.is_empty());
        }

        #[tokio::test]
        async fn returns_correct_values() {
            let (sandbox, git) = create_root_sandbox(false);

            assert_eq!(git.get_local_branch().await.unwrap().as_str(), "master");
            assert_eq!(
                git.get_local_branch_revision().await.unwrap().as_str(),
                "89df0bd49ccdf58d166ba27944baaa42b494516e"
            );
            assert_eq!(git.get_default_branch().await.unwrap().as_str(), "master");
            assert_eq!(
                git.get_default_branch_revision().await.unwrap().as_str(),
                "89df0bd49ccdf58d166ba27944baaa42b494516e"
            );
            assert_eq!(
                git.get_repository_slug().await.unwrap().as_str(),
                "moonrepo/git-test"
            );
            assert_eq!(git.get_repository_root().unwrap(), sandbox.path());
            assert_eq!(git.get_working_root().unwrap(), sandbox.path());
            assert!(!git.is_worktree());

            // Change branches
            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "feature"]);
            });

            assert_eq!(git.get_local_branch().await.unwrap().as_str(), "feature");
        }

        #[tokio::test]
        async fn returns_correct_values_when_bare() {
            let (sandbox, git) = create_root_sandbox(true);

            assert_eq!(git.get_repository_root().unwrap(), sandbox.path());
            assert_eq!(git.get_working_root().unwrap(), sandbox.path());
            assert!(!git.is_worktree());
        }

        #[tokio::test]
        async fn get_file_tree_treats_the_directory_as_a_literal_path() {
            let sandbox = create_empty_sandbox();
            sandbox.create_file("-assets[local]/visible.json", "{}");
            sandbox.create_file("-assetsl/other.json", "{}");
            sandbox.enable_git();

            let git = Git::load(sandbox.path(), "master", &["origin".into()]).unwrap();
            let files = git
                .get_file_tree(RelativePath::new("-assets[local]"))
                .await
                .unwrap();
            assert_eq!(
                files,
                [RelativePathBuf::from("-assets[local]/visible.json")]
            );
        }

        #[tokio::test]
        async fn get_file_tree_includes_submodules_below_a_nested_workspace() {
            let member = create_empty_sandbox();
            member.create_file("visible.json", "{}");
            member.create_file(".gitignore", "ignored.json\n");
            member.enable_git();

            let sandbox = create_empty_sandbox();
            sandbox.create_file("workspace/root.txt", "");
            sandbox.enable_git();
            sandbox.run_git(|cmd| {
                cmd.args(["-c", "protocol.file.allow=always", "submodule", "add"])
                    .arg(member.path())
                    .arg("workspace/vendor/member");
            });
            sandbox.create_file("workspace/vendor/member/ignored.json", "{}");

            let git = Git::load(
                sandbox.path().join("workspace"),
                "master",
                &["origin".into()],
            )
            .unwrap();

            for scope in [".", "vendor"] {
                let list = git.get_file_tree(RelativePath::new(scope)).await.unwrap();
                assert!(list.contains(&RelativePathBuf::from("vendor/member/visible.json")));
                assert!(!list.contains(&RelativePathBuf::from("vendor/member")));
                assert!(!list.contains(&RelativePathBuf::from("vendor/member/ignored.json")));
            }
        }

        #[tokio::test]
        async fn get_file_tree() {
            let (_sandbox, git) = create_root_sandbox(false);

            // Returns all
            let list = git.get_file_tree(RelativePath::new(".")).await.unwrap();

            assert_eq!(list.len(), 37);
            assert!(list.contains(&RelativePathBuf::from("projects/a/moon.yml"))); // In root
            assert!(list.contains(&RelativePathBuf::from(
                "submodules/mono/packages/c/moon.yml"
            ))); // In submodule

            // Returns from root dir
            let list = git
                .get_file_tree(RelativePath::new("projects/a"))
                .await
                .unwrap();

            assert_eq!(list.len(), 3);
            assert!(list.contains(&RelativePathBuf::from("projects/a/moon.yml")));

            // Returns from submodule dir
            let list = git
                .get_file_tree(RelativePath::new("submodules/mono/packages/c"))
                .await
                .unwrap();

            assert_eq!(list.len(), 3);
            assert!(list.contains(&RelativePathBuf::from(
                "submodules/mono/packages/c/src/index.cjs"
            )));
        }

        #[tokio::test]
        async fn get_changed_files() {
            let (sandbox, git) = create_root_sandbox(false);

            // Returns nothing
            let files = git.get_changed_files().await.unwrap();

            assert_eq!(files, ChangedFiles::default());

            // Returns all
            sandbox.create_file("root.txt", "");
            sandbox.create_file("submodules/mono/packages/a/sub.txt", "");

            let git = Git::load(sandbox.path(), "master", &["origin".into()]).unwrap();
            let files = git.get_changed_files().await.unwrap();

            assert_eq!(
                files,
                ChangedFiles {
                    files: create_changed_map(
                        [ChangedStatus::Untracked],
                        ["root.txt", "submodules/mono/packages/a/sub.txt"]
                    )
                }
            );
        }
    }

    mod worktree {
        use super::*;

        #[test]
        fn loads_trees() {
            let (sandbox, git) = create_worktree_sandbox(false);

            assert_eq!(
                git.repository_root,
                soft_canonicalize(sandbox.path()).unwrap()
            );
            assert_eq!(git.workspace_root, sandbox.path().join("trees/one"));
            assert_eq!(
                git.worktree.git_dir,
                soft_canonicalize(sandbox.path().join(".git/worktrees/one")).unwrap()
            );
            assert_eq!(git.worktree.work_dir, sandbox.path().join("trees/one"));
            assert_eq!(git.worktree.path.as_str(), "");
            assert_eq!(git.worktree.type_of, GitTreeType::Worktree);
            assert_eq!(
                git.submodules,
                vec![
                    Arc::new(GitTree {
                        git_dir: soft_canonicalize(
                            sandbox
                                .path()
                                .join(".git/worktrees/one/modules/submodules/mono")
                        )
                        .unwrap(),
                        path: "submodules/mono".into(),
                        type_of: GitTreeType::Submodule,
                        work_dir: sandbox.path().join("trees/one/submodules/mono"),
                        ..Default::default()
                    }),
                    Arc::new(GitTree {
                        git_dir: soft_canonicalize(
                            sandbox
                                .path()
                                .join(".git/worktrees/one/modules/submodules/poly")
                        )
                        .unwrap(),
                        path: "submodules/poly".into(),
                        type_of: GitTreeType::Submodule,
                        work_dir: sandbox.path().join("trees/one/submodules/poly"),
                        ..Default::default()
                    })
                ]
            )
        }

        #[test]
        fn loads_trees_when_bare() {
            let (sandbox, git) = create_worktree_sandbox(true);

            assert_eq!(
                git.repository_root,
                soft_canonicalize(sandbox.path()).unwrap()
            );
            assert_eq!(git.workspace_root, sandbox.path().join("trees/one"));
            assert_eq!(
                git.worktree.git_dir,
                soft_canonicalize(sandbox.path().join("worktrees/one")).unwrap()
            );
            assert_eq!(git.worktree.work_dir, sandbox.path().join("trees/one"));
            assert_eq!(git.worktree.path.as_str(), "");
            // gix 0.86+ detects worktrees of natively bare repositories
            // (git_dir != common_dir), which older versions reported as root
            assert_eq!(git.worktree.type_of, GitTreeType::Worktree);
            assert_eq!(
                git.submodules,
                vec![
                    Arc::new(GitTree {
                        git_dir: soft_canonicalize(
                            sandbox.path().join("worktrees/one/modules/submodules/mono")
                        )
                        .unwrap(),
                        path: "submodules/mono".into(),
                        type_of: GitTreeType::Submodule,
                        work_dir: sandbox.path().join("trees/one/submodules/mono"),
                        ..Default::default()
                    }),
                    Arc::new(GitTree {
                        git_dir: soft_canonicalize(
                            sandbox.path().join("worktrees/one/modules/submodules/poly")
                        )
                        .unwrap(),
                        path: "submodules/poly".into(),
                        type_of: GitTreeType::Submodule,
                        work_dir: sandbox.path().join("trees/one/submodules/poly"),
                        ..Default::default()
                    })
                ]
            )
        }

        #[tokio::test]
        async fn returns_correct_values() {
            let (sandbox, git) = create_worktree_sandbox(false);

            assert_eq!(git.get_local_branch().await.unwrap().as_str(), "one");
            assert_eq!(
                git.get_local_branch_revision().await.unwrap().as_str(),
                "89df0bd49ccdf58d166ba27944baaa42b494516e"
            );
            assert_eq!(git.get_default_branch().await.unwrap().as_str(), "master");
            assert_eq!(
                git.get_default_branch_revision().await.unwrap().as_str(),
                "89df0bd49ccdf58d166ba27944baaa42b494516e"
            );
            assert_eq!(
                git.get_repository_slug().await.unwrap().as_str(),
                "moonrepo/git-test"
            );
            assert_eq!(
                git.get_repository_root().unwrap(),
                soft_canonicalize(sandbox.path()).unwrap()
            );
            assert_eq!(
                git.get_working_root().unwrap(),
                sandbox.path().join("trees/one")
            );
            assert!(git.is_worktree());

            // Change branches
            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "feature"])
                    .current_dir(sandbox.path().join("trees/one"));
            });

            assert_eq!(git.get_local_branch().await.unwrap().as_str(), "feature");
        }

        #[tokio::test]
        async fn get_file_tree() {
            let (_sandbox, git) = create_worktree_sandbox(false);

            // Returns all
            let list = git.get_file_tree(RelativePath::new(".")).await.unwrap();

            assert_eq!(list.len(), 37);
            assert!(list.contains(&RelativePathBuf::from("projects/a/moon.yml"))); // In root
            assert!(list.contains(&RelativePathBuf::from(
                "submodules/mono/packages/c/moon.yml"
            ))); // In submodule

            // Returns from root dir
            let list = git
                .get_file_tree(RelativePath::new("projects/a"))
                .await
                .unwrap();

            assert_eq!(list.len(), 3);
            assert!(list.contains(&RelativePathBuf::from("projects/a/moon.yml")));

            // Returns from submodule dir
            let list = git
                .get_file_tree(RelativePath::new("submodules/mono/packages/c"))
                .await
                .unwrap();

            assert_eq!(list.len(), 3);
            assert!(list.contains(&RelativePathBuf::from(
                "submodules/mono/packages/c/src/index.cjs"
            )));
        }

        #[tokio::test]
        async fn get_changed_files() {
            let (sandbox, git) = create_worktree_sandbox(false);

            // Returns nothing
            let files = git.get_changed_files().await.unwrap();

            assert_eq!(files, ChangedFiles::default());

            // Returns all
            sandbox.create_file("root.txt", "");
            sandbox.create_file("trees/one/tree.txt", "");
            sandbox.create_file("trees/one/submodules/mono/packages/a/sub.txt", "");

            let git = Git::load(
                sandbox.path().join("trees/one"),
                "master",
                &["origin".into()],
            )
            .unwrap();
            let files = git.get_changed_files().await.unwrap();

            assert_eq!(
                files,
                ChangedFiles {
                    files: create_changed_map(
                        [ChangedStatus::Untracked],
                        ["tree.txt", "submodules/mono/packages/a/sub.txt"]
                    )
                }
            );
        }
    }

    mod submodules {
        use super::*;

        #[tokio::test]
        async fn doesnt_error_if_submodules_arent_checked_out() {
            let sandbox = create_empty_sandbox();

            sandbox.run_git(|cmd| {
                cmd.args([
                    "clone",
                    "https://github.com/moonrepo/git-test.git",
                    ".",
                    // No recurse submodules
                ]);
            });

            let git = Git::load(sandbox.path(), "master", &["origin".into()]).unwrap();

            assert!(git.submodules.is_empty());

            // Spawning git in a missing submodule dir would fail with ENOENT,
            // so verify a command that fans out across all trees still works.
            git.get_changed_files().await.unwrap();
        }

        #[tokio::test]
        async fn changed_files_with_inherited_relative_git_index_file() {
            use moon_env_var::GlobalEnvBag;

            // Submodules are checked out, so each submodule's `.git` is a file
            // (a gitdir pointer), not a directory.
            let (_sandbox, git) = create_root_sandbox(false);

            // In a hook, git sets a relative GIT_INDEX_FILE. A status run in a
            // submodule (where `.git` is a file) resolves `.git/index` to
            // `<submodule>/.git/index` and fails unless the inherited value is
            // stripped.
            let bag = GlobalEnvBag::instance();
            bag.set("GIT_INDEX_FILE", ".git/index");

            let result = git.get_changed_files().await;

            bag.remove("GIT_INDEX_FILE");

            result.unwrap();
        }
    }

    mod root_detection {
        use super::*;

        #[tokio::test]
        async fn same_dir() {
            let (sandbox, git) = create_git_sandbox("vcs");

            assert_eq!(git.worktree.git_dir, sandbox.path().join(".git"));
            assert_eq!(git.worktree.work_dir, sandbox.path());
            assert_eq!(git.workspace_root, sandbox.path());
            assert_eq!(git.repository_root, sandbox.path());
        }

        #[tokio::test]
        async fn same_dir_if_no_git_dir() {
            let sandbox = create_sandbox("vcs");

            let git = Git::load(sandbox.path(), "master", &["origin".into()]).unwrap();

            assert_eq!(git.worktree.git_dir, sandbox.path().join(".git"));
            assert_eq!(git.worktree.work_dir, sandbox.path());
            assert_eq!(git.workspace_root, sandbox.path());
            assert_eq!(git.repository_root, sandbox.path());
        }

        #[tokio::test]
        async fn errors_if_found_repository_fails_to_open() {
            let sandbox = create_sandbox("vcs");
            sandbox.enable_git();

            // An empty `core.worktree` fails with a "not found" classification,
            // which must not be mistaken for a missing repository
            sandbox.run_git(|cmd| {
                cmd.args(["config", "core.worktree", ""]);
            });

            let error = Git::load(sandbox.path(), "master", &["origin".into()])
                .err()
                .unwrap();

            assert_eq!(error.to_string(), "Failed to load Git repository.");
        }

        #[tokio::test]
        async fn different_dirs() {
            let sandbox = create_sandbox("vcs");
            sandbox.create_file("nested/moon/file", "");
            sandbox.enable_git();

            let git = Git::load(
                sandbox.path().join("nested/moon"),
                "master",
                &["origin".into()],
            )
            .unwrap();

            assert_eq!(git.worktree.git_dir, sandbox.path().join(".git"));
            assert_eq!(git.worktree.work_dir, sandbox.path());
            assert_eq!(git.workspace_root, sandbox.path().join("nested/moon"));
            assert_eq!(git.repository_root, sandbox.path());
        }
    }

    // https://github.com/moonrepo/moon/issues/2791
    mod refs_and_remotes {
        use super::*;

        fn run_git(sandbox: &Sandbox, args: &[&str]) {
            sandbox.run_git(|cmd| {
                cmd.args(args);
            });
        }

        fn git_output(sandbox: &Sandbox, args: &[&str]) -> String {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(sandbox.path())
                .output()
                .unwrap();

            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        }

        #[tokio::test]
        async fn follows_head_after_loading() {
            let (sandbox, git) = create_git_sandbox("vcs");
            let first = git_output(&sandbox, &["rev-parse", "HEAD"]);

            assert_eq!(git.get_local_branch().await.unwrap(), "master");
            assert_eq!(git.get_local_branch_revision().await.unwrap(), first);

            run_git(&sandbox, &["checkout", "-b", "feat/nested/name"]);
            run_git(&sandbox, &["commit", "--allow-empty", "-m", "Second"]);
            run_git(&sandbox, &["pack-refs", "--all"]);

            let second = git_output(&sandbox, &["rev-parse", "HEAD"]);

            assert_ne!(first, second);
            assert_eq!(git.get_local_branch().await.unwrap(), "feat/nested/name");
            assert_eq!(git.get_local_branch_revision().await.unwrap(), second);

            run_git(&sandbox, &["checkout", "--detach", &first]);

            assert_eq!(git.get_local_branch().await.unwrap(), "");
            assert_eq!(git.get_local_branch_revision().await.unwrap(), first);
        }

        #[tokio::test]
        async fn detects_shallow_checkouts() {
            let (origin, git) = create_git_sandbox("vcs");

            assert!(!git.is_shallow_checkout().await.unwrap());

            run_git(&origin, &["commit", "--allow-empty", "-m", "Second"]);

            let sandbox = create_empty_sandbox();
            let url = format!("file://{}", origin.path().display());

            run_git(&sandbox, &["clone", "--depth", "1", &url, "."]);

            let git = Git::load(sandbox.path(), "master", &["origin".into()]).unwrap();

            assert!(git.is_shallow_checkout().await.unwrap());
        }

        #[tokio::test]
        async fn returns_slug_of_first_remote_that_exists() {
            let sandbox = create_sandbox("vcs");
            sandbox.enable_git();

            let load = || {
                Git::load(
                    sandbox.path(),
                    "master",
                    &["origin".into(), "upstream".into()],
                )
                .unwrap()
            };

            assert!(load().get_repository_slug().await.is_err());

            run_git(
                &sandbox,
                &["config", "url.https://github.com/.insteadOf", "gh:"],
            );
            run_git(&sandbox, &["remote", "add", "upstream", "gh:up/stream.git"]);

            assert_eq!(
                load().get_repository_slug().await.unwrap(),
                "up/stream".to_owned()
            );

            run_git(
                &sandbox,
                &[
                    "remote",
                    "add",
                    "origin",
                    "git@github.com:moonrepo/moon.git",
                ],
            );

            assert_eq!(
                load().get_repository_slug().await.unwrap(),
                "moonrepo/moon".to_owned()
            );

            // Not a slug, so the URL is used as-is
            run_git(
                &sandbox,
                &["remote", "set-url", "origin", "/local/repo.git"],
            );

            assert_eq!(
                load().get_repository_slug().await.unwrap(),
                "/local/repo.git".to_owned()
            );
        }
    }

    mod no_commits {
        use super::*;

        fn create_no_commits_sandbox() -> (Sandbox, Git) {
            let sandbox = create_sandbox("vcs");

            sandbox.run_git(|cmd| {
                cmd.args(["init", "--initial-branch", "master"]);
            });

            let git = Git::load(sandbox.path(), "master", &["origin".into()]).unwrap();

            (sandbox, git)
        }

        #[tokio::test]
        async fn returns_branch_and_empty_revision() {
            let (_sandbox, git) = create_no_commits_sandbox();

            assert!(git.is_enabled());
            assert_eq!(git.get_local_branch().await.unwrap(), "master");
            assert_eq!(git.get_local_branch_revision().await.unwrap(), "");
        }

        #[tokio::test]
        async fn returns_untracked_changed_files() {
            let (_sandbox, git) = create_no_commits_sandbox();

            let changed_files = git.get_changed_files().await.unwrap();

            assert_eq!(
                changed_files
                    .files
                    .get(&WorkspaceRelativePathBuf::from("foo/file1.txt")),
                Some(&vec![ChangedStatus::Untracked])
            );
        }

        #[tokio::test]
        async fn returns_no_changes_against_previous_revision() {
            let (_sandbox, git) = create_no_commits_sandbox();

            assert_eq!(
                git.get_changed_files_against_previous_revision("master")
                    .await
                    .unwrap(),
                ChangedFiles::default()
            );
        }

        #[tokio::test]
        async fn returns_no_changes_between_revisions() {
            let (_sandbox, git) = create_no_commits_sandbox();

            assert_eq!(
                git.get_changed_files_between_revisions("master", "")
                    .await
                    .unwrap(),
                ChangedFiles::default()
            );

            assert_eq!(
                git.get_changed_files_between_revisions("master", "HEAD")
                    .await
                    .unwrap(),
                ChangedFiles::default()
            );
        }

        #[tokio::test]
        async fn errors_between_revisions_for_an_explicit_head() {
            let (_sandbox, git) = create_no_commits_sandbox();

            assert!(
                git.get_changed_files_between_revisions("master", "feature")
                    .await
                    .is_err()
            );
        }

        #[tokio::test]
        async fn errors_for_revision_if_not_a_repository() {
            let sandbox = create_sandbox("vcs");

            let git = Git::load(sandbox.path(), "master", &["origin".into()]).unwrap();

            assert!(git.get_local_branch_revision().await.is_err());
        }
    }

    mod file_tree {
        use super::*;

        #[tokio::test]
        async fn candidates_include_deleted_entries_but_the_file_tree_does_not() {
            let (sandbox, git) = create_git_sandbox("vcs");
            fs::remove_file(sandbox.path().join("foo/file1.txt")).unwrap();
            sandbox.create_file("foo/file2.txt", "changed");
            let dir = RelativePath::new("foo");

            let candidates = git.get_file_tree_candidates(dir).await.unwrap();
            assert_eq!(
                &*candidates,
                &[
                    RelativePathBuf::from("foo/file1.txt"),
                    RelativePathBuf::from("foo/file2.txt"),
                    RelativePathBuf::from("foo/file3.txt"),
                ]
            );
            assert_eq!(git.get_file_tree(dir).await.unwrap(), &candidates[1..]);
        }

        #[tokio::test]
        async fn includes_files_created_after_a_previous_listing() {
            let (sandbox, git) = create_git_sandbox("vcs");
            let dir = RelativePath::new("foo");
            let (first, second) = tokio::try_join!(
                git.get_file_tree_candidates(dir),
                git.get_file_tree_candidates(dir),
            )
            .unwrap();
            assert_eq!(first, second);

            // A task may create a file that a dependent task hashes
            sandbox.create_file("foo/new.txt", "");
            let next = git.get_file_tree_candidates(dir).await.unwrap();
            assert!(next.contains(&RelativePathBuf::from("foo/new.txt")));
        }

        #[tokio::test]
        async fn excludes_files_in_ignored_directories() {
            let (sandbox, git) = create_git_sandbox("vcs");
            sandbox.create_file(".gitignore", "dist/\n*.log\n!keep.log\n");
            sandbox.create_file("foo/dist/out.js", "");
            sandbox.create_file("foo/dist/keep.log", "");
            sandbox.create_file("foo/debug.log", "");
            sandbox.create_file("foo/keep.log", "");

            let tree = git.get_file_tree(RelativePath::new("foo")).await.unwrap();

            assert_eq!(
                tree,
                vec![
                    WorkspaceRelativePathBuf::from("foo/keep.log"),
                    WorkspaceRelativePathBuf::from("foo/file1.txt"),
                    WorkspaceRelativePathBuf::from("foo/file2.txt"),
                    WorkspaceRelativePathBuf::from("foo/file3.txt"),
                ]
            );

            // Unless the directory is requested explicitly
            assert!(
                git.get_file_tree(RelativePath::new("foo/dist"))
                    .await
                    .unwrap()
                    .is_empty()
            );
        }

        #[tokio::test]
        async fn lists_a_missing_directory_as_empty() {
            let (_sandbox, git) = create_git_sandbox("vcs");

            assert!(
                git.get_file_tree_candidates(RelativePath::new("missing/dir"))
                    .await
                    .unwrap()
                    .is_empty()
            );
        }

        #[tokio::test]
        async fn lists_a_file_once_when_it_has_conflicts() {
            let (sandbox, git) = create_git_sandbox("vcs");

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-q", "-b", "left"]);
            });
            sandbox.create_file("foo/file1.txt", "left");
            sandbox.run_git(|cmd| {
                cmd.args(["commit", "-q", "-am", "left"]);
            });
            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-q", "-b", "right", "HEAD~1"]);
            });
            sandbox.create_file("foo/file1.txt", "right");
            sandbox.run_git(|cmd| {
                cmd.args(["commit", "-q", "-am", "right"]);
            });
            // Fails because of the conflict
            std::process::Command::new("git")
                .args(["-c", "rerere.enabled=false", "merge", "left"])
                .current_dir(sandbox.path())
                .output()
                .unwrap();

            let tree = git.get_file_tree(RelativePath::new("foo")).await.unwrap();

            assert_eq!(
                tree,
                vec![
                    WorkspaceRelativePathBuf::from("foo/file1.txt"),
                    WorkspaceRelativePathBuf::from("foo/file2.txt"),
                    WorkspaceRelativePathBuf::from("foo/file3.txt"),
                ]
            );
        }

        #[tokio::test]
        async fn returns_from_dir() {
            let (_sandbox, git) = create_git_sandbox_with_ignored("vcs");

            let tree = git.get_file_tree(RelativePath::new("foo")).await.unwrap();

            assert_eq!(
                tree,
                vec![
                    WorkspaceRelativePathBuf::from("foo/file1.txt"),
                    WorkspaceRelativePathBuf::from("foo/file2.txt"),
                    WorkspaceRelativePathBuf::from("foo/file3.txt"),
                ]
            );
        }

        #[tokio::test]
        async fn returns_from_deeply_nested_dir() {
            let (_sandbox, git) = create_git_sandbox_with_ignored("vcs");

            let tree = git
                .get_file_tree(RelativePath::new("bar/sub/dir"))
                .await
                .unwrap();

            assert_eq!(
                tree,
                vec![WorkspaceRelativePathBuf::from("bar/sub/dir/file4.txt")]
            );
        }

        #[tokio::test]
        async fn includes_files_with_special_characters() {
            let (sandbox, git) = create_git_sandbox_with_ignored("vcs");

            sandbox.create_file("baz/spä ce.txt", "");

            let tree = git.get_file_tree(RelativePath::new("baz")).await.unwrap();

            assert!(tree.contains(&WorkspaceRelativePathBuf::from("baz/spä ce.txt")));
        }

        #[tokio::test]
        async fn includes_untracked() {
            let (sandbox, git) = create_git_sandbox_with_ignored("vcs");

            sandbox.create_file("baz/extra.txt", "");

            let tree = git.get_file_tree(RelativePath::new("baz")).await.unwrap();

            assert_eq!(
                tree,
                vec![
                    WorkspaceRelativePathBuf::from("baz/extra.txt"),
                    WorkspaceRelativePathBuf::from("baz/dir/file6.txt"),
                    WorkspaceRelativePathBuf::from("baz/file5.txt"),
                ]
            );
        }

        #[tokio::test]
        async fn removes_nested_workspace_prefix() {
            let (_sandbox, git) = create_nested_git_sandbox();

            assert_eq!(
                git.get_file_tree(RelativePath::new(".")).await.unwrap(),
                vec![WorkspaceRelativePathBuf::from("file.js")]
            );
        }
    }

    mod changed_files {
        use super::*;

        #[tokio::test]
        async fn returns_defaults_when_nothing() {
            let (_sandbox, git) = create_git_sandbox("changed");

            assert_eq!(
                git.get_changed_files().await.unwrap(),
                ChangedFiles::default()
            );
        }

        #[tokio::test]
        async fn handles_untracked() {
            let (sandbox, git) = create_git_sandbox("changed");

            sandbox.create_file("added.txt", "");

            assert_eq!(
                git.get_changed_files().await.unwrap(),
                ChangedFiles {
                    files: create_changed_map([ChangedStatus::Untracked], ["added.txt"]),
                }
            );
        }

        #[tokio::test]
        async fn handles_added() {
            let (sandbox, git) = create_git_sandbox("changed");

            sandbox.create_file("added.txt", "");

            sandbox.run_git(|cmd| {
                cmd.args(["add", "added.txt"]);
            });

            assert_eq!(
                git.get_changed_files().await.unwrap(),
                ChangedFiles {
                    files: create_changed_map(
                        [ChangedStatus::Added, ChangedStatus::Staged],
                        ["added.txt"]
                    ),
                }
            );
        }

        #[tokio::test]
        async fn handles_deleted() {
            let (sandbox, git) = create_git_sandbox("changed");

            fs::remove_file(sandbox.path().join("delete-me.txt")).unwrap();

            assert_eq!(
                git.get_changed_files().await.unwrap(),
                ChangedFiles {
                    files: create_changed_map(
                        [ChangedStatus::Deleted, ChangedStatus::Unstaged],
                        ["delete-me.txt"]
                    ),
                }
            );
        }

        #[tokio::test]
        async fn handles_modified() {
            let (sandbox, git) = create_git_sandbox("changed");

            sandbox.create_file("existing.txt", "modified");

            assert_eq!(
                git.get_changed_files().await.unwrap(),
                ChangedFiles {
                    files: create_changed_map(
                        [ChangedStatus::Modified, ChangedStatus::Unstaged],
                        ["existing.txt"]
                    ),
                }
            );
        }

        #[tokio::test]
        async fn handles_renamed() {
            let (sandbox, git) = create_git_sandbox("changed");

            fs::rename(
                sandbox.path().join("rename-me.txt"),
                sandbox.path().join("renamed.txt"),
            )
            .unwrap();

            assert_eq!(git.get_changed_files().await.unwrap(), {
                let mut map = ChangedFiles {
                    files: create_changed_map(
                        [ChangedStatus::Deleted, ChangedStatus::Unstaged],
                        ["rename-me.txt"],
                    ),
                };
                map.files
                    .insert("renamed.txt".into(), vec![ChangedStatus::Untracked]);
                map
            });
        }

        #[tokio::test]
        async fn handles_staged_renamed() {
            let (sandbox, git) = create_git_sandbox("changed");

            sandbox.run_git(|cmd| {
                cmd.args(["mv", "rename-me.txt", "renamed.txt"]);
            });

            assert_eq!(git.get_changed_files().await.unwrap(), {
                let mut map = ChangedFiles {
                    files: create_changed_map(
                        [ChangedStatus::Modified, ChangedStatus::Staged],
                        ["renamed.txt"],
                    ),
                };
                map.files.insert(
                    "rename-me.txt".into(),
                    vec![ChangedStatus::Deleted, ChangedStatus::Staged],
                );
                map
            });
        }

        #[tokio::test]
        async fn removes_nested_workspace_prefix() {
            let (sandbox, git) = create_nested_git_sandbox();

            sandbox.create_file("frontend/file.js", "modified");

            assert_eq!(
                git.get_changed_files().await.unwrap(),
                ChangedFiles {
                    files: create_changed_map(
                        [ChangedStatus::Modified, ChangedStatus::Unstaged],
                        ["file.js"]
                    ),
                }
            );
        }
    }

    mod changed_files_via_diff {
        use super::*;

        #[tokio::test]
        async fn returns_defaults_when_nothing() {
            let (sandbox, git) = create_git_sandbox("changed");

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "current"]);
            });

            assert_eq!(
                git.get_changed_files_between_revisions("master", "")
                    .await
                    .unwrap(),
                ChangedFiles::default()
            );
        }

        #[tokio::test]
        async fn handles_untracked() {
            let (sandbox, git) = create_git_sandbox("changed");

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "current"]);
            });

            sandbox.create_file("added.txt", "");

            assert_eq!(
                git.get_changed_files_between_revisions("master", "")
                    .await
                    .unwrap(),
                // Untracked isn't captured between branches
                ChangedFiles::default()
            );
        }

        #[tokio::test]
        async fn handles_added() {
            let (sandbox, git) = create_git_sandbox("changed");

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "current"]);
            });

            sandbox.create_file("added.txt", "");

            sandbox.run_git(|cmd| {
                cmd.args(["add", "added.txt"]);
            });

            assert_eq!(
                git.get_changed_files_between_revisions("master", "")
                    .await
                    .unwrap(),
                ChangedFiles {
                    files: create_changed_map(
                        [ChangedStatus::Added, ChangedStatus::Staged],
                        ["added.txt"]
                    ),
                }
            );
        }

        #[tokio::test]
        async fn handles_deleted() {
            let (sandbox, git) = create_git_sandbox("changed");

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "current"]);
            });

            fs::remove_file(sandbox.path().join("delete-me.txt")).unwrap();

            assert_eq!(
                git.get_changed_files_between_revisions("master", "")
                    .await
                    .unwrap(),
                ChangedFiles {
                    files: create_changed_map(
                        [ChangedStatus::Deleted, ChangedStatus::Staged],
                        ["delete-me.txt"]
                    ),
                }
            );
        }

        #[tokio::test]
        async fn handles_modified() {
            let (sandbox, git) = create_git_sandbox("changed");

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "current"]);
            });

            sandbox.create_file("existing.txt", "modified");

            assert_eq!(
                git.get_changed_files_between_revisions("master", "")
                    .await
                    .unwrap(),
                ChangedFiles {
                    files: create_changed_map(
                        [ChangedStatus::Modified, ChangedStatus::Staged],
                        ["existing.txt"]
                    ),
                }
            );
        }

        #[tokio::test]
        async fn handles_renamed() {
            let (sandbox, git) = create_git_sandbox("changed");

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "current"]);
            });

            fs::rename(
                sandbox.path().join("rename-me.txt"),
                sandbox.path().join("renamed.txt"),
            )
            .unwrap();

            assert_eq!(
                git.get_changed_files_between_revisions("master", "")
                    .await
                    .unwrap(),
                ChangedFiles {
                    files: create_changed_map(
                        [ChangedStatus::Deleted, ChangedStatus::Staged],
                        ["rename-me.txt"]
                    ),
                }
            );
        }

        #[tokio::test]
        async fn respects_an_explicit_head_revision() {
            let (sandbox, git) = create_git_sandbox("changed");

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "feature"]);
            });

            sandbox.create_file("existing.txt", "modified");

            sandbox.run_git(|cmd| {
                cmd.args(["add", "existing.txt"]);
            });

            sandbox.run_git(|cmd| {
                cmd.args(["commit", "-m", "Modify"]);
            });

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "master"]);
            });

            // The working tree (master) is clean, so the
            // changes must come from the head revision
            assert_eq!(
                git.get_changed_files_between_revisions("master", "feature")
                    .await
                    .unwrap(),
                ChangedFiles {
                    files: create_changed_map(
                        [ChangedStatus::Modified, ChangedStatus::Staged],
                        ["existing.txt"]
                    ),
                }
            );
        }

        fn create_feature_branch_and_checkout_master(sandbox: &Sandbox) {
            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "feature"]);
            });

            sandbox.create_file("existing.txt", "modified");

            sandbox.run_git(|cmd| {
                cmd.args(["commit", "-am", "Modify"]);
            });

            // Like switching from a feature branch back to its target,
            // where the head (master) is behind the base (feature)
            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "master"]);
            });
        }

        #[tokio::test]
        async fn diffs_directly_when_the_head_is_behind_the_base() {
            let (sandbox, git) = create_git_sandbox("changed");

            create_feature_branch_and_checkout_master(&sandbox);

            // The merge base is master itself, so diffing from it
            // would find no changes
            assert_eq!(
                git.get_changed_files_between_revisions("feature", "master")
                    .await
                    .unwrap(),
                ChangedFiles {
                    files: create_changed_map(
                        [ChangedStatus::Modified, ChangedStatus::Staged],
                        ["existing.txt"]
                    ),
                }
            );
        }

        #[tokio::test]
        async fn diffs_directly_against_a_remote_base_when_the_head_is_behind_it() {
            let (sandbox, git) = create_git_sandbox("changed");

            create_feature_branch_and_checkout_master(&sandbox);

            // Only keep the base as a remote-tracking ref
            sandbox.run_git(|cmd| {
                cmd.args(["update-ref", "refs/remotes/origin/feature", "feature"]);
            });

            sandbox.run_git(|cmd| {
                cmd.args(["branch", "-D", "feature"]);
            });

            assert_eq!(
                git.get_changed_files_between_revisions("feature", "master")
                    .await
                    .unwrap(),
                ChangedFiles {
                    files: create_changed_map(
                        [ChangedStatus::Modified, ChangedStatus::Staged],
                        ["existing.txt"]
                    ),
                }
            );
        }

        #[tokio::test]
        async fn diffs_from_the_merge_base_when_the_head_is_the_working_tree() {
            let (sandbox, git) = create_git_sandbox("changed");

            create_feature_branch_and_checkout_master(&sandbox);

            // Without an explicit head, only changes since the merge
            // base (master) are compared, and the working tree is clean
            assert_eq!(
                git.get_changed_files_between_revisions("feature", "")
                    .await
                    .unwrap(),
                ChangedFiles::default()
            );
        }

        #[tokio::test]
        async fn resolves_base_with_refs_heads_prefix_in_detached_head() {
            // Reproduces Azure DevOps pull request builds: the base is provided
            // as a fully qualified `refs/heads/<branch>` ref while the checkout
            // is a detached HEAD with no local branch, only a remote-tracking
            // ref. The prefix must be stripped so the merge base resolves via
            // the `origin/<branch>` candidate instead of erroring.
            let (sandbox, git) = create_git_sandbox("changed");

            // Simulate `master` having been fetched from a remote
            sandbox.run_git(|cmd| {
                cmd.args(["update-ref", "refs/remotes/origin/master", "master"]);
            });

            // Commit a change on a separate branch
            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "feature"]);
            });

            sandbox.create_file("existing.txt", "modified");

            sandbox.run_git(|cmd| {
                cmd.args(["commit", "-am", "Modify"]);
            });

            // Detach HEAD and drop the local branches, leaving only the
            // remote-tracking `origin/master` ref (mirrors Azure's checkout)
            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "--detach"]);
            });

            sandbox.run_git(|cmd| {
                cmd.args(["branch", "-D", "master", "feature"]);
            });

            // `refs/heads/master` no longer resolves locally, so without
            // normalization this errors instead of diffing against origin/master
            assert_eq!(
                git.get_changed_files_between_revisions("refs/heads/master", "")
                    .await
                    .unwrap(),
                ChangedFiles {
                    files: create_changed_map(
                        [ChangedStatus::Modified, ChangedStatus::Staged],
                        ["existing.txt"]
                    ),
                }
            );
        }

        #[tokio::test]
        async fn handles_root_commits_when_diffing_against_previous() {
            let (_sandbox, git) = create_git_sandbox("changed");

            // Only 1 commit exists, so a previous revision doesn't exist
            assert_eq!(
                git.get_changed_files_against_previous_revision("master")
                    .await
                    .unwrap(),
                ChangedFiles::default()
            );
        }

        #[tokio::test]
        async fn errors_on_option_like_revisions() {
            let (_sandbox, git) = create_git_sandbox("changed");

            assert!(
                git.get_changed_files_between_revisions("--output=file", "")
                    .await
                    .is_err()
            );

            assert!(
                git.get_changed_files_against_previous_revision("--output=file")
                    .await
                    .is_err()
            );
        }
    }
}

mod ignored {
    use super::*;

    fn load_git(sandbox: &Sandbox) -> Git {
        Git::load(sandbox.path(), "master", &["origin".into()]).unwrap()
    }

    #[test]
    fn is_file_ignored_checks_parent_dirs() {
        let sandbox = create_sandbox("vcs");
        sandbox.enable_git();
        sandbox.create_file(".gitignore", "dist/\n/build\n*.log\n!keep.log\n");

        let git = load_git(&sandbox);
        let root = sandbox.path();

        for file in [
            "debug.log",
            "dir/debug.log",
            "dist/a.js",
            "dir/dist/nested/a.js",
            "build/a.js",
        ] {
            assert!(git.is_file_ignored(&root.join(file)), "{file}");
        }

        for file in ["a.js", "keep.log", "dir/build/a.js", "distribution/a.js"] {
            assert!(!git.is_file_ignored(&root.join(file)), "{file}");
        }

        // Only checks the path itself
        assert!(!git.is_ignored(&root.join("dist/a.js")));
    }

    // Git doesn't support re-including a file when a parent directory is ignored
    #[test]
    fn is_file_ignored_cannot_negate_files_in_ignored_dirs() {
        let sandbox = create_sandbox("vcs");
        sandbox.enable_git();
        sandbox.create_file(
            ".gitignore",
            "dist/\n!dist/keep.js\n!dist/nested/\nbuild/*\n!build/keep.js\n!build/nested/\n",
        );

        let git = load_git(&sandbox);
        let root = sandbox.path();

        for file in ["dist/keep.js", "dist/nested/a.js", "build/a.js"] {
            assert!(git.is_file_ignored(&root.join(file)), "{file}");
        }

        // The directory itself isn't ignored, only what's in it
        for file in ["build/keep.js", "build/nested/a.js"] {
            assert!(!git.is_file_ignored(&root.join(file)), "{file}");
        }
    }

    #[test]
    fn is_file_ignored_handles_files_outside_of_the_repository() {
        let sandbox = create_sandbox("vcs");
        sandbox.enable_git();
        sandbox.create_file(".gitignore", "*.log\n");

        let git = load_git(&sandbox);

        assert!(!git.is_file_ignored(&sandbox.path().parent().unwrap().join("debug.log")));
    }

    #[test]
    fn is_file_ignored_without_an_ignore_file() {
        let sandbox = create_sandbox("vcs");
        sandbox.enable_git();

        assert!(!load_git(&sandbox).is_file_ignored(&sandbox.path().join("dist/a.js")));
    }
}
