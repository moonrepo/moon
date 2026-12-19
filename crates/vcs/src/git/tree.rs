use super::common::*;
use super::git_error::GitError;
use crate::changed_files::*;
use gix::ThreadSafeRepository;
use gix::bstr::{BString, ByteSlice};
use gix::dir::entry::{Kind as EntryKind, Status as EntryStatus};
use gix::dir::walk::{Action, Delegate, EmissionMode, ForDeletionMode};
use gix::dir::{Entry, EntryRef};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use miette::IntoDiagnostic;
use moon_common::path::{RelativePath, RelativePathBuf};
use moon_process::{Arg, Command, output_to_string, output_to_trimmed_string};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};
use tokio::task::{JoinSet, spawn_blocking};
use tracing::{debug, instrument};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum GitTreeType {
    #[default]
    Root,
    Submodule,
    Worktree,

    // There's no markers in the repository that denotes a folder as a subtree,
    // as the subtree commit history is squashed/committed into the main repository.
    // At this point, it just looks like a normal folder. Nothing to do here?
    #[allow(dead_code)]
    Subtree,
}

#[derive(Clone, Default)]
pub struct GitTree {
    /// Absolute path to the tree's `.git` directory.
    ///   Root -> /.git
    ///   Submodule -> /.git/modules/submodules/<name>
    ///   Worktree -> /.git/worktrees/<name>
    pub git_dir: PathBuf,

    /// Ignore rules derived from a `.gitignore` file.
    pub ignore: Option<Arc<Gitignore>>,

    /// Relative path from the worktree root to the this tree root.
    pub path: RelativePathBuf,

    /// Repository used to list files and read refs, opened on first use. Shares a
    /// snapshot of the index, that's refreshed when the index file changes.
    pub repository: OnceLock<Option<ThreadSafeRepository>>,

    /// The type of tree.
    pub type_of: GitTreeType,

    /// Absolute path to the tree root. The working directory for this tree.
    pub work_dir: PathBuf,
}

impl GitTree {
    pub fn load_ignore(&mut self) -> miette::Result<()> {
        let ignore_path = self.work_dir.join(".gitignore");

        if ignore_path.exists() {
            debug!(
                ignore_file = ?ignore_path,
                "Loading ignore rules from .gitignore",
            );

            let mut builder = GitignoreBuilder::new(&self.work_dir);

            if let Some(error) = builder.add(&ignore_path) {
                return Err(GitError::IgnoreLoadFailed {
                    path: ignore_path,
                    error: Box::new(error),
                }
                .into());
            }

            self.ignore = Some(Arc::new(builder.build().map_err(|error| {
                GitError::IgnoreLoadFailed {
                    path: ignore_path,
                    error: Box::new(error),
                }
            })?));
        }

        Ok(())
    }

    pub fn is_ignored(&self, file: &Path) -> bool {
        if let Some(ignore) = &self.ignore {
            ignore.matched(file, file.is_dir()).is_ignore()
        } else {
            false
        }
    }

    /// Unlike `is_ignored`, this also checks the file's parent directories, as
    /// a pattern like `dist/` only matches the directory, and not its files.
    pub fn is_file_ignored(&self, file: &Path) -> bool {
        let Some(ignore) = &self.ignore else {
            return false;
        };

        if !file.starts_with(&self.work_dir) {
            return false;
        }

        // Check each path separately instead of with `matched_path_or_any_parents`,
        // as that stops at the first match, but a negated file (`!dist/a.js`) is
        // still ignored by Git when a parent directory (`dist/`) is
        file.ancestors()
            .take_while(|path| *path != self.work_dir)
            .enumerate()
            .any(|(index, path)| ignore.matched(path, index > 0).is_ignore())
    }

    pub fn is_root(&self) -> bool {
        self.type_of == GitTreeType::Root
    }

    pub fn is_submodule(&self) -> bool {
        self.type_of == GitTreeType::Submodule
    }

    pub fn is_subtree(&self) -> bool {
        self.type_of == GitTreeType::Subtree
    }

    pub fn is_worktree(&self) -> bool {
        self.type_of == GitTreeType::Worktree
    }

    pub fn create_command<I, A>(&self, args: I) -> Command
    where
        I: IntoIterator<Item = A>,
        A: Into<Arg>,
    {
        let mut command = create_command(args);
        command.cwd(&self.work_dir);
        command
    }

    // https://git-scm.com/docs/git-diff
    //
    // Requirements:
    //  Root/Worktree:
    //    - Run at the root.
    //    - Does not include submodule files.
    //  Submodule:
    //    - Run in the module root.
    #[instrument(skip(self))]
    pub async fn exec_diff(
        &self,
        base_revision: &str,
        head_revision: &str,
    ) -> miette::Result<ChangedFiles<PathBuf>> {
        validate_revision(base_revision)?;
        validate_revision(head_revision)?;

        let mut args = vec![
            "diff",
            "--name-status",
            "--no-color",
            "--relative",
            // Ignore submodules since they would have different revisions
            "--ignore-submodules",
            // Disable rename detection, as it requires content comparisons
            // (slow, and triggers blob fetches in partial clones). Renames
            // are instead reported as a deletion and an addition, which is
            // more accurate for change detection anyway
            "--no-renames",
            // We use this option so that file names with special characters
            // are displayed as-is and are not quoted/escaped
            "-z",
            base_revision,
        ];

        if !head_revision.is_empty() {
            args.push(head_revision);
        }

        let output = self.create_command(args).exec_capture_output().await?;

        if output.stdout.is_empty() {
            return Ok(ChangedFiles::default());
        }

        let diff_output = output_to_string(&output.stdout);
        let mut files = FxHashMap::default();
        let mut tokens = diff_output.split('\0');

        // Statuses AND paths are terminated by a NUL byte, and strictly
        // alternate, so consume them in pairs (renames and copies are
        // disabled above, so a status is always followed by one path)
        //  X\0file\0
        while let Some(token) = tokens.next() {
            if token.is_empty() {
                continue;
            }

            // X\0
            if !DIFF_PATTERN.is_match(token) {
                continue;
            }

            let x = token.chars().next().unwrap_or_default();
            let mut statuses = vec![];

            match x {
                'A' => {
                    statuses.push(ChangedStatus::Added);
                    statuses.push(ChangedStatus::Staged);
                }
                'D' => {
                    statuses.push(ChangedStatus::Deleted);
                    statuses.push(ChangedStatus::Staged);
                }
                'M' | 'T' => {
                    statuses.push(ChangedStatus::Modified);
                    statuses.push(ChangedStatus::Staged);
                }
                'U' => {
                    statuses.push(ChangedStatus::Unstaged);
                }
                _ => {}
            }

            if let Some(path) = tokens.next()
                && !path.is_empty()
            {
                // Paths are relative from the cwd
                files.insert(self.work_dir.join(path), statuses);
            }
        }

        Ok(ChangedFiles { files })
    }

    // Hash the empty tree, respecting the repository's object format
    // (sha1 or sha256). Used as a diff base when no other revision exists.
    #[instrument(skip(self))]
    pub async fn exec_hash_empty_tree(&self) -> miette::Result<String> {
        let mut command = self.create_command(["hash-object", "-t", "tree", "--stdin"]);
        command.input([""]);

        let output = command.exec_capture_output().await?;

        Ok(output_to_trimmed_string(&output.stdout))
    }

    /// List the tracked and untracked (but not ignored) files in a directory,
    /// relative from the tree root. Like `git ls-files`, this also includes
    /// deleted index entries and submodule directories, so let callers filter
    /// by name before checking the file type.
    ///
    /// The list must never be cached, as tasks may create files while the
    /// pipeline is running, and the tasks that depend on them hash those files.
    #[instrument(skip(self))]
    pub(super) async fn list_files(
        self: &Arc<Self>,
        dir: &RelativePath,
    ) -> miette::Result<Vec<PathBuf>> {
        let tree = Arc::clone(self);
        let target_dir = dir.normalize();

        let result = spawn_blocking(move || tree.walk_files(&target_dir))
            .await
            .into_diagnostic()?;

        match result {
            Ok(paths) => Ok(paths),
            // For example, a directory beyond a symlink. Git supports more
            // than gix does, or provides a better error message
            Err(error) => {
                debug!(
                    dir = dir.as_str(),
                    error = error.to_string(),
                    "Unable to list files in-process, falling back to git",
                );

                self.exec_ls_files(dir).await
            }
        }
    }

    pub(super) fn open_repository(&self) -> Option<gix::Repository> {
        self.repository
            .get_or_init(|| gix::open(&self.work_dir).ok().map(|repo| repo.into_sync()))
            .as_ref()
            .map(|repo| repo.to_thread_local())
    }

    /// Equivalent to `git ls-files --cached --others --exclude-standard`, but
    /// without the cost of a child process, and only reads the directory itself.
    fn walk_files(&self, dir: &RelativePath) -> gix::Result<Vec<PathBuf>> {
        let Some(repository) = self.open_repository() else {
            return Err(gix::Error::from_error(std::io::Error::other(
                "unable to open the repository",
            )));
        };

        let index = repository.index_or_empty()?;
        let is_root = dir.as_str().is_empty();

        // Untracked files
        let mut untracked = UntrackedFiles::default();

        repository.dirwalk(
            &index,
            // Without a pattern the entire tree is walked
            (!is_root).then(|| BString::from(format!(":(top,literal){dir}"))),
            &AtomicBool::new(false),
            repository
                .dirwalk_options()?
                .emit_untracked(EmissionMode::Matching)
                // Start from the directory, instead of the tree root
                .empty_patterns_match_prefix(!is_root),
            &mut untracked,
        )?;

        untracked.0.sort_by(|a, b| a.rela_path.cmp(&b.rela_path));

        let mut paths = untracked
            .0
            .into_iter()
            .map(|entry| self.work_dir.join(&*entry.rela_path.to_str_lossy()))
            .collect::<Vec<_>>();

        // Tracked files
        let exact = index.entry_range(dir.as_str().into());
        let nested = index.prefixed_entries_range(
            if is_root {
                String::new()
            } else {
                format!("{dir}/")
            }
            .as_str()
            .into(),
        );
        let mut last_path = None;

        for entry in exact
            .into_iter()
            .chain(nested)
            .flat_map(|range| &index.entries()[range])
        {
            let path = entry.path(&index);

            // Directories outside of a sparse checkout don't exist on disk,
            // and files with conflicts are listed once for each stage
            if entry.mode.is_sparse() || last_path.replace(path) == Some(path) {
                continue;
            }

            paths.push(self.work_dir.join(&*path.to_str_lossy()));
        }

        Ok(paths)
    }

    // https://git-scm.com/docs/git-ls-files
    //
    // Requirements:
    //  Root/Worktree:
    //    - Run at the worktree root.
    //    - Includes submodule directories and deleted index entries.
    //      Let callers filter by name before checking the file type.
    //  Submodule:
    //    - Run in the submodule root.
    #[instrument(skip(self))]
    pub(super) async fn exec_ls_files(&self, dir: &RelativePath) -> miette::Result<Vec<PathBuf>> {
        let mut args = vec![
            "--literal-pathspecs",
            "ls-files",
            "--full-name",
            // Includes modified files, so `--modified` isn't needed, as it
            // would only list them again, after checking every tracked file
            // under the directory's parent, and not just those in the directory
            "--cached",
            // Includes untracked files
            "--others",
            "--exclude-standard",
            // We use this option so that file names with special characters
            // are displayed as-is and are not quoted/escaped
            "-z",
            // This doesn't work with the `--others` flag,
            // so we need to drill into each submodule manually
            // "--recurse-submodules",
            "--",
        ];

        if dir.as_str().is_empty() {
            args.push(".");
        } else {
            args.push(dir.as_str());
        }

        // Tasks may create files while the pipeline is running
        let mut command = self.create_command(args);
        command.set_cache(false);

        let output = command.exec_capture_output().await?;
        let files_output = output_to_string(&output.stdout);

        let mut paths = vec![];
        let mut seen = FxHashSet::default();

        for file in files_output.split('\0') {
            // Files with conflicts are listed once for each stage,
            // so any duplicates must be filtered out
            if file.is_empty() || !seen.insert(file) {
                continue;
            }

            // Paths are relative from the cwd
            paths.push(self.work_dir.join(file));
        }

        Ok(paths)
    }

    // https://git-scm.com/docs/git-ls-tree
    //
    // Extracts submodule (gitlink) entries at the provided paths, mapping
    // the absolute path of each submodule to its commit hash. We pass the
    // paths as pathspecs instead of recursing with `-r`, as the latter
    // would list every file in the repository.
    //
    // Requirements:
    //  Root/Worktree:
    //    - Run at the worktree root, with paths relative from it.
    #[instrument(skip(self))]
    pub async fn exec_ls_tree(
        &self,
        revision: &str,
        paths: &[&str],
    ) -> miette::Result<BTreeMap<PathBuf, String>> {
        validate_revision(revision)?;

        let mut args = vec!["ls-tree", "-z", revision, "--"];
        args.extend(paths.iter().copied());

        let output = self.create_command(args).exec_capture_output().await?;
        let tree_output = output_to_string(&output.stdout);

        let mut tree = BTreeMap::default();

        // Lines are formatted as:
        //  <mode> <type> <hash>\t<path>\0
        for line in tree_output.split('\0') {
            if line.is_empty() {
                continue;
            }

            // Split on the tab first, as the path may contain spaces
            if let Some((meta, path)) = line.split_once('\t')
                && let Some((mode_type, hash)) = meta.rsplit_once(' ')
                // Only include submodule entries, as a path may point to
                // a regular directory in revisions before it was added
                && mode_type.ends_with(" commit")
            {
                tree.insert(self.work_dir.join(path), hash.to_owned());
            }
        }

        Ok(tree)
    }

    #[instrument(skip(self))]
    pub async fn exec_merge_base(
        &self,
        base_revision: &str,
        head_revision: &str,
        remote_candidates: &[String],
    ) -> miette::Result<Option<String>> {
        validate_revision(base_revision)?;
        validate_revision(head_revision)?;

        let mut candidates = vec![base_revision.to_owned()];

        for remote in remote_candidates {
            candidates.push(format!("{remote}/{base_revision}"));
        }

        // To start, find all the candidates that share history
        // with the head, and extract their merge base
        let mut set = JoinSet::new();
        let mut resolved = vec![None; candidates.len()];

        for (index, candidate) in candidates.into_iter().enumerate() {
            let mut command = self.create_command(["merge-base", &candidate, head_revision]);

            set.spawn(async move {
                (
                    index,
                    command
                        .exec_capture_output()
                        .await
                        .map(|output| (candidate, output_to_trimmed_string(&output.stdout))),
                )
            });
        }

        // Tasks complete in any order, so preserve the candidate
        // order to keep the final command deterministic
        while let Some(result) = set.join_next().await {
            let (index, result) = result.into_diagnostic()?;

            if let Ok(pair) = result {
                resolved[index] = Some(pair);
            }
        }

        let mut resolved = resolved.into_iter().flatten();

        // No candidates resolved, so a merge base can't be found
        let Some((first_candidate, first_hash)) = resolved.next() else {
            return Ok(None);
        };

        let other_candidates = resolved.map(|(candidate, _)| candidate).collect::<Vec<_>>();

        // Only 1 candidate resolved, so reuse the merge base from its probe
        if other_candidates.is_empty() {
            return Ok(Some(first_hash));
        }

        // Otherwise run it again with all the viable candidates. When given
        // multiple commits, Git computes the merge base between the head and
        // a hypothetical merge of all the others, which surfaces the most
        // recent divergence point when the candidates are out of sync. This
        // is necessary to support stale local branches and forks!
        let mut args = vec![
            "merge-base".to_owned(),
            head_revision.to_owned(),
            first_candidate,
        ];
        args.extend(other_candidates);

        if let Ok(output) = self.create_command(args).exec_capture_output().await {
            return Ok(Some(output_to_trimmed_string(&output.stdout)));
        }

        // The combined command failed unexpectedly, so fall
        // back to the first candidate's merge base
        Ok(Some(first_hash))
    }

    // https://git-scm.com/docs/git-rev-parse
    //
    // Resolve a revision to the hash of its commit,
    // or return nothing if the revision doesn't exist.
    #[instrument(skip(self))]
    pub async fn exec_resolve_commit(&self, revision: &str) -> miette::Result<Option<String>> {
        validate_revision(revision)?;

        let mut command = self.create_command([
            "rev-parse".to_owned(),
            "--verify".to_owned(),
            "--quiet".to_owned(),
            format!("{revision}^{{commit}}"),
        ]);

        Ok(match command.exec_capture_output().await {
            Ok(output) => {
                let hash = output_to_trimmed_string(&output.stdout);

                if hash.is_empty() { None } else { Some(hash) }
            }
            Err(_) => None,
        })
    }

    // https://git-scm.com/docs/git-status#_short_format
    //
    // Requirements:
    //  Root:
    //    - Run at the worktree root.
    //    - Does not include submodule files.
    //  Submodule:
    //    - Run in the submodule root.
    #[instrument(skip(self))]
    pub async fn exec_status(&self) -> miette::Result<ChangedFiles<PathBuf>> {
        let output = self
            .create_command([
                "status",
                "--porcelain",
                "--untracked-files",
                // Status does not show files within a submodule, and instead
                // shows something like `modified: submodules/name (untracked content)`,
                // so we need to ignore it, and run a status in the submodule directly
                "--ignore-submodules",
                // We use this option so that file names with special characters
                // are displayed as-is and are not quoted/escaped
                "-z",
            ])
            .exec_capture_output()
            .await?;

        if output.stdout.is_empty() {
            return Ok(ChangedFiles::default());
        }

        let status_output = output_to_string(&output.stdout);
        let mut files = FxHashMap::default();
        let mut tokens = status_output.split('\0');

        // Lines are terminated by a NUL byte, and rename/copy entries
        // are followed by the original path as a separate token:
        //  XY file\0
        //  XY file\0orig_file\0
        while let Some(token) = tokens.next() {
            if token.is_empty() {
                continue;
            }

            // Unknown token (the original path should be consumed below)
            if !STATUS_PATTERN.is_match(token) {
                continue;
            }

            // XY file\0
            let mut chars = token.chars();
            let x = chars.next().unwrap_or_default(); // 0
            let y = chars.next().unwrap_or_default(); // 1

            // Paths are relative from the cwd
            let file = self.work_dir.join(&token[3..]);
            let mut statuses = vec![];

            match x {
                'A' | 'C' => {
                    statuses.push(ChangedStatus::Added);
                    statuses.push(ChangedStatus::Staged);
                }
                'D' => {
                    statuses.push(ChangedStatus::Deleted);
                    statuses.push(ChangedStatus::Staged);
                }
                'M' | 'R' | 'T' => {
                    statuses.push(ChangedStatus::Modified);
                    statuses.push(ChangedStatus::Staged);
                }
                // Unmerged (conflicted)
                'U' => {
                    statuses.push(ChangedStatus::Unstaged);
                }
                _ => {}
            }

            match y {
                'A' | 'C' => {
                    statuses.push(ChangedStatus::Added);
                    statuses.push(ChangedStatus::Unstaged);
                }
                'D' => {
                    statuses.push(ChangedStatus::Deleted);
                    statuses.push(ChangedStatus::Unstaged);
                }
                'M' | 'R' | 'T' => {
                    statuses.push(ChangedStatus::Modified);
                    statuses.push(ChangedStatus::Unstaged);
                }
                // Unmerged (conflicted)
                'U' => {
                    statuses.push(ChangedStatus::Unstaged);
                }
                '?' => {
                    statuses.push(ChangedStatus::Untracked);
                }
                _ => {}
            }

            // Renames and copies are followed by the original path, so
            // consume it. For renames the original path no longer exists,
            // so also mark it as deleted.
            if (x == 'R' || x == 'C' || y == 'R' || y == 'C')
                && let Some(orig) = tokens.next()
                && !orig.is_empty()
                && (x == 'R' || y == 'R')
            {
                files.insert(
                    self.work_dir.join(orig),
                    vec![
                        ChangedStatus::Deleted,
                        if x == 'R' {
                            ChangedStatus::Staged
                        } else {
                            ChangedStatus::Unstaged
                        },
                    ],
                );
            }

            files.insert(file, statuses);
        }

        Ok(ChangedFiles { files })
    }
}

/// Collects untracked files, and like Git, never enters an ignored directory.
/// A matching pathspec would otherwise walk all of `node_modules`, even
/// though none of its files are emitted.
#[derive(Default)]
struct UntrackedFiles(Vec<Entry>);

impl Delegate for UntrackedFiles {
    fn emit(&mut self, entry: EntryRef<'_>, _: Option<EntryStatus>) -> Action {
        // Directories are nested repositories, which Git lists as `dir/`
        if matches!(entry.disk_kind, Some(EntryKind::File | EntryKind::Symlink)) {
            self.0.push(entry.to_owned());
        }

        Action::Continue(())
    }

    fn can_recurse(
        &mut self,
        entry: EntryRef<'_>,
        for_deletion: Option<ForDeletionMode>,
        worktree_root_is_repository: bool,
    ) -> bool {
        !matches!(entry.status, EntryStatus::Ignored(_))
            && entry.status.can_recurse(
                entry.disk_kind,
                entry.pathspec_match,
                for_deletion,
                worktree_root_is_repository,
            )
    }
}

impl fmt::Debug for GitTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitTree")
            .field("git_dir", &self.git_dir)
            .field("path", &self.path)
            .field("type_of", &self.type_of)
            .field("work_dir", &self.work_dir)
            .finish()
    }
}

impl PartialEq for GitTree {
    fn eq(&self, other: &Self) -> bool {
        self.git_dir == other.git_dir
            && self.path == other.path
            && self.type_of == other.type_of
            && self.work_dir == other.work_dir
    }
}
