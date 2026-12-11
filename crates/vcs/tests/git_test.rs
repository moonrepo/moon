use moon_common::path::{RelativePath, RelativePathBuf, WorkspaceRelativePathBuf};
use moon_vcs::{ChangedFiles, ChangedStatus, Vcs, git::*};
use rustc_hash::FxHashMap;
use soft_canonicalize::soft_canonicalize;
use starbase_sandbox::{Sandbox, create_empty_sandbox, create_sandbox};
use std::collections::BTreeMap;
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
        async fn get_file_hashes() {
            let (_sandbox, git) = create_root_sandbox(false);

            let map = git
                .get_file_hashes(
                    &[
                        // In root
                        WorkspaceRelativePathBuf::from("projects/a/moon.yml"),
                        // In submodule
                        WorkspaceRelativePathBuf::from("submodules/mono/packages/b/moon.yml"),
                        // In subtree
                        WorkspaceRelativePathBuf::from("subtrees/one/moon.yml"),
                    ],
                    false,
                )
                .await
                .unwrap();

            assert_eq!(
                map,
                BTreeMap::from_iter([
                    (
                        "projects/a/moon.yml".into(),
                        "40273776247e4e2e36de5c005d9ab68b1ce185c8".into()
                    ),
                    (
                        "submodules/mono/packages/b/moon.yml".into(),
                        "de782e7483e43d345f671c872d0968f5993fc276".into()
                    ),
                    (
                        "subtrees/one/moon.yml".into(),
                        "6881b3074a0c606ed2af036c4ae33d9ae3320ae7".into()
                    ),
                ])
            );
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
                                .join(".git/worktrees/one/../../modules/submodules/mono")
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
                                .join(".git/worktrees/one/../../modules/submodules/poly")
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
                        git_dir: soft_canonicalize(sandbox.path().join("modules/submodules/mono"))
                            .unwrap(),
                        path: "submodules/mono".into(),
                        type_of: GitTreeType::Submodule,
                        work_dir: sandbox.path().join("trees/one/submodules/mono"),
                        ..Default::default()
                    }),
                    Arc::new(GitTree {
                        git_dir: soft_canonicalize(sandbox.path().join("modules/submodules/poly"))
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
        async fn get_file_hashes() {
            let (_sandbox, git) = create_worktree_sandbox(false);

            let map = git
                .get_file_hashes(
                    &[
                        // In root
                        WorkspaceRelativePathBuf::from("projects/a/moon.yml"),
                        // In submodule
                        WorkspaceRelativePathBuf::from("submodules/mono/packages/b/moon.yml"),
                        // In subtree
                        WorkspaceRelativePathBuf::from("subtrees/one/moon.yml"),
                    ],
                    false,
                )
                .await
                .unwrap();

            assert_eq!(
                map,
                BTreeMap::from_iter([
                    (
                        "projects/a/moon.yml".into(),
                        "40273776247e4e2e36de5c005d9ab68b1ce185c8".into()
                    ),
                    (
                        "submodules/mono/packages/b/moon.yml".into(),
                        "de782e7483e43d345f671c872d0968f5993fc276".into()
                    ),
                    (
                        "subtrees/one/moon.yml".into(),
                        "6881b3074a0c606ed2af036c4ae33d9ae3320ae7".into()
                    ),
                ])
            );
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

    mod file_hashing {
        use super::*;

        #[tokio::test]
        async fn hashes_a_list_of_files() {
            let (_sandbox, git) = create_git_sandbox("vcs");

            assert_eq!(
                git.get_file_hashes(&["foo/file2.txt".into(), "baz/file5.txt".into()], false)
                    .await
                    .unwrap(),
                BTreeMap::from([
                    (
                        WorkspaceRelativePathBuf::from("baz/file5.txt"),
                        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".to_owned()
                    ),
                    (
                        WorkspaceRelativePathBuf::from("foo/file2.txt"),
                        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".to_owned()
                    )
                ])
            );
        }

        #[tokio::test]
        async fn ignores_files_when_hashing() {
            let (_sandbox, git) = create_git_sandbox_with_ignored("vcs");

            assert_eq!(
                git.get_file_hashes(
                    &[
                        "foo/file1.txt".into(),
                        "foo/file2.txt".into(),
                        "baz/file5.txt".into()
                    ],
                    false,
                )
                .await
                .unwrap(),
                BTreeMap::from([(
                    WorkspaceRelativePathBuf::from("baz/file5.txt"),
                    "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".to_owned()
                )])
            );
        }

        #[tokio::test]
        async fn can_allow_ignored_files_when_hashing() {
            let (_sandbox, git) = create_git_sandbox_with_ignored("vcs");

            assert_eq!(
                git.get_file_hashes(
                    &[
                        "foo/file1.txt".into(),
                        "foo/file2.txt".into(),
                        "baz/file5.txt".into()
                    ],
                    true,
                )
                .await
                .unwrap(),
                BTreeMap::from([
                    (
                        WorkspaceRelativePathBuf::from("baz/file5.txt"),
                        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".to_owned()
                    ),
                    (
                        WorkspaceRelativePathBuf::from("foo/file1.txt"),
                        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".to_owned()
                    ),
                    (
                        WorkspaceRelativePathBuf::from("foo/file2.txt"),
                        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".to_owned()
                    )
                ])
            );
        }

        #[tokio::test]
        async fn hashes_an_entire_folder() {
            let (_sandbox, git) = create_git_sandbox("vcs");

            let tree = git
                .get_file_tree(RelativePath::new("."))
                .await
                .unwrap()
                .into_iter()
                .collect::<Vec<_>>();

            let hashes = git.get_file_hashes(&tree, false).await.unwrap();

            assert_eq!(
                hashes,
                BTreeMap::from([
                    (
                        WorkspaceRelativePathBuf::from(".gitignore"),
                        "2c085d1d2fb7e1d865a5c1161f0fbbcb682af240".to_owned()
                    ),
                    (
                        WorkspaceRelativePathBuf::from("bar/sub/dir/file4.txt"),
                        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".to_owned()
                    ),
                    (
                        WorkspaceRelativePathBuf::from("baz/dir/file6.txt"),
                        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".to_owned()
                    ),
                    (
                        WorkspaceRelativePathBuf::from("baz/file5.txt"),
                        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".to_owned()
                    ),
                    (
                        WorkspaceRelativePathBuf::from("foo/file1.txt"),
                        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".to_owned()
                    ),
                    (
                        WorkspaceRelativePathBuf::from("foo/file2.txt"),
                        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".to_owned()
                    ),
                    (
                        WorkspaceRelativePathBuf::from("foo/file3.txt"),
                        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".to_owned()
                    ),
                ])
            );
        }

        #[tokio::test]
        async fn hashes_and_ignores_an_entire_folder() {
            let (_sandbox, git) = create_git_sandbox_with_ignored("vcs");

            let tree = git
                .get_file_tree(RelativePath::new("."))
                .await
                .unwrap()
                .into_iter()
                .collect::<Vec<_>>();

            let hashes = git.get_file_hashes(&tree, false).await.unwrap();

            assert_eq!(
                hashes,
                BTreeMap::from([
                    (
                        WorkspaceRelativePathBuf::from(".gitignore"),
                        "666918819a0845b940d6022bd47a8adf85a094aa".to_owned()
                    ),
                    (
                        WorkspaceRelativePathBuf::from("bar/sub/dir/file4.txt"),
                        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".to_owned()
                    ),
                    (
                        WorkspaceRelativePathBuf::from("baz/dir/file6.txt"),
                        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".to_owned()
                    ),
                    (
                        WorkspaceRelativePathBuf::from("baz/file5.txt"),
                        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".to_owned()
                    ),
                ])
            );
        }

        #[tokio::test]
        async fn hashes_a_massive_number_of_files() {
            let (sandbox, git) = create_git_sandbox("vcs");

            for i in 0..10000 {
                fs::write(sandbox.path().join(format!("file{i}")), i.to_string()).unwrap();
            }

            let tree = git
                .get_file_tree(RelativePath::new("."))
                .await
                .unwrap()
                .into_iter()
                .collect::<Vec<_>>();

            let hashes = git.get_file_hashes(&tree, false).await.unwrap();

            assert!(hashes.len() >= 10000);
        }

        #[tokio::test]
        async fn cannot_hash_dirs() {
            let (_sandbox, git) = create_git_sandbox("vcs");

            assert_eq!(
                git.get_file_hashes(&["foo".into()], false).await.unwrap(),
                BTreeMap::new()
            );
        }

        #[tokio::test]
        async fn removes_nested_workspace_prefix() {
            let (_sandbox, git) = create_nested_git_sandbox();

            assert_eq!(
                git.get_file_hashes(
                    &[
                        // valid
                        "file.js".into(),
                        // invalid
                        "frontend/file.js".into()
                    ],
                    false,
                )
                .await
                .unwrap(),
                BTreeMap::from([(
                    WorkspaceRelativePathBuf::from("file.js"),
                    "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".into()
                )])
            );
        }
    }

    mod file_tree {
        use super::*;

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

        #[tokio::test]
        async fn returns_changes_when_head_is_behind_base() {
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

            // The merge base is the head itself, so a merge-base diff is empty.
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
        async fn returns_changes_when_head_is_behind_base_with_refs_heads_prefix() {
            let (sandbox, git) = create_git_sandbox("changed");

            // Simulate `master` and `feature` having been fetched from a
            // remote, mirroring the detached checkout in
            // `resolves_base_with_refs_heads_prefix_in_detached_head`.
            sandbox.run_git(|cmd| {
                cmd.args(["update-ref", "refs/remotes/origin/master", "master"]);
            });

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
                cmd.args(["update-ref", "refs/remotes/origin/feature", "feature"]);
            });

            // Detach HEAD and drop the local branches, leaving only the
            // remote-tracking refs. The base is given as a fully qualified
            // ref and the head as a short name, while the head sits behind
            // the base.
            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "--detach"]);
            });

            sandbox.run_git(|cmd| {
                cmd.args(["branch", "-D", "master", "feature"]);
            });

            // Neither short name resolves here, so the merge base, the
            // direct diff, and the head must all use commits resolved
            // through the remote-tracking refs, not the bare names.
            assert_eq!(
                git.get_changed_files_between_revisions("refs/heads/feature", "master")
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
        async fn returns_only_head_changes_when_branches_have_diverged() {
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

            // Master diverges, so the merge base is the common ancestor
            // and the direct diff must not trigger here.
            sandbox.create_file("master.txt", "master");

            sandbox.run_git(|cmd| {
                cmd.args(["add", "master.txt"]);
            });

            sandbox.run_git(|cmd| {
                cmd.args(["commit", "-m", "Add master file"]);
            });

            // Only master's own change is reported.
            assert_eq!(
                git.get_changed_files_between_revisions("feature", "master")
                    .await
                    .unwrap(),
                ChangedFiles {
                    files: create_changed_map(
                        [ChangedStatus::Added, ChangedStatus::Staged],
                        ["master.txt"]
                    ),
                }
            );
        }

        #[tokio::test]
        async fn returns_base_changes_when_head_has_no_commits_of_its_own() {
            let (sandbox, git) = create_git_sandbox("changed");

            // The head branch is cut from master and gets no commits.
            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "feature"]);
            });

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "master"]);
            });

            // Master moves ahead with a lockfile change.
            sandbox.create_file("package-lock.json", "lockfile");

            sandbox.run_git(|cmd| {
                cmd.args(["add", "package-lock.json"]);
            });

            sandbox.run_git(|cmd| {
                cmd.args(["commit", "-m", "Bump lockfile"]);
            });

            // The head has no commits of its own, so the files that differ
            // are the base's changes since the branch point. The lockfile
            // exists only on the base, so the diff reads as deleted.
            assert_eq!(
                git.get_changed_files_between_revisions("master", "feature")
                    .await
                    .unwrap(),
                ChangedFiles {
                    files: create_changed_map(
                        [ChangedStatus::Deleted, ChangedStatus::Staged],
                        ["package-lock.json"]
                    ),
                }
            );
        }

        #[tokio::test]
        async fn returns_nothing_when_head_is_head() {
            let (sandbox, git) = create_git_sandbox("changed");

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "feature"]);
            });

            sandbox.create_file("existing.txt", "modified");

            sandbox.run_git(|cmd| {
                cmd.args(["commit", "-am", "Modify"]);
            });

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "master"]);
            });

            // HEAD means the working tree, so nothing changed.
            assert_eq!(
                git.get_changed_files_between_revisions("feature", "HEAD")
                    .await
                    .unwrap(),
                ChangedFiles::default()
            );
        }

        #[tokio::test]
        async fn returns_nothing_when_head_is_at_alias() {
            let (sandbox, git) = create_git_sandbox("changed");

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "feature"]);
            });

            sandbox.create_file("existing.txt", "modified");

            sandbox.run_git(|cmd| {
                cmd.args(["commit", "-am", "Modify"]);
            });

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "master"]);
            });

            // `@` is git's alias for HEAD, so it means the working tree.
            // Without the alias check the direct diff would report
            // feature's change.
            assert_eq!(
                git.get_changed_files_between_revisions("feature", "@")
                    .await
                    .unwrap(),
                ChangedFiles::default()
            );
        }

        #[tokio::test]
        async fn returns_nothing_for_an_empty_head_when_working_tree_is_clean() {
            let (sandbox, git) = create_git_sandbox("changed");

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "feature"]);
            });

            sandbox.create_file("existing.txt", "modified");

            sandbox.run_git(|cmd| {
                cmd.args(["commit", "-am", "Modify"]);
            });

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "master"]);
            });

            // An empty head means the working tree, which is clean at
            // master, so nothing changed even though feature is ahead.
            assert_eq!(
                git.get_changed_files_between_revisions("feature", "")
                    .await
                    .unwrap(),
                ChangedFiles::default()
            );
        }

        #[tokio::test]
        async fn returns_changes_when_head_is_a_direct_sha() {
            let (sandbox, git) = create_git_sandbox("changed");

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "feature"]);
            });

            sandbox.create_file("existing.txt", "modified");

            sandbox.run_git(|cmd| {
                cmd.args(["commit", "-am", "Modify"]);
            });

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "master"]);
            });

            // The SHA of master is the merge base, so the base must be
            // diffed against it directly.
            let output = std::process::Command::new("git")
                .args(["rev-parse", "master"])
                .current_dir(sandbox.path())
                .output()
                .unwrap();
            assert!(output.status.success());
            let head_sha = String::from_utf8(output.stdout).unwrap();
            let head_sha = head_sha.trim();

            assert_eq!(
                git.get_changed_files_between_revisions("feature", head_sha)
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
        async fn returns_error_when_head_does_not_resolve() {
            let (sandbox, git) = create_git_sandbox("changed");

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "feature"]);
            });

            sandbox.create_file("existing.txt", "modified");

            sandbox.run_git(|cmd| {
                cmd.args(["commit", "-am", "Modify"]);
            });

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "master"]);
            });

            // A head that resolves nowhere must error, not silently return
            // an empty diff: the merge base probe swallows the failure,
            // so the rev-parse check is what surfaces it. The error must
            // name the revision, so a bare exit code is not enough.
            let error = git
                .get_changed_files_between_revisions("feature", "does-not-exist")
                .await
                .unwrap_err();
            assert!(
                error.to_string().contains("does-not-exist"),
                "error should name the revision that failed to resolve: {error}"
            );
        }

        #[tokio::test]
        async fn returns_error_when_head_is_not_a_commit() {
            let (sandbox, git) = create_git_sandbox("changed");

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "feature"]);
            });

            sandbox.create_file("existing.txt", "modified");

            sandbox.run_git(|cmd| {
                cmd.args(["commit", "-am", "Modify"]);
            });

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "master"]);
            });

            // The tree of master is a valid revision for `git diff` but
            // not a commit, so the rev-parse check must reject it instead
            // of diffing against it. The error must name the revision.
            let output = std::process::Command::new("git")
                .args(["rev-parse", "master^{tree}"])
                .current_dir(sandbox.path())
                .output()
                .unwrap();
            assert!(output.status.success());
            let tree_sha = String::from_utf8(output.stdout).unwrap();
            let tree_sha = tree_sha.trim();

            let error = git
                .get_changed_files_between_revisions("feature", tree_sha)
                .await
                .unwrap_err();
            assert!(
                error.to_string().contains(tree_sha),
                "error should name the revision that is not a commit: {error}"
            );
        }

        #[tokio::test]
        async fn returns_changes_when_head_is_an_annotated_tag() {
            let (sandbox, git) = create_git_sandbox("changed");

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "feature"]);
            });

            sandbox.create_file("existing.txt", "modified");

            sandbox.run_git(|cmd| {
                cmd.args(["commit", "-am", "Modify"]);
            });

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "master"]);
            });

            // An annotated tag must resolve to its commit, not the tag
            // object: `rev-parse` on the tag alone returns the tag object
            // OID, which never equals the merge base.
            sandbox.run_git(|cmd| {
                cmd.args(["tag", "-a", "v1", "-m", "Release 1"]);
            });

            assert_eq!(
                git.get_changed_files_between_revisions("feature", "v1")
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
        async fn returns_changes_when_head_is_a_lightweight_tag() {
            let (sandbox, git) = create_git_sandbox("changed");

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "feature"]);
            });

            sandbox.create_file("existing.txt", "modified");

            sandbox.run_git(|cmd| {
                cmd.args(["commit", "-am", "Modify"]);
            });

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "master"]);
            });

            sandbox.run_git(|cmd| {
                cmd.args(["tag", "v1-light"]);
            });

            assert_eq!(
                git.get_changed_files_between_revisions("feature", "v1-light")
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

        // Runs a git command in `dir`, failing the test with stderr when
        // the command exits non-zero.
        fn run_git_in(dir: &std::path::Path, args: &[&str]) {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(dir)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {} failed in {}: {}",
                args.join(" "),
                dir.display(),
                String::from_utf8_lossy(&output.stderr)
            );
        }

        // Removes a temp dir on drop: the source dir lives outside the
        // sandbox, so the sandbox itself does not clean it up.
        struct TempDirGuard<'a>(&'a std::path::Path);

        impl Drop for TempDirGuard<'_> {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(self.0);
            }
        }

        // Tests in one binary share a PID, so the counter keeps the
        // submodule source dir names unique.
        static SUB_SRC_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

        #[tokio::test]
        async fn returns_submodule_changes_when_head_is_behind_base() {
            let sandbox = create_sandbox("changed");
            sandbox.enable_git();

            // Submodule source repo, kept outside the fixture working tree.
            let sub_src = std::env::temp_dir().join(format!(
                "moon-sub-{}-{}",
                std::process::id(),
                SUB_SRC_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            ));
            let _ = fs::remove_dir_all(&sub_src);
            fs::create_dir_all(&sub_src).unwrap();
            let _sub_guard = TempDirGuard(&sub_src);
            run_git_in(&sub_src, &["init", "-b", "master"]);
            run_git_in(&sub_src, &["config", "user.email", "test@test.test"]);
            run_git_in(&sub_src, &["config", "user.name", "Test"]);
            fs::write(sub_src.join("sub.txt"), "one\n").unwrap();
            run_git_in(&sub_src, &["add", "sub.txt"]);
            run_git_in(&sub_src, &["commit", "-m", "Add sub.txt"]);

            // Add it as a submodule on master and commit the pointer.
            run_git_in(
                sandbox.path(),
                &[
                    "-c",
                    "protocol.file.allow=always",
                    "submodule",
                    "add",
                    sub_src.to_str().unwrap(),
                    "submodules/sub",
                ],
            );
            sandbox.run_git(|cmd| {
                cmd.args(["commit", "-m", "Add submodule"]);
            });

            // Advance the submodule pointer on a feature branch.
            fs::write(sub_src.join("sub.txt"), "two\n").unwrap();
            run_git_in(&sub_src, &["commit", "-am", "Update sub.txt"]);
            let output = std::process::Command::new("git")
                .args(["rev-parse", "master"])
                .current_dir(&sub_src)
                .output()
                .unwrap();
            assert!(output.status.success());
            let sub_head = String::from_utf8(output.stdout).unwrap();
            let sub_head = sub_head.trim().to_owned();

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "-b", "feature"]);
            });
            // The submodule clone does not have the new commit yet, so
            // fetch it from the source repo before checking it out.
            run_git_in(&sandbox.path().join("submodules/sub"), &["fetch", "origin"]);
            run_git_in(
                &sandbox.path().join("submodules/sub"),
                &["checkout", &sub_head],
            );
            sandbox.run_git(|cmd| {
                cmd.args(["add", "submodules/sub"]);
            });
            sandbox.run_git(|cmd| {
                cmd.args(["commit", "-m", "Bump submodule"]);
            });

            sandbox.run_git(|cmd| {
                cmd.args(["checkout", "master"]);
            });

            // Git must be loaded after the submodule is added so the
            // submodule trees are enumerated.
            let git = Git::load(sandbox.path(), "master", &["origin".into()]).unwrap();

            // Without the direct diff the submodule trees match and the
            // change is missed.
            assert_eq!(
                git.get_changed_files_between_revisions("feature", "master")
                    .await
                    .unwrap(),
                ChangedFiles {
                    files: create_changed_map(
                        [ChangedStatus::Modified, ChangedStatus::Staged],
                        ["submodules/sub/sub.txt"]
                    ),
                }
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
