use super::*;
use gpui_kit::component::input::RopeExt as _;

/// Lines one diagnostic may span and still be compared across document versions.
const CARRIED_LINES: u32 = 200;

/// One server publication and the buffer it describes, when that is known.
pub(crate) struct Publication {
    params: PublishDiagnosticsParams,
    /// The document as the server saw it: the buffer synced for `params.version`. A server
    /// that sends no version (typescript-language-server) proves nothing about freshness, so
    /// its publication describes the buffer synced last before it arrived, or the one opened
    /// after it.
    diagnosed: Option<Rope>,
}

impl Publication {
    /// The document opened after an unversioned publication: the server's view of the file
    /// is now the opened buffer, and edits are measured from it.
    pub(super) fn opened(&mut self, text: &Rope) {
        if self.params.version.is_none() && self.diagnosed.is_none() {
            self.diagnosed = Some(text.clone());
        }
    }
}

impl LanguageSession {
    pub(super) fn receive_diagnostics(&mut self, params: PublishDiagnosticsParams) {
        let synced = self.documents.get(&params.uri);
        if let (Some(synced), Some(version)) = (synced, params.version)
            && version != synced.version
        {
            // Even an empty publication from a stale version can erase a current diagnostic.
            return;
        }
        let diagnosed = synced.map(|synced| synced.text.clone());
        self.diagnostics_limited |= retain_bounded(&mut self.diagnostics, params, diagnosed);
    }
    pub(super) fn current_diagnostics(&self, uri: &Uri, text: &Rope) -> Vec<lsp_types::Diagnostic> {
        self.documents
            .get(uri)
            .zip(self.diagnostics.get(uri.as_str()))
            .map(|(synced, publication)| visible(synced, text, publication))
            .unwrap_or_default()
    }
}

/// The diagnostics of `publication` that describe `text`, the buffer the editor shows.
fn visible(synced: &Synced, text: &Rope, publication: &Publication) -> Vec<lsp_types::Diagnostic> {
    if synced.text != *text {
        return Vec::new();
    }
    let diagnostics = &publication.params.diagnostics;
    if publication.params.version == Some(synced.version) {
        return diagnostics.clone();
    }
    let Some(diagnosed) = &publication.diagnosed else {
        return Vec::new();
    };
    if diagnosed == text {
        return diagnostics.clone();
    }
    // An older publication still describes the lines an edit neither changed nor moved:
    // rust-analyzer does not republish a set the edit left identical, and a server without
    // versions has not published for the edited buffer yet.
    diagnostics
        .iter()
        .filter(|diagnostic| same_lines(diagnosed, text, diagnostic.range))
        .cloned()
        .collect()
}

fn same_lines(diagnosed: &Rope, text: &Rope, range: lsp_types::Range) -> bool {
    let (start, end) = (range.start.line, range.end.line);
    start <= end
        && end - start < CARRIED_LINES
        && (start..=end).all(|line| {
            let line = line as usize;
            line < diagnosed.lines_len()
                && line < text.lines_len()
                && diagnosed.slice_line(line) == text.slice_line(line)
        })
}

/// `diagnostics` as the editor shows them. Ranges are editor positions in ascending order:
/// the editor's diagnostic set seeks by position and loses entries pushed out of order, and
/// servers publish in no particular order. Messages arrive sanitized by the LSP worker.
pub(super) fn for_editor(
    source: &str,
    diagnostics: &[lsp_types::Diagnostic],
) -> Vec<lsp_types::Diagnostic> {
    let lines = position::Lines::new(source);
    let mut converted: Vec<_> = diagnostics
        .iter()
        .filter_map(|diagnostic| {
            let mut diagnostic = diagnostic.clone();
            diagnostic.range = lines.editor_range(diagnostic.range)?;
            Some(diagnostic)
        })
        .collect();
    converted.sort_by_key(|diagnostic| (diagnostic.range.start, diagnostic.range.end));
    converted
}

impl Documents {
    pub(crate) fn problems_limited(&self, target: &Target, cx: &App) -> bool {
        self.problem_sessions(target)
            .iter()
            .any(|session| session.read(cx).diagnostics_limited)
    }

    pub(crate) fn problem_sessions(&self, target: &Target) -> Vec<Entity<LanguageSession>> {
        self.language_sessions
            .iter()
            .filter(|(host, root, _, _)| *host == target.host && *root == target.path)
            .filter_map(|(_, _, _, session)| session.upgrade())
            .collect()
    }
    pub(crate) fn problems(
        &self,
        target: &Target,
        cx: &App,
    ) -> Vec<hive_core::files::excerpts::Hit> {
        let mut hits = Vec::new();
        self.visit_diagnostics(target, cx, |path, diagnostic| {
            hits.push(hive_core::files::excerpts::Hit {
                column: 0,
                end: None,
                path: path.into(),
                line: diagnostic.range.start.line,
                message: format!(
                    "{}: {}",
                    match diagnostic.severity {
                        Some(DiagnosticSeverity::ERROR) => "Error",
                        Some(DiagnosticSeverity::WARNING) => "Warning",
                        _ => "Info",
                    },
                    diagnostic.message
                ),
            });
        });
        hits
    }

    fn visit_diagnostics(
        &self,
        target: &Target,
        cx: &App,
        mut visit: impl FnMut(&std::path::Path, &lsp_types::Diagnostic),
    ) {
        for session in self.problem_sessions(target) {
            let session = session.read(cx);
            for publication in session.diagnostics.values() {
                let params = &publication.params;
                let Some(path) = position::path(&params.uri) else {
                    continue;
                };
                let current = self
                    .buffer(&target.host, &path, cx)
                    .map(|text| session.current_diagnostics(&params.uri, &Rope::from(text)));
                for diagnostic in current.as_deref().unwrap_or(&params.diagnostics) {
                    visit(&path, diagnostic);
                }
            }
        }
    }

    pub(crate) fn adjacent_diagnostic(
        &self,
        document: &Entity<Document>,
        previous: bool,
        cx: &App,
    ) -> Option<Task<Result<OpenFile, String>>> {
        let document = document.read(cx);
        let editor = document.editor.read(cx);
        let target = &document.target;
        let cursor = position::at(&editor.text().to_string(), editor.cursor())?;
        let mut positions = Vec::new();
        self.visit_diagnostics(target, cx, |path, diagnostic| {
            if let Ok(relative) = path.strip_prefix(&target.path)
                && !relative.as_os_str().is_empty()
                && relative
                    .components()
                    .all(|c| matches!(c,std::path::Component::Normal(part) if part != ".git"))
            {
                positions.push((relative.to_owned(), diagnostic.range.start));
            }
        });
        let (path, position) = adjacent(positions, (document.path.clone(), cursor), previous)?;
        Some(self.resolve_position(target.clone(), path, position, cx))
    }
}

fn adjacent(
    mut positions: Vec<(PathBuf, Position)>,
    origin: (PathBuf, Position),
    previous: bool,
) -> Option<(PathBuf, Position)> {
    positions.sort_unstable();
    let ix = if previous {
        positions
            .partition_point(|entry| entry < &origin)
            .checked_sub(1)
            .or_else(|| positions.len().checked_sub(1))?
    } else {
        let next = positions.partition_point(|entry| entry <= &origin);
        if next == positions.len() { 0 } else { next }
    };
    positions.get(ix).cloned()
}

// Bound retained server data as well as individual wire frames; auxiliary edits/data are unused.
fn retain_bounded(
    map: &mut HashMap<String, Publication>,
    mut params: PublishDiagnosticsParams,
    diagnosed: Option<Rope>,
) -> bool {
    const LIMIT: usize = 5_000;
    map.remove(params.uri.as_str());
    if params.diagnostics.is_empty() {
        return false;
    }
    if params.uri.as_str().len() > 8192 || position::path(&params.uri).is_none() {
        return true;
    }
    let retained: usize = map.values().map(|p| p.params.diagnostics.len()).sum();
    let available = LIMIT.saturating_sub(retained);
    let limited = params.diagnostics.len() > available;
    params.diagnostics.truncate(available);
    for diagnostic in &mut params.diagnostics {
        diagnostic.data = None;
        diagnostic.related_information = None;
        diagnostic.code_description = None;
        // The TypeScript server keys quick fixes by diagnostic code. Keep bounded identifiers.
        diagnostic.source = diagnostic.source.take().filter(|s| s.len() <= 128);
        if matches!(&diagnostic.code, Some(NumberOrString::String(s)) if s.len() > 128) {
            diagnostic.code = None;
        }
    }
    if !params.diagnostics.is_empty() {
        map.insert(
            params.uri.as_str().into(),
            Publication { params, diagnosed },
        );
    }
    limited
}

#[cfg(test)]
mod tests {
    #[test]
    fn diagnostics_walk_across_files_and_wrap_in_both_directions() {
        let at = |name: &str, column| (std::path::PathBuf::from(name), Position::new(0, column));
        let rows = vec![at("b.ts", 4), at("a.ts", 2), at("a.ts", 2)];
        assert_eq!(
            super::adjacent(rows.clone(), at("a.ts", 2), false),
            Some(at("b.ts", 4))
        );
        assert_eq!(
            super::adjacent(rows.clone(), at("b.ts", 4), false),
            Some(at("a.ts", 2))
        );
        assert_eq!(
            super::adjacent(rows, at("a.ts", 2), true),
            Some(at("b.ts", 4))
        );
        assert!(super::adjacent(Vec::new(), at("a.ts", 0), true).is_none());
    }
    use super::{HashMap, Publication, Rope, Synced, for_editor, retain_bounded, visible};
    use lsp_types::*;

    fn at(line: u32, start: u32, end: u32) -> Diagnostic {
        Diagnostic {
            range: Range::new(Position::new(line, start), Position::new(line, end)),
            ..Diagnostic::default()
        }
    }
    fn publication(version: Option<i32>, diagnosed: Option<&Rope>) -> Publication {
        let uri: Uri = "file:///work/a.rs".parse().unwrap();
        Publication {
            params: PublishDiagnosticsParams::new(uri, vec![at(0, 0, 5), at(2, 0, 3)], version),
            diagnosed: diagnosed.cloned(),
        }
    }

    #[test]
    fn stale_diagnostic_versions_and_unsynchronized_edits_are_not_displayed() {
        let text = Rope::from("const café = '😀';\n\nlet");
        let synced = Synced {
            text: text.clone(),
            version: 3,
        };
        assert_eq!(
            visible(&synced, &text, &publication(Some(3), None)).len(),
            2
        );
        assert_eq!(
            visible(&synced, &text, &publication(None, Some(&text))).len(),
            2
        );
        // An unversioned publication with no known buffer is not laid onto this one.
        assert!(visible(&synced, &text, &publication(None, None)).is_empty());
        assert!(visible(&synced, &text, &publication(Some(2), None)).is_empty());
        assert!(visible(&synced, &text, &publication(Some(4), None)).is_empty());
        assert!(
            visible(
                &synced,
                &Rope::from("changed"),
                &publication(Some(3), Some(&text))
            )
            .is_empty()
        );
    }
    #[test]
    fn an_older_publication_holds_where_an_edit_left_the_lines_in_place() {
        let diagnosed = Rope::from("first\nsecond\nthird\n");
        // Versioned as rust-analyzer publishes, unversioned as typescript-language-server does.
        for version in [Some(1), None] {
            let shown = |text: &str| {
                let text = Rope::from(text);
                let synced = Synced {
                    text: text.clone(),
                    version: 2,
                };
                visible(&synced, &text, &publication(version, Some(&diagnosed)))
                    .iter()
                    .map(|diagnostic| diagnostic.range.start.line)
                    .collect::<Vec<_>>()
            };
            // The server stays silent, or has not answered yet, after an edit below both.
            assert_eq!(shown("first\nsecond\nthird\n// tail\n"), [0, 2]);
            // An edit on a diagnosed line, or one that moves it, hides only that diagnostic.
            assert_eq!(shown("first\nsecond\nthirds\n"), [0]);
            assert_eq!(shown("first\ninserted\nsecond\nthird\n"), [0]);
            assert!(shown("inserted\nfirst\nsecond\nthird\n").is_empty());
            // A line that no longer exists has nothing to mark.
            assert_eq!(shown("first"), [0]);
        }
    }
    #[test]
    fn an_unchanged_buffer_keeps_a_diagnostic_longer_than_lines_are_compared() {
        let text = Rope::from("line\n".repeat(300));
        let synced = Synced {
            text: text.clone(),
            version: 2,
        };
        let long = Diagnostic {
            range: Range::new(Position::new(0, 0), Position::new(299, 0)),
            ..Diagnostic::default()
        };
        let mut unversioned = publication(None, Some(&text));
        unversioned.params.diagnostics = vec![long];
        assert_eq!(visible(&synced, &text, &unversioned).len(), 1);
    }
    #[test]
    fn only_an_unversioned_publication_without_a_buffer_takes_the_opened_one() {
        let opened = Rope::from("opened");
        let earlier = Rope::from("earlier");
        let mut unknown = publication(None, None);
        unknown.opened(&opened);
        assert_eq!(unknown.diagnosed, Some(opened.clone()));
        let mut known = publication(None, Some(&earlier));
        known.opened(&opened);
        assert_eq!(known.diagnosed, Some(earlier));
        let mut versioned = publication(Some(1), None);
        versioned.opened(&opened);
        assert_eq!(versioned.diagnosed, None);
    }
    #[test]
    fn editor_diagnostics_are_sorted_by_position_whatever_the_server_order() {
        // The order rust-analyzer 1.99 published for one mismatched-types error.
        let server = [at(5, 24, 37), at(5, 15, 21), at(5, 38, 38), at(1, 0, 1)];
        let source = "a\nb\n\n\n\n    let wrong: String = util::total(3);;\n";
        let starts: Vec<_> = for_editor(source, &server)
            .iter()
            .map(|diagnostic| {
                (
                    diagnostic.range.start.line,
                    diagnostic.range.start.character,
                )
            })
            .collect();
        assert_eq!(starts, [(1, 0), (5, 15), (5, 24), (5, 38)]);
        // A range outside the buffer is dropped, not clamped onto other text.
        assert!(for_editor("short", &[at(9, 0, 1)]).is_empty());
    }
    #[test]
    fn editor_keeps_prepared_messages_and_ranges_use_scalar_columns() {
        let diagnostic = Diagnostic {
            range: Range::new(Position::new(0, 2), Position::new(0, 3)),
            message: r"see \[notes](file:///x.command) or <https://docs.rs>".into(),
            ..Default::default()
        };
        let [shown] = <[Diagnostic; 1]>::try_from(for_editor("😀x", &[diagnostic])).unwrap();
        assert_eq!(
            shown.message,
            r"see \[notes](file:///x.command) or <https://docs.rs>"
        );
        assert_eq!(
            shown.range,
            Range::new(Position::new(0, 1), Position::new(0, 2))
        );
    }
    #[test]
    fn retaining_prepared_messages_does_not_cut_their_markdown_escapes() {
        let message = format!("{}\\[x](file:///x)", "a".repeat(2047));
        let uri: Uri = "file:///work/a.ts".parse().unwrap();
        let mut map = HashMap::new();
        assert!(!retain_bounded(
            &mut map,
            PublishDiagnosticsParams::new(
                uri.clone(),
                vec![Diagnostic {
                    message: message.clone(),
                    ..Default::default()
                }],
                Some(1)
            ),
            None
        ));
        assert_eq!(map[uri.as_str()].params.diagnostics[0].message, message);
        assert_eq!(
            for_editor("source", &map[uri.as_str()].params.diagnostics)[0].message,
            message
        );
    }

    #[test]
    fn diagnostics_are_bounded_and_an_empty_publication_clears_the_file() {
        let uri: Uri = "file:///work/a.ts".parse().unwrap();
        let mut map = HashMap::new();
        assert!(retain_bounded(
            &mut map,
            PublishDiagnosticsParams::new(uri.clone(), vec![Diagnostic::default(); 5_001], Some(1)),
            None
        ));
        assert_eq!(map[uri.as_str()].params.diagnostics.len(), 5_000);
        let other: Uri = "file:///work/b.ts".parse().unwrap();
        assert!(retain_bounded(
            &mut map,
            PublishDiagnosticsParams::new(other.clone(), vec![Diagnostic::default()], None),
            None
        ));
        assert!(!map.contains_key(other.as_str()));
        assert!(!retain_bounded(
            &mut map,
            PublishDiagnosticsParams::new(uri, Vec::new(), Some(2)),
            None
        ));
        assert!(map.is_empty());
    }
}
