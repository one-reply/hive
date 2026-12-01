use crate::state::files::content_search;
use crate::{
    app::AppState,
    state::documents::{Document, DocumentEvent, OpenFile},
};
use gpui_kit::{
    component::{
        ActiveTheme as _, Theme,
        input::{Position, Rope, RopeExt as _},
    },
    *,
};
use hive_core::{
    files::{
        self,
        content_search::Matcher,
        excerpts::{self, File, Hit},
        exclusions::Exclusions,
    },
    projects::Target,
};
use std::{collections::HashMap, ops::Range, path::Path};

mod display;
mod query;
mod source;
pub(crate) use display::{Entry, FileEntry, LineEntry, LineText, Tally};
pub(crate) use query::Query;
use source::Source;
const CACHE_FILES: usize = 32;
const READERS: usize = 4;
/// Longest line drawn; past this a minified file is still one readable row.
const MAX_LINE_CHARS: usize = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub file: usize,
    pub line: Option<u32>,
}

pub(crate) struct Excerpts {
    pub target: Target,
    query: Query,
    /// Marks every match on a result line of a text search.
    matcher: Option<Matcher>,
    buffers: content_search::Buffers,
    /// What a text search leaves out, read from the settings with its buffers.
    exclusions: Exclusions,
    pub files: Vec<File>,
    pub rows: Vec<Row>,
    pub loading: bool,
    pub stale: bool,
    pub truncated: bool,
    pub error: Option<String>,
    cache: HashMap<usize, Result<Source, String>>,
    visible: Vec<usize>,
    line_counts: HashMap<usize, u32>,
    reads: HashMap<usize, Task<()>>,
    _query: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Excerpts {
    pub(crate) fn new(query: Query, target: Target, cx: &mut Context<Self>) -> Self {
        let documents = AppState::get(cx).documents.clone();
        let git = AppState::get(cx).git.clone();
        let mut subscriptions = vec![
            cx.subscribe(&documents, |this, _, event, cx| {
                let target = match event {
                    DocumentEvent::Edited(file) => &file.target,
                    DocumentEvent::Changed(t)
                    | DocumentEvent::Saved(t)
                    | DocumentEvent::Deleted(t, _) => t,
                    _ => return,
                };
                if *target == this.target && !this.stale {
                    this.stale = true;
                    cx.notify();
                }
            }),
            // A theme switch recolors the shown files from the text already read.
            cx.observe_global::<Theme>(|this, cx| this.start_reads(cx)),
            cx.observe(&git, |this, git, cx| {
                // A snapshot never silently replaces the code the user is reviewing.
                if git.read(cx).target.as_ref() == Some(&this.target)
                    && !this.loading
                    && !this.stale
                {
                    this.stale = true;
                    cx.notify();
                }
            }),
        ];
        if matches!(query, Query::Problems) {
            for session in documents.read(cx).problem_sessions(&target) {
                subscriptions.push(cx.observe(&session, |this, _, cx| {
                    if !this.loading && !this.stale {
                        this.stale = true;
                        cx.notify();
                    }
                }));
            }
        }
        let mut this = Self::empty(query, target, subscriptions);
        this.refresh(cx);
        this
    }

    fn empty(query: Query, target: Target, subscriptions: Vec<Subscription>) -> Self {
        let matcher = match &query {
            Query::Content(query, _) => Matcher::new(query).ok(),
            Query::References(_) | Query::Problems => None,
        };
        Self {
            target,
            query,
            matcher,
            buffers: Default::default(),
            exclusions: Exclusions::default(),
            files: Vec::new(),
            rows: Vec::new(),
            loading: false,
            stale: false,
            truncated: false,
            error: None,
            cache: HashMap::new(),
            visible: Vec::new(),
            line_counts: HashMap::new(),
            reads: HashMap::new(),
            _query: None,
            _subscriptions: subscriptions,
        }
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.reads.clear();
        self.cache.clear();
        self.line_counts.clear();
        self.visible.clear();
        self.files.clear();
        self.rows.clear();
        self.error = None;
        self.stale = false;
        self.loading = true;
        if matches!(self.query, Query::Content(..)) {
            self.buffers = content_search::buffers(&self.target, cx);
            let files = &AppState::get(cx).store.read(cx).state.settings.files;
            self.exclusions = Exclusions::new(&files.search_exclude).0;
        }
        self.run_query(cx);
        cx.notify();
    }

    fn run_query(&mut self, cx: &mut Context<Self>) {
        let query = self
            .query
            .run(&self.target, &self.buffers, &self.exclusions, cx);
        self._query = Some(cx.spawn(async move |this, cx| {
            let result = query.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok((hits, limited)) => {
                        let (files, truncated) = excerpts::group(hits);
                        this.files = files;
                        this.truncated = truncated || limited;
                        this.rebuild_rows();
                    }
                    Err(error) => {
                        tracing::warn!(%error, "excerpt query failed");
                        this.error = Some(error);
                    }
                }
                content_search::retain_result_buffers(
                    &mut this.buffers,
                    this.files
                        .iter()
                        .filter_map(|file| file.path.strip_prefix(&this.target.path).ok()),
                );
                cx.notify();
            });
        }));
    }

    fn rebuild_rows(&mut self) {
        self.rows = self
            .files
            .iter()
            .enumerate()
            .flat_map(|(file, source)| {
                let lines = self.line_counts.get(&file).copied();
                file_rows(source, file, lines)
            })
            .collect();
    }

    pub(crate) fn load_visible(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        self.visible = self
            .rows
            .get(range)
            .unwrap_or_default()
            .iter()
            .map(|row| row.file)
            .collect();
        self.visible.dedup();
        self.start_reads(cx);
    }

    fn start_reads(&mut self, cx: &mut Context<Self>) {
        let theme = cx.theme().highlight_theme.clone();
        for index in self.visible.clone() {
            if self.reads.len() >= READERS {
                break;
            }
            let read = match self.cache.get(&index) {
                Some(Ok(source)) if source.is_styled_with(&theme) => continue,
                Some(Err(_)) => continue,
                Some(Ok(source)) => Some(source.text.clone()),
                None => None,
            };
            if self.reads.contains_key(&index) {
                continue;
            }
            let file = &self.files[index];
            let (path, windows) = (file.path.clone(), file.windows.clone());
            let target = self.target.clone();
            let buffer = read.or_else(|| self.open_text(&path, cx));
            let theme = theme.clone();
            let task = cx.spawn(async move |this, cx| {
                let result = super::file_io::run(cx.background_executor().clone(), move |cancel| {
                    let text = if let Some(text) = buffer {
                        text
                    } else {
                        let (root, name) = excerpt_source(&target.path, &path)
                            .ok_or_else(|| "Invalid source path".to_owned())?;
                        files::Access::new(&target.host, cancel)
                            .read(root, name)
                            .map_err(|e| e.to_string())?
                            .text()
                            .into()
                    };
                    Ok(Source::highlight(text, &path, &windows, theme))
                })
                .await;
                let _ = this.update(cx, |this, cx| this.finish_read(index, result, cx));
            });
            self.reads.insert(index, task);
        }
    }

    /// The text an open editor or the search snapshot holds for `path`, before the disk.
    fn open_text(&self, path: &Path, cx: &App) -> Option<Rope> {
        if matches!(self.query, Query::Content(..)) {
            path.strip_prefix(&self.target.path)
                .ok()
                .and_then(|path| self.buffers.get(path))
                .map(|buffer| buffer.text.clone())
        } else {
            AppState::get(cx)
                .documents
                .read(cx)
                .buffer(&self.target.host, path, cx)
                .map(Rope::from)
        }
    }

    fn finish_read(
        &mut self,
        index: usize,
        result: Result<Source, String>,
        cx: &mut Context<Self>,
    ) {
        self.reads.remove(&index);
        if let Err(error) = &result {
            tracing::warn!(%error, "excerpt source read failed");
        }
        if !self.cache.contains_key(&index)
            && self.cache.len() >= CACHE_FILES
            && let Some(old) = self
                .cache
                .keys()
                .find(|i| !self.visible.contains(i))
                .copied()
        {
            self.cache.remove(&old);
        }
        if let Ok(source) = &result {
            self.line_counts
                .insert(index, source.text.lines_len() as u32);
        }
        self.cache.insert(index, result);
        self.rebuild_rows();
        self.start_reads(cx);
        cx.notify();
    }

    pub(crate) fn query(&self) -> &Query {
        &self.query
    }

    pub(crate) fn tally(&self) -> Tally {
        display::tally(&self.files)
    }

    pub(crate) fn starts_window(&self, index: usize) -> bool {
        display::starts_window(&self.rows, index)
    }

    pub(crate) fn first_hit(&self) -> Option<usize> {
        display::first_hit(&self.rows, &self.files)
    }

    pub(crate) fn entry(&self, row: Row) -> Entry {
        let file = &self.files[row.file];
        let Some(line) = row.line else {
            return Entry::File(FileEntry {
                path: file
                    .path
                    .strip_prefix(&self.target.path)
                    .unwrap_or(&file.path)
                    .to_owned(),
                hits: file.hits.len(),
                severity: display::worst_severity(file),
                error: self
                    .cache
                    .get(&row.file)
                    .and_then(|read| read.as_ref().err())
                    .cloned(),
            });
        };
        let is_hit = file.hits.iter().any(|hit| hit.line == line);
        Entry::Line(LineEntry {
            number: line,
            text: self.line_text(row.file, line, is_hit),
            is_hit,
            notes: display::notes(file, line),
        })
    }

    fn line_text(&self, file: usize, line: u32, is_hit: bool) -> LineText {
        let source = match self.cache.get(&file) {
            Some(Ok(source)) if (line as usize) < source.text.lines_len() => source,
            Some(Err(_)) => return LineText::Unavailable,
            _ => return LineText::Loading,
        };
        let text: String = source
            .text
            .slice_line(line as usize)
            .to_string()
            .trim_end_matches(['\r', '\n'])
            .chars()
            .take(MAX_LINE_CHARS)
            .collect();
        let matches = match &self.matcher {
            Some(matcher) if is_hit => matcher.ranges(&text),
            _ => Vec::new(),
        };
        LineText::Source {
            syntax: source.syntax(line, text.len()),
            matches,
            text,
        }
    }

    pub(crate) fn can_open(&self, row: Row, cx: &App) -> bool {
        !matches!(self.query, Query::Content(..))
            || self.files[row.file]
                .path
                .strip_prefix(&self.target.path)
                .is_ok_and(|p| content_search::snapshot_current(&self.target, p, &self.buffers, cx))
    }

    pub(crate) fn open(&self, row: Row, cx: &mut App) {
        let path = self.files[row.file].path.clone();
        let hits = &self.files[row.file].hits;
        let line = row.line.unwrap_or(hits[0].line);
        let hit = hits.iter().find(|hit| hit.line == line);
        let position = Position::new(line, hit.map_or(0, |hit| hit.column));
        AppState::get(cx)
            .documents
            .clone()
            .update(cx, |documents, cx| {
                if let Ok(relative) = path.strip_prefix(&self.target.path) {
                    documents.request(
                        OpenFile {
                            target: self.target.clone(),
                            path: relative.into(),
                            position: Some(content_search::match_location(
                                position,
                                hit.and_then(|hit| hit.end),
                            )),
                            preview: false,
                            placement: Default::default(),
                        },
                        cx,
                    );
                } else {
                    documents.emit(
                        DocumentEvent::External(self.target.clone(), path, position),
                        cx,
                    );
                }
            });
    }
}

// For a worktree file, Access must check every path component against the worktree root.
fn excerpt_source<'a>(root: &'a Path, path: &'a Path) -> Option<(&'a Path, &'a Path)> {
    if path.starts_with(root) {
        Some((root, files::location::relative(root, path)?))
    } else {
        Some((path.parent()?, Path::new(path.file_name()?)))
    }
}

fn file_rows(source: &File, file: usize, lines: Option<u32>) -> impl Iterator<Item = Row> + '_ {
    std::iter::once(Row { file, line: None }).chain(source.windows.iter().flat_map(move |window| {
        let end = lines.map_or(window.end, |lines| lines.min(window.end));
        (window.start..end).map(move |line| Row {
            file,
            line: Some(line),
        })
    }))
}

#[cfg(test)]
mod tests {
    use super::{Entry, Excerpts, LineText, Query, content_search, file_rows};
    use gpui::{AppContext as _, TestAppContext};
    use gpui_kit as gpui;
    use hive_core::files::excerpts::{File, Hit};

    #[gpui::test]
    fn content_excerpts_read_the_dirty_hit_and_release_unmatched_open_files(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let fixture = content_search::WorktreeFixture::new();
        let root = &fixture.0.path;
        std::fs::write(root.join("draft.rs"), "different text on disk").unwrap();
        std::fs::write(root.join("saved.rs"), "saved.rs").unwrap();
        for (query, expected) in [("draft", 1), ("absent", 0)] {
            let tab = cx.new(|cx| {
                let query = Query::Content(
                    hive_core::files::content_search::Query {
                        text: query.into(),
                        ..Default::default()
                    },
                    None,
                );
                let mut tab = Excerpts::empty(query, fixture.0.clone(), vec![]);
                tab.buffers = content_search::sample_buffers();
                tab.run_query(cx);
                tab
            });
            cx.run_until_parked();
            tab.update(cx, |tab, cx| {
                assert!(tab.error.is_none(), "{:?}", tab.error);
                assert_eq!(tab.files.len(), expected);
                assert_eq!(tab.buffers.len(), expected);
                if expected == 1 {
                    assert_eq!(tab.files[0].path, root.join("draft.rs"));
                    assert_eq!(
                        tab.files[0].hits[0].end,
                        Some(lsp_types::Position::new(0, 5))
                    );
                    tab.load_visible(0..tab.rows.len(), cx);
                }
            });
            cx.run_until_parked();
            if expected == 1 {
                tab.read_with(cx, |tab, _| {
                    let Entry::Line(line) = tab.entry(tab.rows[1]) else {
                        panic!("the row after the header is a source line");
                    };
                    assert!(line.is_hit);
                    let LineText::Source { text, matches, .. } = line.text else {
                        panic!("the dirty buffer was read");
                    };
                    let bounds: Vec<_> = matches.iter().map(|m| (m.start, m.end)).collect();
                    assert_eq!((text.as_str(), bounds), ("draft.rs", vec![(0, 5)]));
                    assert_eq!(tab.first_hit(), Some(1));
                });
            }
        }
    }

    #[test]
    fn excerpt_rows_clip_to_eof_and_keep_unreadable_file_headers() {
        let source = File {
            path: "/work/a.rs".into(),
            hits: vec![Hit {
                path: "/work/a.rs".into(),
                line: 2,
                column: 0,
                end: None,
                note: None,
            }],
            windows: vec![0..6, 10..14],
        };
        assert_eq!(file_rows(&source, 0, None).count(), 11);
        assert_eq!(
            file_rows(&source, 0, Some(3))
                .map(|row| row.line)
                .collect::<Vec<_>>(),
            [None, Some(0), Some(1), Some(2)]
        );
        assert_eq!(file_rows(&source, 0, Some(0)).count(), 1);
    }
}

#[cfg(test)]
mod source_tests {
    use super::{Path, excerpt_source};
    #[test]
    fn in_tree_sources_keep_the_entire_path_for_the_filesystem_guard() {
        let root = Path::new("/work");
        assert_eq!(
            excerpt_source(root, Path::new("/work/src/a")),
            Some((root, Path::new("src/a")))
        );
        assert!(excerpt_source(root, Path::new("/work/../outside/file")).is_none());
        assert_eq!(
            excerpt_source(root, Path::new("/sdk/a")),
            Some((Path::new("/sdk"), Path::new("a")))
        );
    }
}
