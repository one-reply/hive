//! One worktree query, including the paths whose editor snapshots supersede disk contents.
use super::{Error, FileMatches, Query, search_with_buffers};
use crate::{
    command::Cancellation,
    files::{Access, FileIndex, exclusions::Scope},
    host::Host,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// An open document whose visible text belongs to this search.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BufferPath {
    /// Worktree-relative source path.
    #[serde(with = "crate::path_encoding")]
    pub path: PathBuf,
    /// An unsaved draft participates even when absent from the file index.
    pub dirty: bool,
}

/// An immutable description of a search on the machine owning the worktree.
/// Buffer contents stay with the caller, including when that machine is remote.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorktreeQuery {
    /// Absolute worktree directory on its host.
    #[serde(with = "crate::path_encoding")]
    pub root: PathBuf,
    /// Relative folder scope, empty for the entire worktree.
    #[serde(with = "crate::path_encoding")]
    pub folder: PathBuf,
    /// The text and match options the user selected.
    pub query: Query,
    /// Git ignore and glob exclusion settings.
    pub scope: Scope,
    /// Open snapshots that take precedence over disk.
    pub buffers: Vec<BufferPath>,
}

/// Whether the user must narrow the query to see more files or matching lines.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeSummary {
    /// More matching lines exist than fit in the results.
    pub truncated: bool,
    /// The file index reached its limit.
    pub index_truncated: bool,
}

impl WorktreeQuery {
    pub(crate) fn index(&self, cancellation: &Cancellation) -> Result<FileIndex, Error> {
        let mut index = self
            .scope
            .list(&Access::new(&Host::Local, cancellation), &self.root)?;
        index.paths.extend(
            self.buffers
                .iter()
                .filter(|b| b.dirty)
                .map(|b| b.path.clone()),
        );
        index
            .paths
            .retain(|p| p.starts_with(&self.folder) && !self.scope.excludes(p));
        index.paths.sort();
        index.paths.dedup();
        Ok(index)
    }

    /// Search this host and stream matching files in path order, reading open text on demand.
    pub fn run(
        self,
        host: &Host,
        cancellation: &Cancellation,
        buffer: impl Fn(&Path) -> Option<String> + Sync,
        emit: impl FnMut(FileMatches),
    ) -> Result<WorktreeSummary, Error> {
        if !host.is_local() {
            return crate::remote::search::run(host, self, cancellation, buffer, emit);
        }
        let index = self.index(cancellation)?;
        let summary = search_with_buffers(
            &self.root,
            &index.paths,
            &self.query,
            cancellation,
            buffer,
            emit,
        )?;
        Ok(WorktreeSummary {
            truncated: summary.truncated,
            index_truncated: index.truncated,
        })
    }
}
