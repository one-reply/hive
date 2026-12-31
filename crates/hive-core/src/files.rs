//! Bounded local document IO. Call these blocking operations off the UI thread.
mod access;
pub use access::Access;

use crate::host::Host;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub mod content_search;
pub mod decorations;
pub mod excerpts;
pub mod exclusions;
pub mod images;
mod language;
mod listing;
#[cfg(any(feature = "desktop", feature = "remote-helper"))]
pub(crate) use mutations::{delete_directory, ensure_directory};
pub(crate) use mutations::{discard_versions, transfer};
mod mutations;
pub mod open_directories;
#[cfg(feature = "desktop")]
pub mod tree;
pub use mutations::{
    create_directory, create_file, delete_entry, entry_path, move_entry, name_taken, paste_entries,
    paste_entries_from, paste_name, relocated_path,
};
pub mod location;
pub mod markdown;
pub mod recovery;
#[cfg(feature = "desktop")]
pub mod search;
pub(crate) use language::lowercase_extension;
pub use language::{editor_language, is_dockerfile};
pub use listing::{Entry, FileIndex, add_ignored_files, list_directory, list_files};

/// Largest document accepted by the editor.
pub const MAX_FILE_BYTES: usize = 1024 * 1024;
static NEXT_TEMPORARY: AtomicU64 = AtomicU64::new(0);

/// A file operation that failed without consuming the editor's draft.
#[derive(Debug, thiserror::Error)]
pub enum FileError {
    /// Recursive removal stopped after deleting some entries.
    #[error(
        "Could not completely delete {path}: {source}. Some entries may already have been deleted; refresh to inspect the remaining files."
    )]
    PartialDelete {
        /// Requested root of the removal.
        path: PathBuf,
        /// First filesystem error encountered.
        #[source]
        source: Box<FileError>,
    },
    /// Pasting stopped after some of the entries were copied; those stay in place.
    #[error("Pasted {pasted} of {total} items into {path}, then stopped. {source}")]
    PartialPaste {
        /// Folder the entries were pasted into.
        path: PathBuf,
        /// Entries copied completely before the failure.
        pasted: usize,
        /// Entries requested.
        total: usize,
        /// Failure of the first entry that could not be copied.
        #[source]
        source: Box<FileError>,
    },
    /// Filesystem failure with the operation and affected path.
    #[error("Cannot {operation} {path}: {source}")]
    Io {
        /// Attempted operation.
        operation: &'static str,
        /// Affected path.
        path: PathBuf,
        /// Operating system error.
        #[source]
        source: std::io::Error,
    },
    /// An unsupported document or path.
    #[error("Cannot edit {path}: {reason}")]
    Unsupported {
        /// Requested path.
        path: PathBuf,
        /// User-facing explanation.
        reason: &'static str,
    },
    /// The encoded output cannot be saved as an editor document.
    #[error(
        "Cannot save {path}: {bytes} bytes after encoding exceeds the {MAX_FILE_BYTES}-byte limit"
    )]
    TooLarge {
        /// Worktree file that would exceed the limit.
        path: PathBuf,
        /// Size including BOM and original line endings.
        bytes: usize,
    },
    /// Another writer changed the document since it was read.
    #[error("{0} changed on disk. Compare the versions before saving.")]
    Conflict(PathBuf),
    /// File discovery could not finish.
    #[error("Cannot list files in {path}: {message}")]
    Listing {
        /// Worktree being searched.
        path: PathBuf,
        /// Command or traversal failure.
        message: String,
    },
    /// Recovery data could not be decoded safely.
    #[error("Invalid recovery record {path}: {message}")]
    Recovery {
        /// Recovery record on disk.
        path: PathBuf,
        /// Validation failure.
        message: String,
    },
}

pub(super) fn io_error(operation: &'static str, path: &Path, source: std::io::Error) -> FileError {
    FileError::Io {
        operation,
        path: path.into(),
        source,
    }
}

pub(super) fn unsupported(path: &Path, reason: &'static str) -> FileError {
    FileError::Unsupported {
        path: path.into(),
        reason,
    }
}

/// Exact bytes of the last disk version, including BOM and line endings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Snapshot {
    raw: Arc<str>,
    #[serde(skip)]
    crlf: usize,
}

impl<'de> Deserialize<'de> for Snapshot {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Encoded {
            raw: String,
        }
        let encoded = Encoded::deserialize(deserializer)?;
        Self::parse(Path::new("snapshot"), encoded.raw.as_bytes()).map_err(serde::de::Error::custom)
    }
}

// Mixed endings stay literal. A CR before a CRLF would fold into that CRLF on save.
fn uniform_crlf_count(raw: &str) -> usize {
    if !raw.contains('\r') {
        return 0;
    }
    let mut count = 0;
    for (i, _) in raw.match_indices('\n') {
        let prefix = &raw[..i];
        if !prefix.ends_with('\r') || prefix.ends_with("\r\r") {
            return 0;
        }
        count += 1;
    }
    count
}

fn editor_text(raw: &str, crlf: usize) -> Cow<'_, str> {
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    if crlf > 0 {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

impl Snapshot {
    pub(crate) fn bytes(&self) -> &[u8] {
        self.raw.as_bytes()
    }

    /// Parse bounded UTF-8 source bytes, preserving their exact disk representation.
    pub fn parse(path: &Path, bytes: &[u8]) -> Result<Self, FileError> {
        let raw = document_text(path, bytes)?;
        Ok(Self {
            raw: Arc::from(raw),
            crlf: uniform_crlf_count(raw),
        })
    }

    /// Text presented to the editor; uniform CRLF documents use LF internally.
    pub fn text(&self) -> String {
        editor_text(&self.raw, self.crlf).into_owned()
    }

    /// Encode editor text using this document's original BOM and newline convention.
    pub fn encode(&self, text: &str) -> String {
        let mut encoded = if self.crlf > 0 {
            text.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            text.to_owned()
        };
        if self.raw.starts_with('\u{feff}') {
            encoded.insert(0, '\u{feff}');
        }
        encoded
    }

    /// Check a proposed edit against the same encoded size and text limits as Save.
    pub fn encode_for_save(&self, path: &Path, text: &str) -> Result<String, FileError> {
        let raw = self.encode(text);
        if raw.len() > MAX_FILE_BYTES {
            return Err(FileError::TooLarge {
                path: path.into(),
                bytes: raw.len(),
            });
        }
        if raw.contains('\0') {
            return Err(unsupported(path, "the edited text contains a NUL byte"));
        }
        Ok(raw)
    }

    /// Whether the editor contains the saved version, including after Undo.
    pub fn matches(&self, text: &str) -> bool {
        self.matches_chunks(text.len(), std::iter::once(text))
    }

    /// Compare a UTF-8 buffer with this snapshot without flattening the editor's rope.
    /// `len` is the buffer length in bytes before encoding.
    pub fn matches_chunks<'a>(
        &self,
        len: usize,
        chunks: impl Iterator<Item = &'a str> + Clone,
    ) -> bool {
        let mut saved = self.raw.strip_prefix('\u{feff}').unwrap_or(&self.raw);
        let normalized = saved.len() - self.crlf;
        if len < normalized || len > saved.len() {
            return false;
        }
        // Only pasted CRLF pairs can make an equivalent buffer longer than normalized text.
        if len > normalized && !chunks.clone().any(|chunk| chunk.contains('\r')) {
            return false;
        }
        for mut chunk in chunks {
            if self.crlf > 0 {
                while let Some((line, tail)) = chunk.split_once('\n') {
                    // A pasted CR may already be included in this line or the previous chunk.
                    let Some(rest) = saved
                        .strip_prefix(line)
                        .and_then(|s| s.strip_prefix("\r\n").or_else(|| s.strip_prefix('\n')))
                    else {
                        return false;
                    };
                    saved = rest;
                    chunk = tail;
                }
            }
            let Some(rest) = saved.strip_prefix(chunk) else {
                return false;
            };
            saved = rest;
        }
        saved.is_empty()
    }
}

/// The editor's document rule: at most 1 MiB, no NUL bytes, valid UTF-8.
pub(super) fn document_text<'a>(path: &Path, bytes: &'a [u8]) -> Result<&'a str, FileError> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(unsupported(
            path,
            "files larger than 1 MiB are not supported in Code",
        ));
    }
    if bytes.contains(&0) {
        return Err(unsupported(path, "binary files are not supported"));
    }
    std::str::from_utf8(bytes).map_err(|_| unsupported(path, "the file is not UTF-8"))
}

/// Reject paths outside a worktree, Git internals, symlinks and remote hosts.
pub fn resolve(host: &Host, root: &Path, relative: &Path) -> Result<PathBuf, FileError> {
    if host != &Host::Local {
        return Err(unsupported(root, "remote editing is not supported yet"));
    }
    if !root.is_absolute() || !stays_inside(relative) {
        return Err(outside_worktree(relative));
    }
    let root = fs::canonicalize(root).map_err(|e| io_error("resolve worktree", root, e))?;
    resolve_within(&root, relative)
}

fn stays_inside(relative: &Path) -> bool {
    relative
        .components()
        .all(|part| matches!(part, Component::Normal(name) if safe_name(name)))
}

fn safe_name(name: &OsStr) -> bool {
    Path::new(name).file_name() == Some(name)
        && !name.as_encoded_bytes().contains(&0)
        && !name.eq_ignore_ascii_case(".git")
}

fn outside_worktree(relative: &Path) -> FileError {
    unsupported(relative, "the path must stay inside the selected worktree")
}

/// `resolve` against an already canonical local root, for callers that check many paths.
pub(super) fn resolve_within(root: &Path, relative: &Path) -> Result<PathBuf, FileError> {
    if !stays_inside(relative) {
        return Err(outside_worktree(relative));
    }
    let mut path = root.to_path_buf();
    for part in relative.components() {
        path.push(part);
        let metadata = fs::symlink_metadata(&path).map_err(|e| io_error("inspect", &path, e))?;
        if metadata.file_type().is_symlink() {
            return Err(unsupported(&path, "symbolic links are not editable"));
        }
    }
    Ok(path)
}

/// Read a regular UTF-8 document without lossy decoding or unbounded allocation.
pub fn read(host: &Host, root: &Path, relative: &Path) -> Result<Snapshot, FileError> {
    Access::new(host, &crate::command::Cancellation::default()).read(root, relative)
}

fn read_path(path: &Path, previous: Option<&Snapshot>) -> Result<Snapshot, FileError> {
    let bytes = read_bytes_reusing(
        path,
        MAX_FILE_BYTES,
        "files larger than 1 MiB are not supported",
        previous.map(Snapshot::bytes),
    )?;
    match (bytes, previous) {
        (Cow::Borrowed(_), Some(previous)) => Ok(previous.clone()),
        (bytes, _) => Snapshot::parse(path, &bytes),
    }
}

pub(super) fn read_bytes(
    path: &Path,
    limit: usize,
    limit_message: &'static str,
) -> Result<Vec<u8>, FileError> {
    read_bytes_reusing(path, limit, limit_message, None).map(Cow::into_owned)
}

fn read_bytes_reusing<'a>(
    path: &Path,
    limit: usize,
    limit_message: &'static str,
    previous: Option<&'a [u8]>,
) -> Result<Cow<'a, [u8]>, FileError> {
    let metadata = fs::symlink_metadata(path).map_err(|e| io_error("inspect", path, e))?;
    if !metadata.is_file() {
        return Err(unsupported(path, "only regular files are supported"));
    }
    if metadata.len() > limit as u64 {
        return Err(unsupported(path, limit_message));
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| io_error("open", path, e))?;
    if !file
        .metadata()
        .map_err(|e| io_error("inspect", path, e))?
        .is_file()
    {
        return Err(unsupported(path, "only regular files are supported"));
    }
    let mut reader = file.take((limit + 1) as u64);
    let bytes = if let Some(previous) = previous {
        compare_read(&mut reader, previous)
    } else {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).map(|_| Cow::Owned(bytes))
    }
    .map_err(|e| io_error("read", path, e))?;
    if bytes.len() > limit {
        return Err(unsupported(path, limit_message));
    }
    Ok(bytes)
}

/// Keep the matched prefix in the old snapshot until the first different byte or EOF.
fn compare_read<'a>(reader: &mut impl Read, previous: &'a [u8]) -> std::io::Result<Cow<'a, [u8]>> {
    let mut chunk = [0; 32 * 1024];
    let mut matched = 0;
    loop {
        let count = match reader.read(&mut chunk) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if count == 0 {
            return Ok(if matched == previous.len() {
                Cow::Borrowed(previous)
            } else {
                Cow::Owned(previous[..matched].to_vec())
            });
        }
        if !previous[matched..].starts_with(&chunk[..count]) {
            let mut changed = Vec::with_capacity(matched + count);
            changed.extend_from_slice(&previous[..matched]);
            changed.extend_from_slice(&chunk[..count]);
            reader.read_to_end(&mut changed)?;
            return Ok(Cow::Owned(changed));
        }
        matched += count;
    }
}

/// Save only if the on-disk version still equals `expected`; never recreate a missing file.
pub fn save(
    host: &Host,
    root: &Path,
    relative: &Path,
    expected: &Snapshot,
    text: &str,
) -> Result<Snapshot, FileError> {
    if !host.is_local() {
        return crate::remote::save(
            host,
            root,
            relative,
            expected,
            text,
            &crate::command::Cancellation::default(),
        );
    }
    let path = resolve(host, root, relative)?;
    let raw = expected.encode_for_save(&path, text)?;
    if read_path(&path, Some(expected))? != *expected {
        return Err(FileError::Conflict(path));
    }
    if raw.as_bytes() == expected.bytes() {
        return Ok(expected.clone());
    }
    let metadata = fs::metadata(&path).map_err(|e| io_error("read permissions", &path, e))?;
    if metadata.permissions().readonly() {
        return Err(unsupported(&path, "the file is read-only"));
    }
    atomic_write(&path, raw.as_bytes(), Some(metadata.permissions()), || {
        if resolve(host, root, relative)? != path || read_path(&path, Some(expected))? != *expected
        {
            return Err(FileError::Conflict(path.clone()));
        }
        Ok(())
    })?;
    Ok(Snapshot {
        crlf: uniform_crlf_count(&raw),
        raw: raw.into(),
    })
}

pub(super) fn atomic_write(
    path: &Path,
    bytes: &[u8],
    permissions: Option<fs::Permissions>,
    check: impl FnOnce() -> Result<(), FileError>,
) -> Result<(), FileError> {
    let dir = path
        .parent()
        .ok_or_else(|| unsupported(path, "missing parent directory"))?;
    let (temporary, mut file) = loop {
        let sequence = NEXT_TEMPORARY.fetch_add(1, Ordering::Relaxed);
        let temporary = dir.join(format!(".hive-write-{}-{sequence}.tmp", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
        {
            Ok(file) => break (temporary, file),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(io_error("create temporary file", &temporary, error)),
        }
    };
    let result = (|| {
        file.write_all(bytes)
            .map_err(|e| io_error("write", &temporary, e))?;
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)
                .map_err(|e| io_error("preserve permissions", &temporary, e))?;
        }
        file.sync_all()
            .map_err(|e| io_error("sync", &temporary, e))?;
        // shortcut: external CLI writers do not share a lock; the final check narrows, but
        // cannot eliminate, the race before rename. Upgrade with a cooperating filesystem service.
        check()?;
        fs::rename(&temporary, path).map_err(|e| io_error("replace", path, e))?;
        File::open(dir)
            .and_then(|f| f.sync_all())
            .map_err(|e| io_error("sync directory", dir, e))
    })();
    if result.is_err()
        && let Err(error) = fs::remove_file(&temporary)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(?temporary, %error, "could not remove temporary document");
    }
    result
}

#[cfg(test)]
mod tests;
