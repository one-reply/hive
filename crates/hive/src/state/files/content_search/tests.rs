use super::{
    Buffers, ContentSearch, ContentStatus, Finished, Rope, SearchBuffer, SearchMode, SearchOption,
    replaceable_paths, run,
};
use gpui_kit as gpui;
use hive_core::{
    command::Cancellation,
    files::{
        content_search::{FileMatches, LineMatch, Query},
        exclusions::{Exclusions, Scope},
    },
    host::Host,
    projects::Target,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);

pub(in crate::state) struct Fixture(pub(in crate::state) Target);
impl Fixture {
    pub(in crate::state) fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "hive-content-state-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(Target {
            project: path.clone(),
            path,
            host: Host::Local,
        })
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0.path).unwrap();
    }
}

fn file(path: &str, lines: usize) -> FileMatches {
    FileMatches {
        path: path.into(),
        lines: (0..lines)
            .map(|line| LineMatch {
                line: line as u32,
                column: 0,
                end: None,
                preview: "x".into(),
                ranges: Vec::new(),
            })
            .collect(),
    }
}

fn done() -> Result<Finished, String> {
    Ok(Finished {
        truncated: false,
        index_truncated: false,
    })
}

fn paths(search: &ContentSearch) -> Vec<PathBuf> {
    search
        .results
        .iter()
        .map(|file| file.path.clone())
        .collect()
}

pub(in crate::state) fn sample_buffers() -> Buffers {
    [("draft.rs", true), ("saved.rs", false), ("miss.rs", true)]
        .into_iter()
        .map(|(path, dirty)| {
            (
                PathBuf::from(path),
                SearchBuffer {
                    text: Rope::from(path),
                    dirty,
                },
            )
        })
        .collect()
}

#[test]
fn completed_search_keeps_only_open_buffers_needed_to_navigate_matches() {
    let mut search = ContentSearch::default();
    let generation = search.begin();
    search.buffers = sample_buffers();
    search.receive(
        generation,
        vec![file("disk.rs", 1), file("draft.rs", 1), file("saved.rs", 1)],
    );
    assert!(search.finish(generation, done()));
    assert_eq!(search.buffers.len(), 2);
    for name in ["draft.rs", "saved.rs"] {
        assert_eq!(search.buffers[Path::new(name)].text.to_string(), name);
    }
}

#[test]
fn previous_results_stay_until_the_next_run_delivers() {
    let mut search = ContentSearch::default();
    let first = search.begin();
    assert!(search.receive(first, vec![file("old", 2)]));
    assert!(search.finish(first, done()));
    let epoch = search.epoch;

    let second = search.begin();
    assert_eq!(paths(&search), [PathBuf::from("old")]);
    assert_eq!(search.status, ContentStatus::Searching);
    assert!(search.receive(second, vec![file("a", 1), file("b", 3)]));
    assert_eq!(paths(&search), [PathBuf::from("a"), "b".into()]);
    assert_eq!(search.matched_lines, 4);
    assert_eq!(search.epoch, epoch + 1);

    assert!(search.receive(second, vec![file("c", 1)]));
    assert_eq!(search.epoch, epoch + 1, "appending keeps the result set");
    assert_eq!(search.matched_lines, 5);
}

#[test]
fn a_run_without_matches_clears_stale_results() {
    let mut search = ContentSearch::default();
    let first = search.begin();
    search.receive(first, vec![file("old", 1)]);
    let second = search.begin();
    search.buffers = sample_buffers();
    assert!(search.finish(second, done()));
    assert!(search.buffers.is_empty());
    assert!(search.results.is_empty());
    assert_eq!(search.matched_lines, 0);
    assert_eq!(
        search.status,
        ContentStatus::Done {
            truncated: false,
            index_truncated: false
        }
    );
}

#[test]
fn superseded_runs_are_ignored() {
    let mut search = ContentSearch::default();
    let old = search.begin();
    let current = search.begin();
    search.buffers = sample_buffers();
    assert!(!search.receive(old, vec![file("late", 1)]));
    assert!(!search.finish(old, Err("late failure".into())));
    assert!(!search.finish(old, done()));
    assert_eq!(search.buffers.len(), 3);
    assert_eq!(search.status, ContentStatus::Searching);
    assert!(search.results.is_empty());
    assert!(search.receive(current, vec![file("now", 1)]));
}

#[test]
fn a_failed_run_drops_results_and_reports_the_error() {
    let mut search = ContentSearch::default();
    let first = search.begin();
    search.buffers = sample_buffers();
    search.receive(first, vec![file("partial", 1)]);
    assert!(search.finish(first, Err("Invalid regular expression: x".into())));
    assert!(search.buffers.is_empty());
    assert!(search.results.is_empty());
    assert_eq!(
        search.status,
        ContentStatus::Failed("Invalid regular expression: x".into())
    );
}

#[test]
fn clearing_cancels_the_run_and_keeps_options() {
    let mut search = ContentSearch::default();
    search.query.text = "needle".into();
    search.folder = Some("src".into());
    search.toggle(SearchOption::Regex);
    search.toggle(SearchOption::MatchCase);
    let run = search.begin();
    search.receive(run, vec![file("a", 1)]);
    search.clear();
    assert!(!search.receive(run, vec![file("late", 1)]));
    assert!(search.results.is_empty());
    assert_eq!(search.status, ContentStatus::Idle);
    assert_eq!(search.query.text, "needle");

    assert_eq!(search.folder.as_deref(), Some(Path::new("src")));
    assert!(search.query.regex && search.query.case_sensitive && !search.query.whole_word);
}

#[gpui::test]
fn switching_search_modes_restores_each_query_and_its_results(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext as _;
    let files =
        cx.new(|cx| super::Files::listed_for_test(Default::default(), Default::default(), cx));
    files.update(cx, |files, cx| {
        files.set_search_text(SearchMode::Names, "lib.rs".into(), cx);
        files.search_folder(Some("src".into()), cx);
        assert_eq!(files.search_text(), "");
        files.set_search_text(SearchMode::Content, "needle".into(), cx);
        files.toggle_search_option(SearchOption::WholeWord, cx);
        let run = files.content.begin();
        files.content.receive(run, vec![file("src/lib.rs", 2)]);
        files.content.finish(run, done());
        files.content.pending_open = Some(gpui::Task::ready(()));

        files.set_search_mode(SearchMode::Names, cx);
        assert_eq!(files.search_text(), "lib.rs");
        assert!(files.content.pending_open.is_none());
        files.set_search_text(SearchMode::Names, String::new(), cx);
        files.set_search_mode(SearchMode::Content, cx);
        assert_eq!(files.search_text(), "needle");
        assert_eq!(files.content_matched_lines(), 2);
        assert_eq!(files.content_folder(), Some(Path::new("src")));
        assert!(files.content_query().whole_word);

        files.set_search_mode(SearchMode::Names, cx);
        assert_eq!(files.search_text(), "");
        files.search_folder(None, cx);
        assert_eq!(files.search_text(), "needle");
        assert_eq!(files.content_folder(), None);
        assert_eq!(files.content_matched_lines(), 0);
    });
}

#[gpui::test]
fn a_new_query_click_or_hidden_panel_cancels_a_pending_match_open(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext as _;
    let files =
        cx.new(|cx| super::Files::listed_for_test(Default::default(), Default::default(), cx));
    files.update(cx, |files, cx| {
        files.content.pending_open = Some(gpui::Task::ready(()));
        files.content.begin();
        assert!(files.content.pending_open.is_none());
        files.content.pending_open = Some(gpui::Task::ready(()));
        files.open_match(0, 0, true, cx);
        assert!(files.content.pending_open.is_none());
        files.content.pending_open = Some(gpui::Task::ready(()));
        files.set_visible(false, cx);
        assert!(files.content.pending_open.is_none());
    });
}

#[test]
fn run_searches_a_plain_directory_in_path_order() {
    let f = Fixture::new();
    fs::create_dir(f.0.path.join("src")).unwrap();
    fs::write(f.0.path.join("src/b.rs"), "fn needle() {}\n").unwrap();
    fs::write(f.0.path.join("a.rs"), "needle\nneedle\n").unwrap();
    fs::write(f.0.path.join("c.rs"), "nothing\n").unwrap();
    let mut found = Vec::new();
    let query = Query {
        text: "needle".into(),
        ..Query::default()
    };
    let finished = run(
        &f.0,
        &query,
        None,
        &Buffers::new(),
        &Scope::default(),
        &Cancellation::default(),
        |file| found.push(file),
    )
    .unwrap();
    assert!(!finished.truncated && !finished.index_truncated);
    let found: Vec<_> = found
        .iter()
        .map(|file| (file.path.clone(), file.lines.len()))
        .collect();
    assert_eq!(found, [("a.rs".into(), 2), ("src/b.rs".into(), 1)]);
}

#[test]
fn run_reports_an_invalid_pattern() {
    let f = Fixture::new();
    fs::write(f.0.path.join("a.rs"), "x").unwrap();
    let query = Query {
        text: "(".into(),
        regex: true,
        ..Query::default()
    };
    let Err(error) = run(
        &f.0,
        &query,
        None,
        &Buffers::new(),
        &Scope::default(),
        &Cancellation::default(),
        |_| {},
    ) else {
        panic!("an invalid pattern must fail");
    };
    assert!(error.starts_with("Invalid regular expression"), "{error}");
}

#[test]
fn run_leaves_out_excluded_files_and_their_unsaved_drafts() {
    let f = Fixture::new();
    fs::create_dir_all(f.0.path.join("web/node_modules/pad")).unwrap();
    fs::write(f.0.path.join("web/node_modules/pad/index.js"), "needle").unwrap();
    fs::write(f.0.path.join("web/app.js"), "needle").unwrap();
    fs::write(f.0.path.join("app.min.js"), "needle").unwrap();
    let sources: Buffers = [(
        PathBuf::from("web/node_modules/pad/draft.js"),
        SearchBuffer {
            text: Rope::from("needle"),
            dirty: true,
        },
    )]
    .into_iter()
    .collect();
    let (exclusions, invalid) = Exclusions::new(&["node_modules".into(), "*.min.js".into()]);
    assert!(invalid.is_empty());
    let mut found = Vec::new();
    run(
        &f.0,
        &Query {
            text: "needle".into(),
            ..Default::default()
        },
        None,
        &sources,
        &Scope::new(exclusions, false),
        &Cancellation::default(),
        |file| found.push(file.path),
    )
    .unwrap();
    assert_eq!(found, [PathBuf::from("web/app.js")]);
}

#[test]
fn scoped_search_uses_dirty_text_once_and_counts_unicode_columns() {
    let f = Fixture::new();
    fs::create_dir_all(f.0.path.join("pkg")).unwrap();
    fs::write(f.0.path.join("pkg/a.tsx"), "old needle").unwrap();
    fs::write(f.0.path.join("pkg/b.rs"), "needle").unwrap();
    fs::write(f.0.path.join("other.tsx"), "needle").unwrap();
    let sources: Buffers = [
        ("pkg/a.tsx", "😀needle", true),
        ("pkg/b.rs", "removed", true),
        ("pkg/draft.ts", "needle without a disk file", true),
        ("pkg/ignored.ts", "needle outside the index", false),
    ]
    .into_iter()
    .map(|(path, text, dirty)| {
        (
            PathBuf::from(path),
            SearchBuffer {
                text: Rope::from(text),
                dirty,
            },
        )
    })
    .collect();
    let mut results = Vec::new();
    run(
        &f.0,
        &Query {
            text: "needle".into(),
            ..Default::default()
        },
        Some(Path::new("pkg")),
        &sources,
        &Scope::default(),
        &Cancellation::default(),
        |hit| results.push(hit),
    )
    .unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(results[1].path, Path::new("pkg/draft.ts"));
    assert_eq!(results[0].path, Path::new("pkg/a.tsx"));
    assert_eq!(results[0].lines[0].column, 1);
    assert_eq!(
        results[0].lines[0].end,
        Some(lsp_types::Position::new(0, 7))
    );
}

#[test]
fn search_results_use_the_open_version_even_if_saved_again_during_search() {
    let fixture = Fixture::new();
    fs::write(fixture.0.path.join("saved.ts"), "other text").unwrap();
    let sources = Buffers::from([(
        "saved.ts".into(),
        SearchBuffer {
            text: Rope::from("visible needle"),
            dirty: false,
        },
    )]);
    let mut hits = Vec::new();
    run(
        &fixture.0,
        &Query {
            text: "needle".into(),
            ..Default::default()
        },
        None,
        &sources,
        &Scope::default(),
        &Cancellation::default(),
        |file| hits.push(file),
    )
    .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].lines[0].preview, "visible needle");
}

#[test]
fn replace_takes_only_the_listed_files_of_a_finished_complete_search() {
    let mut search = ContentSearch::default();
    assert!(replaceable_paths(&search).is_err(), "nothing searched yet");
    let generation = search.begin();
    search.receive(generation, vec![file("a", 1), file("b", 2)]);
    assert!(replaceable_paths(&search).is_err(), "still searching");
    search.finish(generation, done());
    assert_eq!(
        replaceable_paths(&search).unwrap(),
        [PathBuf::from("a"), "b".into()]
    );
    // A new run keeps the old rows on screen, but they no longer describe the query.
    search.begin();
    assert!(replaceable_paths(&search).is_err());
    let generation = search.generation;
    search.finish(
        generation,
        Ok(Finished {
            truncated: true,
            index_truncated: false,
        }),
    );
    assert!(replaceable_paths(&search).unwrap_err().contains("Narrow"));
}
