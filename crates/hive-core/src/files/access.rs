//! File access with explicit cancellation owned by the caller's background task.
use super::{Entry, FileError, FileIndex, Snapshot};
use crate::{command::Cancellation, host::Host};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A borrowed host and cancellation token for one sequence of filesystem operations.
pub struct Access<'a> {
    host: &'a Host,
    cancellation: &'a Cancellation,
}
impl<'a> Access<'a> {
    /// Bind operations to a host and the lifetime of their owning task.
    pub fn new(host: &'a Host, cancellation: &'a Cancellation) -> Self {
        Self { host, cancellation }
    }
    /// Read one text snapshot.
    pub fn read(&self, root: &Path, path: &Path) -> Result<Snapshot, FileError> {
        self.read_snapshot(root, path, None)
    }

    /// Read one text snapshot, sharing its previous storage if the local disk bytes still match.
    pub fn read_snapshot(
        &self,
        root: &Path,
        path: &Path,
        previous: Option<&Snapshot>,
    ) -> Result<Snapshot, FileError> {
        if self.host.is_local() {
            let path = super::resolve(self.host, root, path)?;
            super::read_path(&path, previous)
        } else {
            crate::remote::read(self.host, root, path, self.cancellation)
        }
    }
    /// Read encoded image bytes for local decoding.
    pub fn image(&self, root: &Path, path: &Path) -> Result<Vec<u8>, FileError> {
        if self.host.is_local() {
            super::images::read(self.host, root, path)
        } else {
            crate::remote::image(self.host, root, path, self.cancellation)
        }
    }

    /// Read the current encoded image, reusing the previous allocation when its bytes match.
    pub fn image_snapshot(
        &self,
        root: &Path,
        path: &Path,
        previous: Option<Arc<[u8]>>,
    ) -> Result<Arc<[u8]>, FileError> {
        let Some(previous) = previous else {
            return self.image(root, path).map(Arc::from);
        };
        if self.host.is_local() {
            return Ok(
                match super::images::read_local(self.host, root, path, Some(&previous))? {
                    Cow::Borrowed(_) => previous,
                    Cow::Owned(bytes) => Arc::from(bytes),
                },
            );
        }
        let bytes = self.image(root, path)?;
        Ok(if *previous == *bytes {
            previous
        } else {
            Arc::from(bytes)
        })
    }
    /// List a directory without following symlinks.
    pub fn list_directory(&self, root: &Path, path: &Path) -> Result<Vec<Entry>, FileError> {
        if self.host.is_local() {
            super::list_directory(self.host, root, path)
        } else {
            crate::remote::list_directory(self.host, root, path, self.cancellation)
        }
    }
    /// Re-list the visible tree in one remote round trip. Exceptionally large results are
    /// read per directory so the ordinary per-message memory limit still applies.
    pub fn open_directories(
        &self,
        root: &Path,
        expanded: &std::collections::HashSet<PathBuf>,
    ) -> Result<super::open_directories::Listed<String>, FileError> {
        if !self.host.is_local()
            && !expanded.is_empty()
            && let Some(listed) = crate::remote::tree(self.host, root, expanded, self.cancellation)?
        {
            return Ok(listed);
        }
        let listed = super::open_directories::read(expanded, |p| self.list_directory(root, p))?;
        Ok(super::open_directories::Listed {
            directories: listed.directories,
            failures: listed.failures.into_iter().map(|e| e.to_string()).collect(),
        })
    }

    /// Index files for search.
    pub fn list_files(&self, root: &Path) -> Result<FileIndex, FileError> {
        if self.host.is_local() {
            super::list_files(self.host, root, self.cancellation)
        } else {
            crate::remote::list_files(self.host, root, self.cancellation)
        }
    }
    pub(super) fn scoped_index(
        &self,
        root: &Path,
        scope: &super::exclusions::Scope,
    ) -> Result<FileIndex, FileError> {
        if self.host.is_local() {
            super::listing::list_local(self.host, root, self.cancellation, scope)
        } else {
            crate::remote::search_index(self.host, root, scope.clone(), self.cancellation)
        }
    }

    /// Add Git-ignored files to an index for search, local worktrees only; see
    /// [`super::add_ignored_files`].
    pub fn add_ignored_files(
        &self,
        root: &Path,
        index: &mut FileIndex,
        skip: impl Fn(&Path) -> bool,
    ) -> Result<(), FileError> {
        super::add_ignored_files(self.host, root, index, skip, self.cancellation)
    }
    /// Save conditionally against the last accepted snapshot.
    pub fn save(
        &self,
        root: &Path,
        path: &Path,
        expected: &Snapshot,
        text: &str,
    ) -> Result<Snapshot, FileError> {
        if self.host.is_local() {
            super::save(self.host, root, path, expected, text)
        } else {
            crate::remote::save(self.host, root, path, expected, text, self.cancellation)
        }
    }
    /// Create a file without overwriting any entry.
    pub fn create_file(&self, root: &Path, path: &Path) -> Result<(), FileError> {
        if self.host.is_local() {
            super::create_file(self.host, root, path)
        } else {
            crate::remote::mutate(
                self.host,
                root,
                path,
                crate::remote::Mutation::CreateFile,
                self.cancellation,
            )
        }
    }
    /// Create a new directory without overwriting any entry.
    pub fn create_directory(&self, root: &Path, path: &Path) -> Result<(), FileError> {
        if self.host.is_local() {
            super::create_directory(self.host, root, path)
        } else {
            crate::remote::mutate(
                self.host,
                root,
                path,
                crate::remote::Mutation::CreateDirectory,
                self.cancellation,
            )
        }
    }
    /// Delete an entry with the shared symlink and partial-delete rules.
    pub fn delete_entry(&self, root: &Path, path: &Path) -> Result<(), FileError> {
        if self.host.is_local() {
            super::delete_entry(self.host, root, path)
        } else {
            crate::remote::mutate(
                self.host,
                root,
                path,
                crate::remote::Mutation::Delete,
                self.cancellation,
            )
        }
    }
    /// Copy entries from this Mac into a worktree folder without replacing anything; see
    /// [`super::paste_entries`]. SSH copies are streamed to the host.
    pub fn paste(
        &self,
        root: &Path,
        directory: &Path,
        sources: &[PathBuf],
    ) -> Result<Vec<PathBuf>, FileError> {
        super::paste_entries(self.host, root, directory, sources, self.cancellation)
    }
    /// Move without overwriting the destination.
    pub fn move_entry(&self, root: &Path, path: &Path, to: &Path) -> Result<(), FileError> {
        if self.host.is_local() {
            super::move_entry(self.host, root, path, to)
        } else {
            crate::remote::mutate(
                self.host,
                root,
                path,
                crate::remote::Mutation::Move { to: to.into() },
                self.cancellation,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancellation_reaches_every_remote_file_operation_before_spawning() {
        let host = Host::Ssh {
            target: "cancelled-test-host".into(),
        };
        let cancellation = Cancellation::default();
        cancellation.cancel();
        let access = Access::new(&host, &cancellation);
        let root = Path::new("/unused");
        let path = Path::new("a");
        let base = Snapshot::parse(path, b"base").unwrap();
        let results = [
            access.read(root, path).map(|_| ()),
            access.image(root, path).map(|_| ()),
            access.list_directory(root, path).map(|_| ()),
            access.list_files(root).map(|_| ()),
            access.save(root, path, &base, "new").map(|_| ()),
            access.create_file(root, path),
            access.create_directory(root, path),
            access.move_entry(root, path, Path::new("b")),
            access.delete_entry(root, path),
        ];
        for result in results {
            assert!(result.unwrap_err().to_string().contains("cancelled"));
        }
    }
}
