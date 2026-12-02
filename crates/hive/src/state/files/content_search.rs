//! Project-wide content search: debounced, streamed in path order, cancelled when replaced.
//! Results are never refreshed behind the user's back: agents edit files constantly, and a
//! full re-scan on every change would compete with them for CPU and disk.
use super::*;
use hive_core::{
    command::Cancellation,
    files::{
        content_search::{self as engine, FileMatches, Query},
        exclusions::Scope,
    },
};

use crate::state::documents::ReplacePreview;
use gpui_kit::component::input::{Position, Rope};
use std::sync::Arc;

pub(in crate::state) fn match_location(start: Position, end: Option<Position>) -> FileLocation {
    end.map_or(FileLocation::Cursor(start), |end| {
        FileLocation::Selection(lsp_types::Range::new(start, end))
    })
}

#[derive(Clone)]
pub(crate) struct SearchBuffer {
    pub(crate) text: Rope,
    dirty: bool,
}

pub(crate) type Buffers = BTreeMap<PathBuf, SearchBuffer>;

/// Only files shown in the results need their searched text for navigation or excerpts.
pub(in crate::state) fn retain_result_buffers<'a>(
    buffers: &mut Buffers,
    paths: impl Iterator<Item = &'a Path>,
) {
    if !buffers.is_empty() {
        *buffers = paths
            .filter_map(|path| buffers.remove_entry(path))
            .collect();
    }
}

pub(crate) fn buffers(target: &Target, cx: &App) -> Buffers {
    AppState::get(cx)
        .documents
        .read(cx)
        .in_path(target, Path::new(""), cx)
        .into_iter()
        .filter_map(|doc| {
            let d = doc.read(cx);
            d.base.as_ref()?;
            Some((
                d.path.clone(),
                SearchBuffer {
                    text: d.editor.read(cx).text().clone(),
                    dirty: d.dirty,
                },
            ))
        })
        .collect()
}

/// Typing pause before a search starts; toggles, Enter and refresh start at once.
const DEBOUNCE: Duration = Duration::from_millis(150);

/// What the Files panel's search field filters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SearchMode {
    /// File names, filtering the tree.
    #[default]
    Names,
    /// File contents, replacing the tree with results.
    Content,
}

/// A content search comparison toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SearchOption {
    MatchCase,
    WholeWord,
    Regex,
}

/// Where the current content search stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum ContentStatus {
    /// Nothing to search for.
    #[default]
    Idle,
    Searching,
    Done {
        /// Results stopped at the line cap.
        truncated: bool,
        /// The worktree has more files than the index holds.
        index_truncated: bool,
    },
    Failed(String),
}

pub(crate) use engine::WorktreeSummary as Finished;

#[derive(Default)]
pub(super) struct ContentSearch {
    query: Query,
    results: Vec<FileMatches>,
    folder: Option<PathBuf>,
    buffers: Buffers,
    matched_lines: usize,
    status: ContentStatus,
    /// Results belong to an earlier query until the new run delivers its first batch, so
    /// the list does not flash empty on every keystroke.
    stale: bool,
    generation: u64,
    /// Changes when a new result set replaces the old one.
    epoch: u64,
    /// Changes whenever the results change.
    revision: u64,
    task: Option<Task<()>>,
    pub(super) pending_open: Option<Task<()>>,
    /// Editor navigation during Content search is revealed when the tree returns.
    pub(super) file_to_reveal: Option<PathBuf>,
}

impl ContentSearch {
    fn begin(&mut self) -> u64 {
        self.pending_open = None;
        self.generation += 1;
        self.status = ContentStatus::Searching;
        self.stale = true;
        self.generation
    }

    fn replace_stale(&mut self) {
        if self.stale {
            self.stale = false;
            self.results.clear();
            self.matched_lines = 0;
            self.epoch += 1;
        }
    }

    fn receive(&mut self, generation: u64, batch: Vec<FileMatches>) -> bool {
        if generation != self.generation || batch.is_empty() {
            return false;
        }
        self.replace_stale();
        self.matched_lines += batch.iter().map(|file| file.lines.len()).sum::<usize>();
        self.results.extend(batch);
        self.revision += 1;
        true
    }

    fn finish(&mut self, generation: u64, result: Result<Finished, String>) -> bool {
        if generation != self.generation {
            return false;
        }
        self.replace_stale();
        self.status = match result {
            Ok(finished) => ContentStatus::Done {
                truncated: finished.truncated,
                index_truncated: finished.index_truncated,
            },
            Err(error) => {
                tracing::warn!(%error, "content search failed");
                self.results.clear();
                self.matched_lines = 0;
                self.epoch += 1;
                ContentStatus::Failed(error)
            }
        };
        retain_result_buffers(
            &mut self.buffers,
            self.results.iter().map(|file| file.path.as_path()),
        );
        self.revision += 1;
        true
    }

    /// Drop results and any run in flight; the query and its options stay.
    fn clear(&mut self) {
        self.pending_open = None;
        self.generation += 1;
        self.task = None;
        self.buffers.clear();
        self.results.clear();
        self.matched_lines = 0;
        self.status = ContentStatus::Idle;
        self.stale = false;
        self.epoch += 1;
        self.revision += 1;
    }

    fn toggle(&mut self, option: SearchOption) {
        let flag = match option {
            SearchOption::MatchCase => &mut self.query.case_sensitive,
            SearchOption::WholeWord => &mut self.query.whole_word,
            SearchOption::Regex => &mut self.query.regex,
        };
        *flag = !*flag;
    }
}

impl Files {
    pub(crate) fn search_mode(&self) -> SearchMode {
        self.search_mode
    }

    /// The text of whichever search the field drives.
    pub(crate) fn search_text(&self) -> &str {
        match self.search_mode {
            SearchMode::Names => self.search_query(),
            SearchMode::Content => &self.content.query.text,
        }
    }

    pub(crate) fn content_folder(&self) -> Option<&Path> {
        self.content.folder.as_deref()
    }

    pub(crate) fn search_folder(&mut self, folder: Option<PathBuf>, cx: &mut Context<Self>) {
        self.set_search_mode(SearchMode::Content, cx);
        if self.content.folder != folder {
            self.content.folder = folder;
            self.rerun_content_search(cx);
        }
    }

    pub(crate) fn open_match(
        &mut self,
        file: usize,
        line: usize,
        preview: bool,
        cx: &mut Context<Self>,
    ) {
        self.content.pending_open = None;
        let Some(target) = self.target.as_ref() else {
            return;
        };
        let Some(file) = self.content.results.get(file) else {
            return;
        };
        let Some(found) = file.lines.get(line) else {
            return;
        };
        if self.content.stale {
            self.rerun_content_search(cx);
            return;
        }
        let position = match_location(Position::new(found.line, found.column), found.end);
        let current = current_text(target, &file.path, cx);
        let searched = self.content.buffers.get(&file.path);
        if searched.map(|buffer| &buffer.text) == current.as_ref() {
            self.request_open(file.path.clone(), Some(position), preview, cx);
        } else if let (None, Some(text), FileLocation::Selection(range)) =
            (searched, current, position)
        {
            // Opening a disk hit creates an editor buffer. Verify the next hit without
            // resetting the results list or requiring another click.
            self.confirm_loaded_match(file.path.clone(), text, range, preview, cx);
        } else {
            self.rerun_content_search(cx);
        }
    }

    fn confirm_loaded_match(
        &mut self,
        path: PathBuf,
        text: Rope,
        range: lsp_types::Range,
        preview: bool,
        cx: &mut Context<Self>,
    ) {
        let check_text = text.clone();
        let query = self.content.query.clone();
        let check = cx
            .background_executor()
            .spawn(async move { engine::contains_match(&check_text.to_string(), &query, range) });
        self.content.pending_open = Some(cx.spawn(async move |this, cx| {
            let confirmed = check.await.unwrap_or_else(|error| {
                tracing::warn!(%error, "could not recheck search match");
                false
            });
            let _ = this.update(cx, |this, cx| {
                if confirmed
                    && this
                        .target
                        .as_ref()
                        .and_then(|target| current_text(target, &path, cx))
                        == Some(text)
                {
                    this.request_open(path, Some(FileLocation::Selection(range)), preview, cx);
                } else {
                    this.rerun_content_search(cx);
                }
            });
        }));
    }

    /// Replace in every file of the current results, once the search has finished with
    /// nothing left out: a replace must not reach matches the user never saw listed.
    pub(crate) fn replace_preview(
        &self,
        replacement: String,
        cx: &App,
    ) -> Result<Task<Result<Arc<ReplacePreview>, String>>, String> {
        let target = self.target.clone().ok_or("Select a worktree first.")?;
        let paths = replaceable_paths(&self.content)?;
        let query = self.content.query.clone();
        let documents = AppState::get(cx).documents.read(cx);
        Ok(documents.preview_replace(target, paths, query, replacement, cx))
    }

    pub(crate) fn content_query(&self) -> &Query {
        &self.content.query
    }
    pub(crate) fn content_results(&self) -> &[FileMatches] {
        &self.content.results
    }
    pub(crate) fn content_matched_lines(&self) -> usize {
        self.content.matched_lines
    }
    pub(crate) fn content_epoch(&self) -> u64 {
        self.content.epoch
    }
    pub(crate) fn content_revision(&self) -> u64 {
        self.content.revision
    }
    pub(crate) fn content_status(&self) -> ContentStatus {
        self.content.status.clone()
    }

    /// Show the selected search with its existing query and results.
    pub(crate) fn set_search_mode(&mut self, mode: SearchMode, cx: &mut Context<Self>) {
        if self.destination_for.is_some() || self.search_mode == mode {
            return;
        }
        self.content.pending_open = None;
        self.search_mode = mode;
        if mode == SearchMode::Names
            && let Some(path) = self.content.file_to_reveal.take()
            && self.settings.auto_reveal
        {
            self.follow_file(path, cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn set_search_text(
        &mut self,
        mode: SearchMode,
        text: String,
        cx: &mut Context<Self>,
    ) {
        match mode {
            SearchMode::Names => self.set_search_query(text, cx),
            SearchMode::Content if self.content.query.text != text => {
                self.content.query.text = text;
                self.start_content_search(DEBOUNCE, cx);
            }
            SearchMode::Content => {}
        }
    }

    pub(crate) fn toggle_search_option(&mut self, option: SearchOption, cx: &mut Context<Self>) {
        self.content.toggle(option);
        if self.search_mode == SearchMode::Content {
            self.start_content_search(Duration::ZERO, cx);
        }
        cx.notify();
    }

    /// Search again now, picking up files changed since the last run.
    pub(crate) fn rerun_content_search(&mut self, cx: &mut Context<Self>) {
        if self.search_mode == SearchMode::Content {
            self.start_content_search(Duration::ZERO, cx);
        }
    }

    /// A new search scope changes which files the kept results may come from, in either mode.
    pub(super) fn restart_content_search(&mut self, cx: &mut Context<Self>) {
        if !self.content.query.text.is_empty() {
            self.start_content_search(Duration::ZERO, cx);
        }
    }

    fn start_content_search(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let target = self.target.clone();
        let Some(target) = target.filter(|_| !self.content.query.text.is_empty()) else {
            self.content.clear();
            cx.notify();
            return;
        };
        let generation = self.content.begin();
        let query = self.content.query.clone();
        let folder = self.content.folder.clone();
        let scope = Scope::from(&self.settings);
        self.content.buffers = buffers(&target, cx);
        let sources = self.content.buffers.clone();
        self.content.task = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let (sender, receiver) = async_channel::unbounded();
            let executor = cx.background_executor().clone();
            // Dropping this task drops `work`, whose guard cancels the scan's workers.
            let work = cx.background_executor().spawn(crate::state::file_io::run(
                executor,
                move |cancellation| {
                    run(
                        &target,
                        &query,
                        folder.as_deref(),
                        &sources,
                        &scope,
                        cancellation,
                        |file| {
                            let _ = sender.try_send(file);
                        },
                    )
                },
            ));
            while let Ok(file) = receiver.recv().await {
                let mut batch = vec![file];
                batch.extend(std::iter::from_fn(|| receiver.try_recv().ok()));
                let delivered = this.update(cx, |this, cx| {
                    if this.content.receive(generation, batch) {
                        cx.notify();
                    }
                });
                if delivered.is_err() {
                    return;
                }
            }
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.content.finish(generation, result) {
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }
}

fn replaceable_paths(search: &ContentSearch) -> Result<Vec<PathBuf>, String> {
    match search.status {
        ContentStatus::Done {
            truncated: false, ..
        } if !search.stale => {}
        ContentStatus::Done {
            truncated: true, ..
        } => {
            return Err("Too many matches to replace at once. Narrow the search first.".into());
        }
        _ => return Err("Wait for the search to finish, then replace.".into()),
    }
    if search.results.is_empty() {
        return Err("Nothing to replace.".into());
    }
    Ok(search
        .results
        .iter()
        .map(|file| file.path.clone())
        .collect())
}

/// Blocking: list the worktree afresh, so files agents just created are searched too.
pub(crate) fn run(
    target: &Target,
    query: &Query,
    folder: Option<&Path>,
    buffers: &Buffers,
    scope: &Scope,
    cancellation: &Cancellation,
    emit: impl FnMut(FileMatches),
) -> Result<Finished, String> {
    engine::WorktreeQuery {
        root: target.path.clone(),
        folder: folder.unwrap_or(Path::new("")).into(),
        query: query.clone(),
        scope: scope.clone(),
        buffers: buffers
            .iter()
            .map(|(path, b)| engine::BufferPath {
                path: path.clone(),
                dirty: b.dirty,
            })
            .collect(),
    }
    .run(
        &target.host,
        cancellation,
        |path| buffers.get(path).map(|b| b.text.to_string()),
        emit,
    )
    .map_err(|error| error.to_string())
}

/// A hit on an open file must still describe the version the user will see.
pub(crate) fn snapshot_current(target: &Target, path: &Path, sources: &Buffers, cx: &App) -> bool {
    sources.get(path).map(|buffer| &buffer.text) == current_text(target, path, cx).as_ref()
}

fn current_text(target: &Target, path: &Path, cx: &App) -> Option<Rope> {
    let documents = AppState::get(cx).documents.read(cx);
    let current = documents
        .in_path(target, path, cx)
        .into_iter()
        .find(|d| d.read(cx).path == path);
    current.as_ref().and_then(|doc| {
        let d = doc.read(cx);
        d.base.as_ref().map(|_| d.editor.read(cx).text().clone())
    })
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(in crate::state) use tests::{Fixture as WorktreeFixture, sample_buffers};
