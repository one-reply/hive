use super::{Directory, Error, MESSAGE_LIMIT, PROTOCOL_VERSION};
use crate::path_encoding as path;
use crate::{
    code_navigation::Definition,
    files::{Entry, FileError, FileIndex, Snapshot},
    host::Host,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::{self, Read},
    path::PathBuf,
};

mod snapshot;

const MAGIC: &[u8] = b"HIVE-REMOTE\n";
/// sshd's shell may print before the helper does, as before any remote tool.
pub(super) use crate::host::preamble::LIMIT as PREAMBLE_LIMIT;

#[derive(Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub(super) enum Request {
    #[cfg(any(feature = "desktop", feature = "remote-helper"))]
    Pipeline(Box<super::pipelines::Operation>),
    Browse {
        #[serde(with = "path")]
        path: PathBuf,
    },
    List {
        #[serde(with = "path")]
        root: PathBuf,
        #[serde(with = "path")]
        path: PathBuf,
    },
    Tree {
        #[serde(with = "path")]
        root: PathBuf,
        #[serde(with = "path::many")]
        expanded: Vec<PathBuf>,
    },
    Index {
        #[serde(with = "path")]
        root: PathBuf,
        #[serde(default)]
        scope: crate::files::exclusions::Scope,
    },
    Search(crate::files::content_search::WorktreeQuery),
    Read {
        #[serde(with = "path")]
        root: PathBuf,
        #[serde(with = "path")]
        path: PathBuf,
    },
    DiscardVersions {
        #[serde(with = "path")]
        root: PathBuf,
        paths: Vec<String>,
    },
    Image {
        #[serde(with = "path")]
        root: PathBuf,
        #[serde(with = "path")]
        path: PathBuf,
    },
    Save {
        #[serde(with = "path")]
        root: PathBuf,
        #[serde(with = "path")]
        path: PathBuf,
        #[serde(with = "snapshot")]
        expected: Snapshot,
        text: String,
    },
    Mutate {
        #[serde(with = "path")]
        root: PathBuf,
        #[serde(with = "path")]
        path: PathBuf,
        mutation: Mutation,
    },
    Paste {
        #[serde(with = "path")]
        root: PathBuf,
        #[serde(with = "path")]
        directory: PathBuf,
        #[serde(with = "path::many")]
        sources: Vec<PathBuf>,
    },
    Definition {
        #[serde(with = "path")]
        root: PathBuf,
        #[serde(with = "path")]
        path: PathBuf,
        text: String,
        offset: usize,
    },
}

impl Request {
    pub(super) fn is_mutation(&self) -> bool {
        #[cfg(any(feature = "desktop", feature = "remote-helper"))]
        if let Self::Pipeline(op) = self {
            return op.mutation();
        }
        matches!(
            self,
            Self::Save { .. } | Self::Mutate { .. } | Self::Paste { .. }
        )
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Mutation {
    CreateFile,
    CreateDirectory,
    Move {
        #[serde(with = "path")]
        to: PathBuf,
    },
    Delete,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub(super) enum Response {
    #[cfg(any(feature = "desktop", feature = "remote-helper"))]
    Pipeline(Result<super::pipelines::Reply, String>),
    Directory(Directory),
    Tree {
        folders: Vec<Folder>,
        errors: Vec<String>,
    },
    TreeTooLarge,
    Entries(Vec<Entry>),
    Index(FileIndex),
    Snapshot(#[serde(with = "snapshot")] Snapshot),
    Image(String),
    DiscardVersions(Vec<String>),
    Definition(Option<Definition>),
    Paths(#[serde(with = "path::many")] Vec<PathBuf>),
    Done,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Folder {
    #[serde(with = "path")]
    pub path: PathBuf,
    pub entries: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
struct Envelope<T> {
    version: u32,
    value: T,
}

pub(super) fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, Error> {
    let json = serde_json::to_vec(&Envelope {
        version: PROTOCOL_VERSION,
        value,
    })
    .map_err(protocol)?;
    if json.len() > MESSAGE_LIMIT {
        return Err(protocol("message exceeds 32 MiB"));
    }
    let mut result = Vec::with_capacity(MAGIC.len() + 4 + json.len());
    result.extend_from_slice(MAGIC);
    result.extend_from_slice(&(json.len() as u32).to_be_bytes());
    result.extend(json);
    Ok(result)
}

pub(super) fn read<T: DeserializeOwned>(reader: &mut impl Read) -> Result<T, Error> {
    let mut magic = [0; MAGIC.len()];
    reader.read_exact(&mut magic).map_err(protocol)?;
    if magic != MAGIC {
        return Err(protocol("missing message header"));
    }
    let mut size = [0; 4];
    reader.read_exact(&mut size).map_err(protocol)?;
    let size = u32::from_be_bytes(size) as usize;
    if size > MESSAGE_LIMIT {
        return Err(protocol("message exceeds 32 MiB"));
    }
    let mut bytes = vec![0; size];
    reader.read_exact(&mut bytes).map_err(protocol)?;
    let envelope: Envelope<T> = serde_json::from_slice(&bytes).map_err(protocol)?;
    if envelope.version != PROTOCOL_VERSION {
        return Err(protocol("incompatible helper; reconnect to update it"));
    }
    Ok(envelope.value)
}

pub(super) fn decode_response<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Error> {
    let start = bytes
        .windows(MAGIC.len())
        .take(PREAMBLE_LIMIT + 1)
        .position(|s| s == MAGIC)
        .ok_or_else(|| protocol("missing response header"))?;
    let mut remaining = &bytes[start..];
    let value = read(&mut remaining)?;
    if !remaining.is_empty() {
        return Err(protocol("unexpected trailing data"));
    }
    Ok(value)
}

fn protocol(error: impl std::fmt::Display) -> Error {
    Error::Protocol(error.to_string())
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum FailureKind {
    Conflict,
    NotFound,
    PermissionDenied,
    AlreadyExists,
    PartialDelete,
    Other,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Failure {
    kind: FailureKind,
    #[serde(with = "path")]
    path: PathBuf,
    message: String,
}

impl From<FileError> for Failure {
    fn from(error: FileError) -> Self {
        let message = error.to_string();
        let (kind, path) = match error {
            FileError::Conflict(path) => (FailureKind::Conflict, path),
            FileError::PartialDelete { path, .. } => (FailureKind::PartialDelete, path),
            FileError::Io { path, source, .. } => (
                match source.kind() {
                    io::ErrorKind::NotFound => FailureKind::NotFound,
                    io::ErrorKind::PermissionDenied => FailureKind::PermissionDenied,
                    io::ErrorKind::AlreadyExists => FailureKind::AlreadyExists,
                    _ => FailureKind::Other,
                },
                path,
            ),
            FileError::Unsupported { path, .. }
            | FileError::TooLarge { path, .. }
            | FileError::PartialPaste { path, .. }
            | FileError::Listing { path, .. }
            | FileError::Recovery { path, .. } => (FailureKind::Other, path),
        };
        Self {
            kind,
            path,
            message,
        }
    }
}

impl Failure {
    pub(super) fn into_file_error(self, host: &Host) -> FileError {
        if matches!(self.kind, FailureKind::Conflict) {
            return FileError::Conflict(self.path);
        }
        let kind = match self.kind {
            FailureKind::NotFound => io::ErrorKind::NotFound,
            FailureKind::PermissionDenied => io::ErrorKind::PermissionDenied,
            FailureKind::AlreadyExists => io::ErrorKind::AlreadyExists,
            _ => io::ErrorKind::Other,
        };
        let error = FileError::Io {
            operation: "access remote file",
            path: self.path.clone(),
            source: io::Error::new(kind, format!("{host}: {}", self.message)),
        };
        if matches!(self.kind, FailureKind::PartialDelete) {
            FileError::PartialDelete {
                path: self.path,
                source: Box::new(error),
            }
        } else {
            error
        }
    }
}

pub(super) fn relative(path: &std::path::Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(name) if name != ".git"))
}

pub(super) fn accepts(request: &Request, response: &Response) -> bool {
    match (request, response) {
        #[cfg(any(feature = "desktop", feature = "remote-helper"))]
        (Request::Pipeline(_), Response::Pipeline(_)) => true,
        (Request::Browse { .. }, Response::Directory(directory)) => {
            directory.path.is_absolute()
                && directory.children.len() <= 100_000
                && directory.children.iter().all(|child| {
                    child.parent() == Some(directory.path.as_path()) && child.file_name().is_some()
                })
        }
        (Request::Tree { .. }, Response::TreeTooLarge) => true,
        (Request::Tree { expanded, .. }, Response::Tree { folders, .. }) => {
            let expanded: std::collections::HashSet<_> = expanded.iter().collect();
            let mut seen = std::collections::HashSet::new();
            folders.iter().all(|f| {
                (f.path.as_os_str().is_empty() || expanded.contains(&f.path) && relative(&f.path))
                    && seen.insert(&f.path)
                    && f.entries
                        .iter()
                        .all(|e| relative(&e.path) && e.path.parent() == Some(&f.path))
            }) && seen.contains(&PathBuf::new())
        }
        (Request::List { .. }, Response::Entries(entries)) => {
            entries.iter().all(|entry| relative(&entry.path))
        }
        (Request::Index { .. }, Response::Index(index)) => {
            index.paths.len() <= 100_000 && index.paths.iter().all(|path| relative(path))
        }
        (Request::Read { .. } | Request::Save { .. }, Response::Snapshot(_)) => true,
        (Request::Image { .. }, Response::Image(_)) | (Request::Mutate { .. }, Response::Done) => {
            true
        }
        (
            Request::Paste {
                directory, sources, ..
            },
            Response::Paths(created),
        ) => {
            created.len() == sources.len()
                && created
                    .iter()
                    .all(|p| relative(p) && p.parent() == Some(directory.as_path()))
        }
        (Request::Definition { .. }, Response::Definition(definition)) => definition
            .as_ref()
            .is_none_or(|definition| relative(&definition.path)),
        _ => false,
    }
}

/// Bounded decoder for consecutive helper frames. Only the first frame may have a shell banner.
#[derive(Default)]
pub(super) struct FrameStream {
    pending: Vec<u8>,
    started: bool,
}

impl FrameStream {
    pub(super) fn push<T: DeserializeOwned>(
        &mut self,
        bytes: &[u8],
        mut consume: impl FnMut(T) -> io::Result<()>,
    ) -> io::Result<()> {
        let invalid = |message| io::Error::new(io::ErrorKind::InvalidData, message);
        self.pending.extend_from_slice(bytes);
        if !self.started {
            let at = self.pending.windows(MAGIC.len()).position(|s| s == MAGIC);
            match at {
                Some(at) if at <= PREAMBLE_LIMIT => {
                    self.pending.drain(..at);
                    self.started = true;
                }
                None if self.pending.len() < PREAMBLE_LIMIT + MAGIC.len() => return Ok(()),
                _ => return Err(invalid("missing response header")),
            }
        }
        let mut rest = self.pending.as_slice();
        let header = MAGIC.len() + 4;
        while rest.len() >= header {
            let (prefix, size) = rest[..header].split_at(MAGIC.len());
            if prefix != MAGIC {
                return Err(invalid("unexpected bytes between response frames"));
            }
            let size = u32::from_be_bytes(size.try_into().expect("a four-byte length")) as usize;
            if size > MESSAGE_LIMIT {
                return Err(invalid("response frame exceeds 32 MiB"));
            }
            let Some(frame) = rest.get(..header + size) else {
                break;
            };
            let event =
                read(&mut &frame[..]).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            consume(event)?;
            rest = &rest[frame.len()..];
        }
        let processed = self.pending.len() - rest.len();
        self.pending.drain(..processed);
        Ok(())
    }

    pub(super) fn finish(&self) -> io::Result<()> {
        if self.started && self.pending.is_empty() {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "incomplete response frame",
            ))
        }
    }
}

#[cfg(test)]
mod tests;
