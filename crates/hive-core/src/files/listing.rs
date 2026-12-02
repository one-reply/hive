use super::{FileError, exclusions::Scope, io_error, resolve};
use crate::{command, host::Host};
use std::os::unix::ffi::OsStrExt;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

/// Maximum number of searchable paths retained per worktree.
const INDEX_LIMIT: usize = 100_000;
const COMMAND_LIMIT: usize = 32 * 1024 * 1024;

/// One directory entry. Symlinks are listed but never followed.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Entry {
    /// Worktree-relative path.
    #[serde(with = "crate::path_encoding")]
    pub path: PathBuf,
    /// Whether this is a traversable directory.
    pub directory: bool,
    /// Whether opening this entry is unsupported.
    pub unsupported: bool,
}

/// A bounded file list for Quick Open.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct FileIndex {
    /// Worktree-relative paths, sorted by name.
    #[serde(with = "crate::path_encoding::many")]
    pub paths: Vec<PathBuf>,
    /// Whether more files exist beyond the index limit.
    pub truncated: bool,
}

/// Read one directory, excluding Git internals and Hive's in-flight atomic writes.
pub fn list_directory(host: &Host, root: &Path, relative: &Path) -> Result<Vec<Entry>, FileError> {
    if !host.is_local() {
        return crate::remote::list_directory(
            host,
            root,
            relative,
            &crate::command::Cancellation::default(),
        );
    }
    let path = resolve(host, root, relative)?;
    let mut entries = Vec::new();
    for entry in fs::read_dir(&path).map_err(|e| io_error("list directory", &path, e))? {
        let entry = entry.map_err(|e| io_error("list directory", &path, e))?;
        let name = entry.file_name();
        if name == ".git" || name.to_string_lossy().starts_with(".hive-write-") {
            continue;
        }
        let kind = entry
            .file_type()
            .map_err(|e| io_error("inspect", &entry.path(), e))?;
        entries.push(Entry {
            path: relative.join(name),
            directory: kind.is_dir(),
            unsupported: !kind.is_file() && !kind.is_dir(),
        });
    }
    entries.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(entries)
}

/// Index tracked and non-ignored untracked files, or walk a non-Git directory.
/// Cancelling stops the Git commands or the walk with `FileError::Listing`.
pub fn list_files(
    host: &Host,
    root: &Path,
    cancellation: &command::Cancellation,
) -> Result<FileIndex, FileError> {
    if !host.is_local() {
        return crate::remote::list_files(host, root, cancellation);
    }
    list_local(host, root, cancellation, &Scope::default())
}

pub(super) fn list_local(
    host: &Host,
    root: &Path,
    cancellation: &command::Cancellation,
    scope: &Scope,
) -> Result<FileIndex, FileError> {
    resolve(host, root, Path::new(""))?;
    if is_git_worktree(host, root, cancellation)? {
        let listed = git_paths(
            host,
            root,
            &[
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ],
            cancellation,
        )?;
        let mut result = index_git_paths(&listed, scope, root, cancellation)?;
        drop(listed);
        if scope.include_ignored && !result.truncated {
            append_ignored(
                host,
                root,
                &mut result,
                |path| scope.excludes(path),
                cancellation,
            )?;
        }
        return Ok(result);
    }
    walk_plain(scope, |directory| {
        check_cancelled(root, cancellation)?;
        list_directory(host, root, directory)
    })
}

fn walk_plain(
    scope: &Scope,
    mut list: impl FnMut(&Path) -> Result<Vec<Entry>, FileError>,
) -> Result<FileIndex, FileError> {
    let mut result = FileIndex::default();
    let mut pending = vec![PathBuf::new()];
    while let Some(directory) = pending.pop() {
        for entry in list(&directory)? {
            if scope.excludes(&entry.path) {
                continue;
            }
            if entry.directory {
                pending.push(entry.path);
            } else if !entry.unsupported && !add(&mut result, entry.path) {
                result.paths.sort();
                return Ok(result);
            }
        }
    }
    result.paths.sort();
    Ok(result)
}

fn index_git_paths(
    listed: &[u8],
    scope: &Scope,
    root: &Path,
    cancellation: &command::Cancellation,
) -> Result<FileIndex, FileError> {
    let mut index = FileIndex::default();
    for path in nul_separated(listed).map(path_from) {
        check_cancelled(root, cancellation)?;
        if !scope.excludes(path) && !add(&mut index, path.to_owned()) {
            break;
        }
    }
    index.paths.sort();
    index.paths.dedup();
    Ok(index)
}

/// Append a local Git worktree's ignored files to `index`, behind the files it already holds,
/// so they never displace them at the index limit. Ignored folders are walked without entering
/// the ones `skip` matches: build output is reachable without crossing `node_modules`.
/// A plain folder keeps its index, whose walk already lists everything. For an SSH project
/// the helper calls this function on its own local checkout.
pub fn add_ignored_files(
    host: &Host,
    root: &Path,
    index: &mut FileIndex,
    skip: impl Fn(&Path) -> bool,
    cancellation: &command::Cancellation,
) -> Result<(), FileError> {
    if !host.is_local() || index.truncated || !is_git_worktree(host, root, cancellation)? {
        return Ok(());
    }
    append_ignored(host, root, index, skip, cancellation)
}

fn append_ignored(
    host: &Host,
    root: &Path,
    index: &mut FileIndex,
    skip: impl Fn(&Path) -> bool,
    cancellation: &command::Cancellation,
) -> Result<(), FileError> {
    // `--directory` names a wholly ignored folder once instead of every file in it.
    let listed = git_paths(
        host,
        root,
        &[
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ],
        cancellation,
    )?;
    let mut folders = Vec::new();
    let mut room = true;
    for bytes in nul_separated(&listed) {
        check_cancelled(root, cancellation)?;
        let folder = bytes.strip_suffix(b"/");
        let path = path_from(folder.unwrap_or(bytes));
        if skip(path) {
            continue;
        }
        if folder.is_some() {
            folders.push(path.to_owned());
        } else if !add(index, path.to_owned()) {
            room = false;
            break;
        }
    }
    drop(listed);
    while room && let Some(folder) = folders.pop() {
        check_cancelled(root, cancellation)?;
        // One unreadable build folder must not hide the rest of the worktree from search.
        let entries = match list_directory(host, root, &folder) {
            Ok(entries) => entries,
            Err(error) => {
                tracing::warn!(%error, "ignored folder skipped by search");
                continue;
            }
        };
        for entry in entries.into_iter().filter(|entry| !skip(&entry.path)) {
            if entry.directory {
                folders.push(entry.path);
            } else if !entry.unsupported && !add(index, entry.path) {
                room = false;
                break;
            }
        }
    }
    index.paths.sort();
    index.paths.dedup();
    Ok(())
}

/// Add a path unless the index is full; a full index is marked truncated.
fn add(index: &mut FileIndex, path: PathBuf) -> bool {
    if index.paths.len() >= INDEX_LIMIT {
        index.truncated = true;
        return false;
    }
    index.paths.push(path);
    true
}

fn is_git_worktree(
    host: &Host,
    root: &Path,
    cancellation: &command::Cancellation,
) -> Result<bool, FileError> {
    let probe = command::run(
        host.command("git", &["rev-parse", "--show-toplevel"], Some(root)),
        &[],
        cancellation,
        Duration::from_secs(10),
        COMMAND_LIMIT,
    )
    .map_err(|e| listing_error(root, e))?;
    Ok(probe.code == Some(0))
}

/// The NUL-separated stdout of a `git ls-files -z` run in `root`.
fn git_paths(
    host: &Host,
    root: &Path,
    args: &[&str],
    cancellation: &command::Cancellation,
) -> Result<Vec<u8>, FileError> {
    let output = command::run(
        host.command("git", args, Some(root)),
        &[],
        cancellation,
        Duration::from_secs(15),
        COMMAND_LIMIT,
    )
    .map_err(|e| listing_error(root, e))?;
    if output.code != Some(0) {
        return Err(listing_error(root, String::from_utf8_lossy(&output.stderr)));
    }
    Ok(output.stdout)
}

fn nul_separated(output: &[u8]) -> impl Iterator<Item = &[u8]> {
    output.split(|b| *b == 0).filter(|bytes| !bytes.is_empty())
}

fn path_from(bytes: &[u8]) -> &Path {
    Path::new(std::ffi::OsStr::from_bytes(bytes))
}

fn check_cancelled(root: &Path, cancellation: &command::Cancellation) -> Result<(), FileError> {
    if cancellation.is_cancelled() {
        return Err(listing_error(root, command::Error::Cancelled));
    }
    Ok(())
}

fn listing_error(root: &Path, message: impl ToString) -> FileError {
    FileError::Listing {
        path: root.into(),
        message: message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::exclusions::Exclusions;
    use std::io::Write;

    #[test]
    fn excluded_git_paths_do_not_consume_the_index_budget() {
        let scope = Scope::new(Exclusions::new(&["vendor".into()]).0, false);
        let mut listed = Vec::new();
        for i in 0..INDEX_LIMIT {
            write!(listed, "vendor/{i}\0").unwrap();
        }
        listed.extend_from_slice(b"z.rs\0");
        let index =
            index_git_paths(&listed, &scope, Path::new("/work"), &Default::default()).unwrap();
        assert_eq!(index.paths, [PathBuf::from("z.rs")]);
        assert!(!index.truncated);
    }

    #[test]
    fn filtering_excluded_git_paths_honors_cancellation() {
        let scope = Scope::new(Exclusions::new(&["vendor".into()]).0, false);
        let cancellation = command::Cancellation::default();
        cancellation.cancel();
        assert!(matches!(
            index_git_paths(b"vendor/a\0", &scope, Path::new("/work"), &cancellation),
            Err(FileError::Listing { .. })
        ));
    }

    #[test]
    fn a_plain_search_root_never_reads_an_excluded_directory() {
        let scope = Scope::new(Exclusions::new(&["node_modules".into()]).0, false);
        let index = walk_plain(&scope, |directory| {
            assert_eq!(directory, Path::new(""));
            Ok([("source.js", false), ("node_modules", true)]
                .map(|(name, directory)| Entry {
                    path: name.into(),
                    directory,
                    unsupported: false,
                })
                .into())
        })
        .unwrap();
        assert_eq!(index.paths, [PathBuf::from("source.js")]);
    }
}
