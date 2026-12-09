use super::common::{clean_git_version, normalize_branch_ref, validate_revision};
use super::git_error::GitError;
use super::tree::*;
use crate::changed_files::*;
use crate::git::common::create_command;
use crate::vcs::{Vcs, VcsHookEnvironment};
use async_trait::async_trait;
use git_url_parse::types::provider::GenericProvider;
use gix::repository::Kind;
use miette::IntoDiagnostic;
use moon_common::path::{
    PathExt, RelativePathBuf, WorkspaceRelativePath, WorkspaceRelativePathBuf, clean_components,
    locate_config_dir,
};
use moon_process::{Arg, Command, find_command_on_path, output_to_trimmed_string};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::OnceCell;
use tokio::task::JoinSet;
use tracing::{debug, warn};
use version_spec::Version;

fn get_repository_root(common_dir: &Path) -> PathBuf {
    // Worktrees trail with "../.." so we need to remove them
    let dir = clean_components(common_dir);

    // We also want to repository root, not the `.git` directory,
    // so remove it and return the parent
    if dir.ends_with(".git") {
        return dir.parent().unwrap().into();
    }

    dir
}

enum GitConfigAction {
    Get(String),
    Set(String, String),
    Unset(String),
}

#[derive(Debug)]
pub struct Git {
    /// Default branch name.
    pub default_branch: String,

    /// List of remotes to use as merge candidates.
    pub remote_candidates: Vec<String>,

    /// Root of the repository that contains `.git`, any submodules,
    /// subtrees, and worktrees.
    pub repository_root: PathBuf,

    /// List of submodule trees within the repository.
    pub submodules: Vec<Arc<GitTree>>,

    /// Root of the moon workspace. This may be nested within
    /// the repository root, or worktree root.
    pub workspace_root: PathBuf,

    /// The current working tree. Either a worktree checkout,
    /// or the root of the repository itself.
    pub worktree: Arc<GitTree>,

    /// Working tree status, collected at most once. The status of the
    /// checkout cannot change while a run is in progress, and rebuilding
    /// the map is expensive when many files have changed.
    changed_files_cache: OnceCell<ChangedFiles>,
}

impl Git {
    pub fn load<R: AsRef<Path>, B: AsRef<str>>(
        workspace_root: R,
        default_branch: B,
        remote_candidates: &[String],
    ) -> miette::Result<Git> {
        debug!("Using git as a version control system (using v2 implementation)");

        let workspace_root = workspace_root.as_ref();

        debug!(
            starting_dir = ?workspace_root,
            "Attempting to find a .git directory or file"
        );

        // Find the repository root and work tree
        let mut worktree = GitTree::default();
        let mut submodules = vec![];
        let mut repository_root = workspace_root.to_path_buf();

        match gix::discover(workspace_root) {
            Ok(repo) => {
                repository_root = get_repository_root(repo.common_dir());

                worktree.work_dir = clean_components(repo.workdir().unwrap_or(repo.git_dir()));
                worktree.git_dir = clean_components(repo.git_dir());

                match repo.kind() {
                    Kind::Common => {
                        if worktree.work_dir.join("HEAD").exists() {
                            debug!(
                                git = ?worktree.work_dir,
                                "Found a bare repository (things may not work correctly)"
                            );
                        } else {
                            debug!(
                                git = ?worktree.work_dir,
                                "Found a .git directory (repository root)"
                            );
                        }
                    }
                    Kind::Submodule => {
                        debug!(
                            git = ?worktree.work_dir,
                            "Found a .git file (submodule root)"
                        );

                        worktree.type_of = GitTreeType::Submodule;
                    }
                    Kind::LinkedWorkTree => {
                        debug!(
                            git = ?worktree.work_dir,
                            "Found a .git file (worktree root)"
                        );

                        worktree.type_of = GitTreeType::Worktree;
                    }
                };

                // Only enumerate submodules when a `.gitmodules` file exists
                // in the working tree. Without one, gix falls back to resolving
                // it through the index or HEAD tree, which requires object
                // database access that fails hard in partial or reference
                // clones whose borrowed objects are unreachable.
                if worktree.work_dir.join(".gitmodules").exists()
                    && let Some(subs) =
                        repo.submodules()
                            .map_err(|error| GitError::SubmodulesLoadFailed {
                                error: Box::new(error),
                            })?
                {
                    debug!(
                        modules_file = ?worktree.work_dir.join(".gitmodules"),
                        "Loading submodules from .gitmodules",
                    );

                    for sub in subs {
                        if let Ok(work_dir) = sub.work_dir()
                            && let Ok(rel_path) = sub.path()
                        {
                            let work_dir = clean_components(if work_dir.is_absolute() {
                                work_dir
                            } else {
                                repository_root.join(work_dir)
                            });

                            // Ensure the submodule has actually been checked out.
                            // When a submodule is declared in `.gitmodules` but never
                            // initialized (e.g. `update = none`), running git in its
                            // missing work_dir would fail with ENOENT.
                            if !work_dir.join(".git").exists() {
                                debug!(
                                    submodule = ?work_dir,
                                    "Encountered a submodule that hasn't been checked out, skipping it"
                                );

                                continue;
                            }

                            submodules.push(GitTree {
                                work_dir,
                                git_dir: clean_components(sub.git_dir().unwrap()),
                                type_of: GitTreeType::Submodule,
                                path: RelativePathBuf::from(rel_path.to_string()),
                                ..Default::default()
                            });
                        }
                    }
                }
            }
            Err(error) => {
                // gix errors are untyped, and opening a found repository can
                // also fail with a "not found" classification, so re-run only
                // the upwards search to determine that no repository exists
                if gix::discover::upwards(workspace_root).is_err_and(|error| error.is_not_found()) {
                    debug!("Unable to find .git, falling back to workspace root");

                    worktree.git_dir = workspace_root.join(".git");
                    worktree.work_dir = workspace_root.into();
                } else {
                    return Err(GitError::RepositoryLoadFailed {
                        error: Box::new(error),
                    }
                    .into());
                }
            }
        };

        // Load ignore files and create the instance. Trees are wrapped
        // in `Arc` so they can be cheaply shared with spawned tasks.
        for tree in &mut submodules {
            tree.load_ignore()?;
        }

        worktree.load_ignore()?;

        Ok(Git {
            default_branch: default_branch.as_ref().to_owned(),
            remote_candidates: remote_candidates.to_owned(),
            repository_root,
            submodules: submodules.into_iter().map(Arc::new).collect(),
            workspace_root: workspace_root.to_path_buf(),
            worktree: Arc::new(worktree),
            changed_files_cache: OnceCell::new(),
        })
    }

    pub fn create_command<I, A>(&self, args: I) -> Command
    where
        I: IntoIterator<Item = A>,
        A: Into<Arg>,
    {
        let mut command = create_command(args);

        // Run from workspace root instead of git root so that we can avoid
        // prefixing all file paths to ensure everything is relative and accurate.
        command.cwd(&self.workspace_root);

        command
    }

    fn get_all_trees(&self) -> Vec<Arc<GitTree>> {
        let mut trees = vec![Arc::clone(&self.worktree)];
        trees.extend(self.submodules.iter().cloned());
        trees
    }

    /// A repository without commits has an unborn HEAD, so there are no
    /// revisions to compare against, and all files are local changes.
    async fn is_head_unborn(&self) -> miette::Result<bool> {
        if self.get_local_branch_revision().await?.is_empty() {
            debug!("HEAD does not point to a commit yet, so there are no revisions to compare");

            return Ok(true);
        }

        Ok(false)
    }

    fn has_linked_worktrees(&self) -> bool {
        self.worktree
            .git_dir
            .join("worktrees")
            .read_dir()
            .is_ok_and(|mut entries| entries.next().is_some())
    }

    pub async fn get_remote_default_branch(&self) -> miette::Result<String> {
        // This only reads the local ref, and does not query the remote,
        // so it will only resolve if the repository was cloned, or the
        // remote HEAD was explicitly set
        for remote in &self.remote_candidates {
            if let Ok(output) = self
                .create_command([
                    "symbolic-ref",
                    &format!("refs/remotes/{remote}/HEAD"),
                    "--short",
                ])
                .exec_capture_output()
                .await
                && let Some(branch) =
                    output_to_trimmed_string(&output.stdout).strip_prefix(&format!("{remote}/"))
            {
                return Ok(branch.to_owned());
            }
        }

        Ok(self.default_branch.clone())
    }

    async fn exec_config(
        &self,
        action: GitConfigAction,
        other_args: Vec<String>,
    ) -> miette::Result<String> {
        let use_new_commands = self.is_version_supported(">=2.46.0").await?;
        let other_args = other_args.iter().map(|arg| arg.as_str());
        let mut args = vec!["config"];

        match &action {
            GitConfigAction::Get(key) => {
                if use_new_commands {
                    args.push("get");
                } else {
                    args.push("--get");
                }

                args.extend(other_args);
                args.push(key);
            }
            GitConfigAction::Set(key, value) => {
                if use_new_commands {
                    args.push("set");
                }

                args.extend(other_args);
                args.push(key);
                args.push(value);
            }
            GitConfigAction::Unset(key) => {
                if use_new_commands {
                    args.push("unset");
                } else {
                    args.push("--unset");
                }

                args.extend(other_args);
                args.push(key);
            }
        };

        let output = self.create_command(args).exec_capture_output().await?;

        Ok(output_to_trimmed_string(&output.stdout))
    }

    // Resolve a revision to its commit SHA, trying the revision itself
    // first and then each `<remote>/<revision>` candidate, the same order
    // `exec_merge_base` uses. A short branch name may not resolve in a
    // detached checkout where only the remote-tracking ref exists, so the
    // plain name alone is not enough.
    async fn resolve_revision_to_commit(&self, revision: &str) -> miette::Result<String> {
        let mut candidates = vec![revision.to_owned()];

        for remote in &self.remote_candidates {
            candidates.push(format!("{remote}/{revision}"));
        }

        for candidate in candidates {
            if let Ok(output) = self
                .create_command([
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("{candidate}^{{commit}}"),
                ])
                .exec_capture_output()
                .await
            {
                return Ok(output_to_trimmed_string(&output.stdout));
            }
        }

        // Nothing resolved; run once more without --quiet so git's error
        // is reported, and name the revision in the error: git only says
        // "Needed a single revision", so the raw error does not say
        // which revision failed to resolve.
        let output = self
            .create_command(["rev-parse", "--verify", &format!("{revision}^{{commit}}")])
            .exec_capture_output()
            .await
            .map_err(|error| {
                miette::miette!("Failed to resolve revision '{revision}' to a commit: {error}")
            })?;

        Ok(output_to_trimmed_string(&output.stdout))
    }
}

#[async_trait]
impl Vcs for Git {
    async fn get_local_branch(&self) -> miette::Result<String> {
        let output = if self.is_version_supported(">=2.22.0").await? {
            self.create_command(["branch", "--show-current"])
                .exec_capture_output()
                .await?
        } else {
            self.create_command(["rev-parse", "--abbrev-ref", "HEAD"])
                .exec_capture_output()
                .await?
        };

        Ok(output_to_trimmed_string(&output.stdout))
    }

    async fn get_local_branch_revision(&self) -> miette::Result<String> {
        let mut command = self.create_command(["rev-parse", "--verify", "--quiet", "HEAD"]);
        command.set_error_on_nonzero(false);

        let output = command.exec_capture_output().await?;

        if !output.success() {
            // A repository without commits has an unborn HEAD, which
            // `--quiet` reports by silently exiting with 1, so there's
            // no revision yet, instead of failing the entire command
            if output.code() == Some(1) {
                debug!("HEAD does not point to a commit yet, using an empty revision");

                return Ok(String::new());
            }

            return Err(output.to_error("git", true).into());
        }

        Ok(output_to_trimmed_string(&output.stdout))
    }

    async fn get_default_branch(&self) -> miette::Result<String> {
        Ok(self.default_branch.clone())
    }

    async fn get_default_branch_revision(&self) -> miette::Result<String> {
        let output = self
            .create_command(["rev-parse", &self.default_branch])
            .exec_capture_output()
            .await?;

        Ok(output_to_trimmed_string(&output.stdout))
    }

    async fn get_file_hashes(
        &self,
        files: &[WorkspaceRelativePathBuf],
        allow_ignored: bool,
    ) -> miette::Result<BTreeMap<WorkspaceRelativePathBuf, String>> {
        let mut objects = vec![];
        let mut map = BTreeMap::new();
        let work_dir = &self.worktree.work_dir;

        for file in files {
            let abs_file = file.to_logical_path(&self.workspace_root);

            // File must exist and must not be a directory or Git fails
            if abs_file.exists()
                && abs_file.is_file()
                && (allow_ignored || !self.is_ignored(&abs_file))
            {
                // When moon is setup in a sub-folder and not the Git root,
                // we need to prefix the paths because `--stdin-paths` assumes
                // the paths are from the worktree root and don't work correctly...
                if &self.workspace_root == work_dir {
                    objects.push(file.to_string());
                } else {
                    objects.push(
                        abs_file
                            .relative_to(work_dir)
                            .into_diagnostic()?
                            .to_string(),
                    );
                }
            }
        }

        if objects.is_empty() {
            return Ok(map);
        }

        // Sort for deterministic caching within the vcs layer
        objects.sort();

        let mut command = self.create_command(["hash-object", "--stdin-paths"]);
        command.cwd(work_dir);
        command.set_cache(false);
        command.set_continuous_pipe(true);
        // hash-object requires new lines
        command.input(objects.iter().map(|obj| format!("{obj}\n")));

        let output = command.exec_capture_output().await?;
        let hashes = output_to_trimmed_string(&output.stdout);

        for (hash, object) in hashes.split('\n').zip(&objects) {
            if !hash.is_empty() {
                map.insert(
                    work_dir
                        .join(object)
                        .relative_to(&self.workspace_root)
                        .into_diagnostic()?,
                    hash.to_owned(),
                );
            }
        }

        Ok(map)
    }

    async fn get_file_tree(
        &self,
        dir: &WorkspaceRelativePath,
    ) -> miette::Result<Vec<WorkspaceRelativePathBuf>> {
        let abs_dir = dir.to_logical_path(&self.workspace_root);
        let tree = self
            .submodules
            .iter()
            .find(|submodule| abs_dir.starts_with(&submodule.work_dir))
            .unwrap_or(&self.worktree);
        let target_dir = abs_dir.relative_to(&tree.work_dir).into_diagnostic()?;

        // git ls-files does not recurse into submodules. Query each submodule
        // below the requested directory from its own worktree root.
        let mut subtrees = JoinSet::new();
        for submodule in &self.submodules {
            if submodule.work_dir != tree.work_dir && submodule.work_dir.starts_with(&abs_dir) {
                let submodule = Arc::clone(submodule);
                subtrees.spawn(async move {
                    submodule
                        .exec_ls_files(WorkspaceRelativePath::new("."))
                        .await
                });
            }
        }

        let mut paths = tree.exec_ls_files(&target_dir).await?;
        while let Some(result) = subtrees.join_next().await {
            paths.extend(result.into_diagnostic()??);
        }

        let mut new_paths = vec![];

        for path in paths {
            new_paths.push(path.relative_to(&self.workspace_root).into_diagnostic()?);
        }

        Ok(new_paths)
    }

    fn get_repository_root(&self) -> miette::Result<PathBuf> {
        Ok(self.repository_root.clone())
    }

    async fn get_repository_slug(&self) -> miette::Result<String> {
        use git_url_parse::GitUrl;

        for candidate in &self.remote_candidates {
            if let Ok(output) = self
                .create_command(["remote", "get-url", candidate])
                .exec_capture_output()
                .await
            {
                let remote_url = output_to_trimmed_string(&output.stdout);

                return Ok(
                    if let Ok(url) = GitUrl::parse(&remote_url)
                        .and_then(|url| url.provider_info::<GenericProvider>())
                    {
                        url.fullname()
                    } else {
                        remote_url
                    },
                );
            }
        }

        Err(GitError::ExtractRepoSlugFailed.into())
    }

    async fn get_changed_files(&self) -> miette::Result<ChangedFiles> {
        self.changed_files_cache
            .get_or_try_init(|| async {
                let mut changed_files = ChangedFiles::default();
                let mut set = JoinSet::new();

                for tree in self.get_all_trees() {
                    set.spawn(async move { tree.exec_status().await });
                }

                while let Some(result) = set.join_next().await {
                    changed_files.merge(result.into_diagnostic()??);
                }

                changed_files.into_workspace_relative(&self.workspace_root)
            })
            .await
            .cloned()
    }

    async fn get_changed_files_against_previous_revision(
        &self,
        revision: &str,
    ) -> miette::Result<ChangedFiles> {
        validate_revision(revision)?;

        let revision = if self.is_default_branch(revision) {
            "HEAD"
        } else {
            revision
        };

        if revision == "HEAD" && self.is_head_unborn().await? {
            return Ok(ChangedFiles::default());
        }

        // If the revision is a root commit (no parent), then the diff
        // command will error, so detect this by counting the commits.
        // The count is capped to avoid walking the entire history!
        let output = self
            .create_command(["rev-list", "--count", "--max-count=2", revision])
            .exec_capture_output()
            .await?;

        let revision_list = output_to_trimmed_string(&output.stdout);

        let prev_revision = if matches!(revision_list.as_str(), "" | "0" | "1") {
            revision.to_owned()
        } else {
            format!("{revision}~1")
        };

        self.get_changed_files_between_revisions(&prev_revision, revision)
            .await
    }

    async fn get_changed_files_between_revisions(
        &self,
        base_revision: &str,
        head_revision: &str, // Can be empty
    ) -> miette::Result<ChangedFiles> {
        let base_revision = normalize_branch_ref(base_revision);
        let mut changed_files = ChangedFiles::default();

        // An empty head, HEAD, or the `@` alias for HEAD implies the
        // current working tree, but the merge base and tree commands below
        // require a real revision, so use HEAD
        let resolved_head_revision = if head_revision.is_empty() || head_revision == "@" {
            "HEAD"
        } else {
            normalize_branch_ref(head_revision)
        };

        if resolved_head_revision == "HEAD" && self.is_head_unborn().await? {
            return Ok(ChangedFiles::default());
        }

        // An explicit head is a revision the caller named: a branch, tag,
        // or SHA. An empty head, HEAD, or `@` means the working tree and
        // keeps the merge base behavior.
        let is_explicit_head = !head_revision.is_empty() && resolved_head_revision != "HEAD";

        // Resolve an explicit head to its commit before the merge base
        // step: the merge base probes pass the head as-is, so a short name
        // that only exists as a remote-tracking ref in a detached checkout
        // would make every probe fail. `^{commit}` resolves annotated tags
        // to their commit; without it rev-parse returns the tag object,
        // which never equals a merge base. A failure here is an error, not
        // a silent fallback: falling back would return the empty merge
        // base diff, the exact symptom this fix addresses. On failure the
        // error names the revision instead of failing silently.
        let head_commit = if is_explicit_head {
            Some(
                self.resolve_revision_to_commit(resolved_head_revision)
                    .await?,
            )
        } else {
            None
        };

        // The head for the merge base and submodule tree steps: the
        // resolved commit for an explicit head, HEAD for the working tree.
        let merge_head_revision = head_commit.as_deref().unwrap_or(resolved_head_revision);

        // The head for the root diff: the resolved commit for an explicit
        // head, the raw head otherwise, so an empty head still means the
        // working tree.
        let diff_head_revision = head_commit.as_deref().unwrap_or(head_revision);

        // Determine the merge base revision based on the base/head
        let merge_base = self
            .worktree
            .exec_merge_base(base_revision, merge_head_revision, &self.remote_candidates)
            .await?;
        let merge_base_revision = match &merge_base {
            Some(rev) => rev.as_str(),
            None => {
                warn!(
                    base = base_revision,
                    head = resolved_head_revision,
                    "Unable to resolve a merge base between the base and head revisions, so diffing directly against the base, which may include changes outside of this range. This can happen with shallow clones, or when the base hasn't been fetched.",
                );

                base_revision
            }
        };

        // When the head is behind the base, the merge base is the head
        // itself, so diffing the merge base against the head is always
        // empty. For an explicit head, diff the base against the head
        // directly instead, the same as `git diff base head`. That reports
        // the files that differ between the two revisions. The default
        // affected flow passes HEAD for the head, so it never takes
        // this path.
        let mut diff_base_revision = merge_base_revision.to_owned();

        if let Some(head_commit) = &head_commit
            && head_commit.eq_ignore_ascii_case(merge_base_revision.trim())
        {
            // Resolve the base to a commit before diffing it: the
            // short name may not resolve in a detached checkout
            // where only the remote-tracking ref exists.
            diff_base_revision = self.resolve_revision_to_commit(base_revision).await?;
        }

        // Load from root repo. Pass the head as-is, as an empty value
        // implies a comparison against the current working tree
        changed_files.merge(
            self.worktree
                .exec_diff(&diff_base_revision, diff_head_revision)
                .await?,
        );

        // Load from each submodule
        if !self.submodules.is_empty() {
            let mut set = JoinSet::new();

            // Since submodules are separate repos with their own history,
            // we need to extract the base/head revisions from their history,
            // using the changes in the current repo
            let submodule_paths = self
                .submodules
                .iter()
                .map(|submodule| submodule.path.as_str())
                .collect::<Vec<_>>();

            let mut base_tree = self
                .worktree
                .exec_ls_tree(&diff_base_revision, &submodule_paths)
                .await?;
            let mut head_tree = self
                .worktree
                .exec_ls_tree(merge_head_revision, &submodule_paths)
                .await?;

            for submodule in &self.submodules {
                let (base, head) = match (
                    base_tree.remove(&submodule.work_dir),
                    head_tree.remove(&submodule.work_dir),
                ) {
                    (Some(base), Some(head)) => {
                        if base == head {
                            continue;
                        }

                        (base, head)
                    }
                    // Added between the revisions, so use the empty tree as
                    // the base so that all of its files are considered changed
                    (None, Some(head)) => {
                        (submodule.exec_hash_empty_tree().await?.to_string(), head)
                    }
                    // Removed between the revisions, so compare the
                    // base against the current working tree
                    (Some(base), None) => (base, String::new()),
                    (None, None) => continue,
                };

                let submodule = Arc::clone(submodule);

                set.spawn(async move { submodule.exec_diff(&base, &head).await });
            }

            if !set.is_empty() {
                while let Some(result) = set.join_next().await {
                    changed_files.merge(result.into_diagnostic()??);
                }
            }
        }

        changed_files.into_workspace_relative(&self.workspace_root)
    }

    async fn get_version(&self) -> miette::Result<Version> {
        let output = self
            .create_command(["--version"])
            .exec_capture_output()
            .await?;

        let version = clean_git_version(output_to_trimmed_string(&output.stdout));

        Ok(
            Version::parse(version).map_err(|error| GitError::InvalidVersion {
                error: Box::new(error),
            })?,
        )
    }

    fn get_working_root(&self) -> miette::Result<PathBuf> {
        Ok(self.worktree.work_dir.clone())
    }

    fn is_default_branch(&self, branch: &str) -> bool {
        let default_branch = &self.default_branch;

        if default_branch.as_str() == branch {
            return true;
        }

        if default_branch.contains('/') {
            return default_branch.ends_with(&format!("/{branch}"));
        }

        false
    }

    fn is_enabled(&self) -> bool {
        self.worktree.git_dir.exists() && find_command_on_path("git").is_some()
    }

    fn is_ignored(&self, file: &Path) -> bool {
        // Check if this path is within a submodule,
        // and if so, use the ignore list there
        for submodule in &self.submodules {
            if file.starts_with(&submodule.work_dir) {
                return submodule.is_ignored(file);
            }
        }

        // Otherwise it's within the current worktree
        self.worktree.is_ignored(file)
    }

    async fn is_shallow_checkout(&self) -> miette::Result<bool> {
        let result = if self.is_version_supported(">=2.15.0").await? {
            let output = self
                .create_command(["rev-parse", "--is-shallow-repository"])
                .exec_capture_output()
                .await?;

            output_to_trimmed_string(&output.stdout) == "true"
        } else {
            // A checkout is shallow when a `shallow` file exists in the
            // .git directory. `--git-path` resolves the file correctly
            // for all checkout types (worktrees, submodules, etc)
            let output = self
                .create_command(["rev-parse", "--git-path", "shallow"])
                .exec_capture_output()
                .await?;

            let file = PathBuf::from(output_to_trimmed_string(&output.stdout));

            if file.is_absolute() {
                file.exists()
            } else {
                // Relative from the cwd, which is the workspace root
                self.workspace_root.join(file).exists()
            }
        };

        Ok(result)
    }

    fn is_worktree(&self) -> bool {
        self.worktree.type_of == GitTreeType::Worktree
    }

    async fn setup_hooks(&self) -> miette::Result<Option<VcsHookEnvironment>> {
        let mut env = VcsHookEnvironment {
            // The working directory is the worktree root, not the workspace root
            working_dir: self.worktree.work_dir.clone(),
            ..Default::default()
        };

        // The hooks directory that moon owns and manages. This lives alongside
        // the workspace config, which may be `.moon` or `.config/moon`.
        let hooks_dir = locate_config_dir(&self.workspace_root).join("hooks");

        // Check if the path has already been configured. Only accept the
        // exact moon-owned directory, otherwise we may adopt a directory
        // managed by another tool (husky, lefthook, etc), and inadvertently
        // overwrite or delete its files!
        if let Ok(output) = self
            .exec_config(
                GitConfigAction::Get("core.hooksPath".into()),
                vec!["--worktree".into()],
            )
            .await
            && !output.is_empty()
            && Path::new(output.as_str()) == hooks_dir
        {
            env.hooks_dir = hooks_dir;

            return Ok(Some(env));
        }

        // Enable config support for worktrees, otherwise `--worktree` fails
        // when the repository has multiple working trees. Note that enabling
        // this extension may require migrating `core.bare` / `core.worktree`:
        // https://git-scm.com/docs/git-worktree#_configuration_file
        if self.worktree.is_worktree() || self.has_linked_worktrees() {
            self.exec_config(
                GitConfigAction::Set("extensions.worktreeConfig".into(), "true".into()),
                vec![],
            )
            .await?;
        }

        // Otherwise update the config with the path
        self.exec_config(
            GitConfigAction::Set(
                "core.hooksPath".into(),
                hooks_dir.to_string_lossy().to_string(),
            ),
            vec!["--worktree".into()],
        )
        .await?;

        env.hooks_dir = hooks_dir;

        Ok(Some(env))
    }

    async fn teardown_hooks(&self) -> miette::Result<()> {
        // Unsetting a config key that doesn't exist errors,
        // so only unset when it has actually been set
        if self
            .exec_config(
                GitConfigAction::Get("core.hooksPath".into()),
                vec!["--worktree".into()],
            )
            .await
            .is_ok()
        {
            self.exec_config(
                GitConfigAction::Unset("core.hooksPath".into()),
                vec!["--worktree".into()],
            )
            .await?;
        }

        Ok(())
    }
}
