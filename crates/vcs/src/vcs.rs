use crate::changed_files::ChangedFiles;
use async_trait::async_trait;
use miette::IntoDiagnostic;
use moon_common::path::{WorkspaceRelativePath, WorkspaceRelativePathBuf};
use std::fmt::Debug;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use version_spec::{MatchesVersion, Requirement, Version};

#[derive(Default)]
pub struct VcsHookEnvironment {
    pub hooks_dir: PathBuf,
    pub working_dir: PathBuf,
}

#[async_trait]
pub trait Vcs: Debug {
    /// Get the local checkout branch name.
    async fn get_local_branch(&self) -> miette::Result<String>;

    /// Get the revision hash/number of the local branch's HEAD.
    async fn get_local_branch_revision(&self) -> miette::Result<String>;

    /// Get the remote checkout default name. Typically master/main on git, and trunk on svn.
    async fn get_default_branch(&self) -> miette::Result<String>;

    /// Get the revision hash/number of the default branch's HEAD.
    async fn get_default_branch_revision(&self) -> miette::Result<String>;

    /// Get a list of all files in the provided directory, recursing through all sub-directories.
    /// Directory *must* be relative from the workspace root.
    async fn get_file_tree(
        &self,
        dir: &WorkspaceRelativePath,
    ) -> miette::Result<Vec<WorkspaceRelativePathBuf>>;

    /// List candidate paths without probing the filesystem. Callers must
    /// handle deleted files and directories (such as Git submodules).
    async fn get_file_tree_candidates(
        &self,
        dir: &WorkspaceRelativePath,
    ) -> miette::Result<Arc<[WorkspaceRelativePathBuf]>>;

    /// Return an absolute path to the repository root.
    fn get_repository_root(&self) -> miette::Result<PathBuf>;

    /// Return the repository slug ("moonrepo/moon") of the current checkout.
    async fn get_repository_slug(&self) -> miette::Result<String>;

    /// Determine changed files from the local index / working tree.
    async fn get_changed_files(&self) -> miette::Result<ChangedFiles>;

    /// Determine changed files between a revision and its self (-1 revision).
    async fn get_changed_files_against_previous_revision(
        &self,
        revision: &str,
    ) -> miette::Result<ChangedFiles>;

    /// Determine changed files between 2 revisions. An empty head
    /// revision implies the current working tree.
    async fn get_changed_files_between_revisions(
        &self,
        base_revision: &str,
        revision: &str,
    ) -> miette::Result<ChangedFiles>;

    /// Get the version of the current VCS binary
    async fn get_version(&self) -> miette::Result<Version>;

    /// Return an absolute path to the working directory. This may be different
    /// than the repository root or moon workspace root (e.g., git worktrees).
    fn get_working_root(&self) -> miette::Result<PathBuf>;

    /// Return true if the provided branch matches the default branch.
    fn is_default_branch(&self, branch: &str) -> bool;

    /// Return true if the repo is currently VCS enabled.
    fn is_enabled(&self) -> bool;

    /// Return true if the provided file path has been ignored. Does not check
    /// whether the path is within an ignored directory.
    fn is_ignored(&self, file: &Path) -> bool;

    /// Return true if the provided file has been ignored, either by its own path,
    /// or because it's within an ignored directory. The path must be to a file.
    fn is_file_ignored(&self, file: &Path) -> bool;

    /// Return true if the current repository is a shallow checkout.
    async fn is_shallow_checkout(&self) -> miette::Result<bool>;

    /// Return true if the current working directory is a VCS worktree.
    fn is_worktree(&self) -> bool {
        false
    }

    /// Return true if the current binary version matches the provided requirement.
    async fn is_version_supported(&self, req: &str) -> miette::Result<bool> {
        let version = self.get_version().await?;

        Ok(Requirement::parse(req).into_diagnostic()?.matches(&version))
    }

    /// Setup the hooks environment and return an absolute path to the hooks directory, when applicable.
    async fn setup_hooks(&self) -> miette::Result<Option<VcsHookEnvironment>> {
        Ok(None)
    }

    /// Teardown the hooks environment when applicable.
    async fn teardown_hooks(&self) -> miette::Result<()> {
        Ok(())
    }
}
