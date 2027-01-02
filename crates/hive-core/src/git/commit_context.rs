//! What a text generator is told about changes: the staged ones, with a content identity that
//! includes binary index entries, or those a branch adds to the one it merges into.
mod bounded_patch;

use super::{GitError, READ_LIMIT, bytes, status};
use crate::host::Host;
use bounded_patch::BoundedPatch;
use std::{borrow::Cow, path::Path};

/// `git diff` as a generator reads it; what is compared follows.
const DIFF: [&str; 7] = [
    "diff",
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "--no-renames",
    // Wide enough that Git never abbreviates a path; the change graph stays short.
    "--stat=1000",
    "--stat-graph-width=10",
];

/// A consistent snapshot of the staged changes supplied to a commit generator.
pub struct Context {
    identity: Identity,
    branch: String,
    files: String,
    patch: BoundedPatch,
}

#[derive(PartialEq, Eq)]
struct Identity {
    head: Option<String>,
    branch: Option<String>,
    index: Vec<u8>,
    changes: Vec<(String, Option<String>, status::Change)>,
}

fn identity(host: &Host, cwd: &Path, status: &status::Status) -> Result<Identity, GitError> {
    Ok(Identity {
        head: status.oid.clone(),
        branch: status.branch.clone(),
        index: bytes(
            host,
            cwd,
            &["ls-files", "--stage", "-z"],
            None,
            READ_LIMIT,
            false,
        )?,
        changes: status
            .files
            .iter()
            .filter_map(|f| {
                f.staged
                    .map(|change| (f.path.clone(), f.old_path.clone(), change))
            })
            .collect(),
    })
}

impl Context {
    /// Reads only staged content; rejects conflicts, empty index diffs and concurrent changes.
    pub fn read(host: &Host, cwd: &Path) -> Result<Self, GitError> {
        let status = status::read(host, cwd)?;
        if status.has_conflicts() {
            return Err(GitError::Invalid(
                "Resolve conflicts before generating a commit message.".into(),
            ));
        }
        let files: Vec<_> = status.files.iter().filter(|f| f.staged.is_some()).collect();
        if files.is_empty() {
            return Err(GitError::Invalid(
                "Stage changes before generating a commit message.".into(),
            ));
        }
        let identity = identity(host, cwd, &status)?;
        let files = files
            .iter()
            .map(|f| {
                let previous = f
                    .old_path
                    .as_ref()
                    .map(|p| format!("{p:?} → "))
                    .unwrap_or_default();
                format!(
                    "{:?} {previous}{:?}",
                    f.staged.expect("filtered staged entry"),
                    f.path
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let patch = patch(host, cwd, &["--cached"])?;
        let context = Self {
            branch: status.branch.unwrap_or_else(|| "detached HEAD".into()),
            identity,
            files,
            patch,
        };
        if !context.is_current(host, cwd)? {
            return Err(GitError::Invalid(
                "Staged changes changed while reading. Try again.".into(),
            ));
        }
        Ok(context)
    }
    /// Current branch or an explicit detached HEAD label.
    pub fn branch(&self) -> &str {
        &self.branch
    }
    /// Staged filenames, quoted to preserve unusual characters, with change types.
    pub fn files(&self) -> &str {
        &self.files
    }
    /// Exact textual staged diff when it fits `budget` bytes; binary payloads are omitted by
    /// Git. A larger diff becomes its diffstat, the complete file patches that fit and the names
    /// of the files left out, so no file is ever shown in part.
    pub fn patch_within(&self, budget: usize) -> Cow<'_, str> {
        self.patch.within(budget)
    }
    /// Checks HEAD, branch and all index object IDs; working-tree edits do not invalidate it.
    pub fn is_current(&self, host: &Host, cwd: &Path) -> Result<bool, GitError> {
        let status = status::read(host, cwd)?;
        Ok(!status.has_conflicts() && self.identity == identity(host, cwd, &status)?)
    }
}

/// The commits and the combined patch a branch adds to another one.
pub struct BranchChanges {
    commits: String,
    patch: BoundedPatch,
}

/// Commits named to the generator; the patch covers the rest.
const COMMITS: &str = "--max-count=50";

impl BranchChanges {
    /// Blocking: what the commit checked out in `cwd` has beyond `base`, a full ref or a commit.
    /// Uncommitted changes are not part of it, as they are not part of a request.
    pub fn read(host: &Host, cwd: &Path, base: &str) -> Result<Self, GitError> {
        let base = super::branches::resolve(host, cwd, base)?;
        let commits = bytes(
            host,
            cwd,
            &[
                "log",
                "--no-color",
                "--no-merges",
                COMMITS,
                "--format=- %s%+b",
                &format!("{base}..HEAD"),
            ],
            None,
            READ_LIMIT,
            false,
        )?;
        let patch = patch(host, cwd, &[&format!("{base}...HEAD")])?;
        if patch.is_empty() {
            return Err(GitError::Invalid(
                "This branch adds no changes to the one it merges into.".into(),
            ));
        }
        Ok(Self {
            commits: String::from_utf8_lossy(&commits).trim().to_owned(),
            patch,
        })
    }
    /// The branch's commit messages, newest first.
    pub fn commits(&self) -> &str {
        &self.commits
    }
    /// The combined patch, shortened to `budget` bytes like [`Context::patch_within`].
    pub fn patch_within(&self, budget: usize) -> Cow<'_, str> {
        self.patch.within(budget)
    }
}

fn patch(host: &Host, cwd: &Path, compared: &[&str]) -> Result<BoundedPatch, GitError> {
    let read = |with_patch: &[&str]| {
        let args: Vec<_> = [&DIFF, with_patch, compared].concat();
        bytes(host, cwd, &args, None, READ_LIMIT, false)
    };
    match read(&["--patch"]) {
        Ok(raw) => Ok(BoundedPatch::from_stat_and_patch(utf8(raw)?)),
        // The diffstat stays small however large the patch is, so it still describes the change.
        Err(GitError::TooLarge(_)) => Ok(BoundedPatch::from_stat(utf8(read(&[])?)?)),
        Err(error) => Err(error),
    }
}

fn utf8(raw: Vec<u8>) -> Result<String, GitError> {
    String::from_utf8(raw)
        .map_err(|_| GitError::Invalid("The patch is not UTF-8. Write this text manually.".into()))
}
