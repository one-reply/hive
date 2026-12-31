use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::sync::atomic::AtomicU64;

static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "hive-content-search-{}-{}",
            std::process::id(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        name.into()
    }
    fn search(&self, paths: &[PathBuf], query: &Query) -> (Vec<FileMatches>, Summary) {
        let mut found = Vec::new();
        let summary = search(&self.0, paths, query, &Cancellation::default(), |file| {
            found.push(file)
        })
        .unwrap();
        (found, summary)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::set_permissions(self.0.join("locked"), fs::Permissions::from_mode(0o600));
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn literal(text: &str) -> Query {
    Query {
        text: text.into(),
        ..Query::default()
    }
}

fn lines_of(text: &str, query: &Query) -> Vec<LineMatch> {
    lines::matches(text, &compile(query).unwrap(), MAX_MATCHED_LINES)
}

fn highlighted(line: &LineMatch) -> Vec<&str> {
    line.ranges
        .iter()
        .map(|range| &line.preview[range.clone()])
        .collect()
}

#[test]
fn several_matches_on_one_line_share_one_row() {
    let found = lines_of("a foo b foo\nnone\nfoo", &literal("foo"));
    assert_eq!(found.len(), 2);
    assert_eq!((found[0].line, found[0].column), (0, 2));
    assert_eq!(found[0].end, Some(lsp_types::Position::new(0, 5)));
    assert_eq!(highlighted(&found[0]), ["foo", "foo"]);
    assert_eq!((found[1].line, found[1].column), (2, 0));
}

#[test]
fn crlf_lines_end_before_the_carriage_return() {
    let query = Query {
        text: "foo$".into(),
        regex: true,
        ..Query::default()
    };
    let found = lines_of("x foo\r\nfoo\r\n", &query);
    assert_eq!(found.iter().map(|l| l.line).collect::<Vec<_>>(), [0, 1]);
    assert_eq!(found[0].preview, "x foo");
}

#[test]
fn column_counts_chars_not_bytes() {
    let found = lines_of("перший\nпривіт світ 世界 foo", &literal("foo"));
    assert_eq!(found[0].line, 1);
    assert_eq!(found[0].column, 15);
    assert_eq!(highlighted(&found[0]), ["foo"]);
}

#[test]
fn match_across_lines_is_cut_at_its_first_line() {
    let query = Query {
        text: r"foo\nbar".into(),
        regex: true,
        ..Query::default()
    };
    let found = lines_of("a foo\nbar b", &query);
    assert_eq!(found.len(), 1);
    assert_eq!(highlighted(&found[0]), ["foo"]);
}

#[test]
fn matches_starting_on_a_line_break_have_one_visible_row_and_the_full_range() {
    let query = Query {
        text: r"\n\s*\}".into(),
        regex: true,
        ..Query::default()
    };
    for (text, column) in [("界\n  }", 1), ("\r\n  }", 0), ("   \n  }", 3)] {
        let found = lines_of(text, &query);
        assert_eq!(found.len(), 1);
        let row = &found[0];
        assert_eq!((row.line, row.column), (0, column));
        assert_eq!(row.end, Some(lsp_types::Position::new(1, 3)));
        assert_eq!(highlighted(row), ["↵"]);
    }

    let query = Query {
        text: r"x|\n".into(),
        ..query
    };
    let found = lines_of("x\r\nx\n", &query);
    assert_eq!(found.len(), 2);
    for (ix, row) in found.iter().enumerate() {
        assert_eq!(row.line as usize, ix);
        assert_eq!(highlighted(row), ["x", "↵"]);
    }

    // The editor treats CRLF as one line break, including a match on just its CR.
    let found = lines_of("x\r\ny", &literal("\r"));
    assert_eq!((found[0].line, found[0].column), (0, 1));
    assert_eq!(found[0].end, Some(lsp_types::Position::new(1, 0)));
}

#[test]
fn empty_matches_produce_no_rows() {
    let query = Query {
        text: "^".into(),
        regex: true,
        ..Query::default()
    };
    assert!(lines_of("a\nb\n", &query).is_empty());
}

#[test]
fn indentation_is_trimmed_but_never_past_the_match() {
    let found = lines_of("        let value = foo();", &literal("foo"));
    assert_eq!(found[0].preview, "let value = foo();");
    assert_eq!(highlighted(&found[0]), ["foo"]);
    let found = lines_of("   x", &literal("  x"));
    assert_eq!(found[0].preview, "  x");
    assert_eq!(highlighted(&found[0]), ["  x"]);
}

#[test]
fn long_lines_are_windowed_around_the_first_match() {
    let line = format!("{}needle{}", "é".repeat(200), "x".repeat(500));
    let found = lines_of(&line, &literal("needle"));
    let preview = &found[0].preview;
    assert!(preview.starts_with('…') && preview.ends_with('…'));
    assert!(preview.len() <= 240 + 2 * '…'.len_utf8());
    assert_eq!(highlighted(&found[0]), ["needle"]);
    assert_eq!(found[0].column, 200);
}

#[test]
fn navigation_selects_the_full_match_across_a_clipped_preview_and_crlf() {
    let fixture = Fixture::new();
    let path = fixture.write(
        "source.js",
        format!("\u{feff}one\r\n  🎉 {}\r\nвікно!\r\n", "界".repeat(150)),
    );
    let query = Query {
        text: r"界+\r?\nвік".into(),
        regex: true,
        ..Query::default()
    };
    let (found, _) = fixture.search(&[path], &query);
    let line = &found[0].lines[0];
    assert!(line.preview.ends_with('…'));
    assert_eq!((line.line, line.column), (1, 4));
    assert_eq!(line.end, Some(lsp_types::Position::new(2, 3)));
}

#[test]
fn a_result_without_a_selection_end_keeps_its_cursor_target() {
    let line: LineMatch =
        serde_json::from_str(r#"{"line":112,"column":3,"preview":"foo","ranges":[]}"#).unwrap();
    assert_eq!((line.line, line.column, line.end), (112, 3, None));
}

#[test]
fn newly_loaded_text_must_still_match_at_both_ends_of_the_selected_range() {
    let range = lsp_types::Range::new(
        lsp_types::Position::new(1, 2),
        lsp_types::Position::new(1, 5),
    );
    let query = Query {
        text: "界+".into(),
        regex: true,
        ..Default::default()
    };
    assert!(contains_match("header\n🎉 界界界!", &query, range).unwrap());
    for changed in [
        "header\n🎉 moved 界界界!",
        "header\n🎉 界界界界!",
        "no match",
    ] {
        assert!(!contains_match(changed, &query, range).unwrap());
    }
}

#[test]
fn literal_text_escapes_pattern_syntax() {
    let found = lines_of("call(a.b)\ncallXaYb)", &literal("(a.b)"));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].line, 0);
}

#[test]
fn case_and_whole_word_options_narrow_matches() {
    let text = "Foo foo foobar";
    assert_eq!(highlighted(&lines_of(text, &literal("foo"))[0]).len(), 3);
    let exact = Query {
        case_sensitive: true,
        ..literal("Foo")
    };
    assert_eq!(highlighted(&lines_of(text, &exact)[0]), ["Foo"]);
    let word = Query {
        whole_word: true,
        ..literal("foo")
    };
    assert_eq!(highlighted(&lines_of(text, &word)[0]), ["Foo", "foo"]);
}

#[test]
fn matcher_marks_every_match_of_a_whole_line_with_the_search_options() {
    let line = "  Foo київ foo foobar 🍎 FOO";
    let ranges = |query: &Query| -> Vec<&str> {
        Matcher::new(query)
            .unwrap()
            .ranges(line)
            .into_iter()
            .map(|range| &line[range])
            .collect()
    };
    assert_eq!(ranges(&literal("foo")), ["Foo", "foo", "foo", "FOO"]);
    let word = Query {
        whole_word: true,
        case_sensitive: true,
        ..literal("foo")
    };
    assert_eq!(ranges(&word), ["foo"]);
    assert_eq!(ranges(&literal("київ")), ["київ"]);
    let pattern = Query {
        regex: true,
        ..literal("fo+$")
    };
    assert_eq!(ranges(&pattern), ["FOO"]);
}

#[test]
fn matcher_skips_empty_matches_and_rejects_invalid_patterns() {
    let empty = Query {
        regex: true,
        ..literal("x*")
    };
    assert!(Matcher::new(&empty).unwrap().ranges("abc").is_empty());
    let invalid = Query {
        regex: true,
        ..literal("(foo")
    };
    assert!(matches!(
        Matcher::new(&invalid),
        Err(Error::InvalidPattern(_))
    ));
}

#[test]
fn invalid_pattern_reports_one_line() {
    let query = Query {
        text: "(foo".into(),
        regex: true,
        ..Query::default()
    };
    let Err(Error::InvalidPattern(message)) = compile(&query) else {
        panic!("pattern should not compile");
    };
    assert_eq!(message, "unclosed group");
}

#[test]
fn files_the_editor_cannot_open_are_skipped() {
    let f = Fixture::new();
    let mut paths = vec![
        f.write("text.rs", "needle"),
        f.write("bom.rs", "\u{feff}needle"),
        f.write("binary.bin", b"needle\0"),
        f.write("latin1.txt", b"needle \xff"),
        f.write("large.txt", format!("needle{}", "x".repeat(MAX_FILE_BYTES))),
        f.write("locked", "needle"),
        "missing.rs".into(),
        ".git/config".into(),
        "../outside".into(),
    ];
    fs::set_permissions(f.0.join("locked"), fs::Permissions::from_mode(0o000)).unwrap();
    symlink(f.0.join("text.rs"), f.0.join("link.rs")).unwrap();
    fs::create_dir(f.0.join("real")).unwrap();
    f.write("real/inner.rs", "needle");
    symlink(f.0.join("real"), f.0.join("linked")).unwrap();
    paths.extend(["link.rs".into(), "linked/inner.rs".into()]);
    paths.sort();
    let (found, summary) = f.search(&paths, &literal("needle"));
    let names: Vec<_> = found.iter().map(|file| file.path.clone()).collect();
    assert_eq!(names, [PathBuf::from("bom.rs"), "text.rs".into()]);
    assert_eq!(found[0].lines[0].column, 0);
    assert!(!summary.truncated);
}

#[test]
fn results_arrive_in_index_order() {
    let f = Fixture::new();
    let paths: Vec<_> = (0..300)
        .map(|ix| f.write(&format!("dir/{ix:04}.txt"), "x\nneedle\n".repeat(ix % 3)))
        .collect();
    let (found, summary) = f.search(&paths, &literal("needle"));
    let expected: Vec<_> = paths
        .iter()
        .enumerate()
        .filter(|(ix, _)| ix % 3 != 0)
        .map(|(_, path)| path.clone())
        .collect();
    assert_eq!(
        found.iter().map(|f| f.path.clone()).collect::<Vec<_>>(),
        expected
    );
    assert!(!summary.truncated);
}

#[test]
fn the_line_cap_truncates_results() {
    let f = Fixture::new();
    let paths: Vec<_> = (0..4)
        .map(|ix| f.write(&format!("{ix}.txt"), "needle\n".repeat(2_000)))
        .collect();
    let (found, summary) = f.search(&paths, &literal("needle"));
    let total: usize = found.iter().map(|file| file.lines.len()).sum();
    assert_eq!(total, MAX_MATCHED_LINES);
    assert!(summary.truncated);
    assert_eq!(found[0].path, paths[0]);
}

#[test]
fn one_file_reports_matches_beyond_the_line_cap() {
    let f = Fixture::new();
    let paths = [f.write("a.txt", "needle\n".repeat(MAX_MATCHED_LINES + 1))];
    let (found, summary) = f.search(&paths, &literal("needle"));
    assert_eq!(found[0].lines.len(), MAX_MATCHED_LINES);
    assert!(summary.truncated);
}

#[test]
fn exactly_the_line_cap_is_a_complete_result() {
    let f = Fixture::new();
    let paths = [f.write("a.txt", "needle\n".repeat(MAX_MATCHED_LINES))];
    let (found, summary) = f.search(&paths, &literal("needle"));
    assert_eq!(found[0].lines.len(), MAX_MATCHED_LINES);
    assert!(!summary.truncated);
}

#[test]
fn cancelled_search_emits_nothing() {
    let f = Fixture::new();
    let paths = [f.write("a.txt", "needle")];
    let cancellation = Cancellation::default();
    cancellation.cancel();
    let mut emitted = 0;
    let result = search(&f.0, &paths, &literal("needle"), &cancellation, |_| {
        emitted += 1
    });
    assert!(matches!(result, Err(Error::Cancelled)));
    assert_eq!(emitted, 0);
}

#[test]
fn empty_query_returns_without_reading() {
    let mut emitted = 0;
    let summary = search(
        Path::new("/hive-missing-root"),
        &["a".into()],
        &Query::default(),
        &Cancellation::default(),
        |_| emitted += 1,
    )
    .unwrap();
    assert_eq!((emitted, summary.truncated), (0, false));
}

#[test]
fn query_tolerates_missing_fields() {
    let query: Query = serde_json::from_str(r#"{"text":"a","future":1}"#).unwrap();
    assert_eq!(query, literal("a"));
}

fn replaced(query: &Query, text: &str, replacement: &str) -> (String, usize) {
    let edits = Matcher::new(query)
        .unwrap()
        .replacements(text, replacement, usize::MAX, usize::MAX)
        .unwrap();
    (apply_replacements(text, &edits), edits.len())
}

#[test]
fn a_literal_replacement_is_inserted_as_typed() {
    let query = literal("a.b");
    assert_eq!(
        replaced(&query, "a.b axb A.B", "$1 ${x}"),
        ("$1 ${x} axb $1 ${x}".into(), 2)
    );
}

#[test]
fn a_pattern_replacement_expands_groups_and_keeps_unicode_and_crlf() {
    let query = Query {
        text: r"(\w+)=(\d+)$".into(),
        regex: true,
        case_sensitive: true,
        ..Query::default()
    };
    assert_eq!(
        replaced(&query, "ключ=1\r\nb=22\r\nc=x", "${2}:$1"),
        ("1:ключ\r\n22:b\r\nc=x".into(), 2)
    );
}

#[test]
fn empty_matches_and_whole_word_misses_are_left_alone() {
    let empty = Query {
        text: "x*".into(),
        regex: true,
        ..Query::default()
    };
    assert_eq!(replaced(&empty, "abxxc", "-"), ("ab-c".into(), 1));
    let word = Query {
        whole_word: true,
        ..literal("cat")
    };
    assert_eq!(
        replaced(&word, "cat concat cat_", "dog"),
        ("dog concat cat_".into(), 1)
    );
    assert_eq!(replaced(&literal("zz"), "", "y"), (String::new(), 0));
}

#[test]
fn unchanged_output_needs_no_review_budget_even_across_match_boundaries() {
    let matcher = Matcher::new(&Query {
        regex: true,
        ..literal("aaa|a")
    })
    .unwrap();
    // Two individually different edits still produce the original four bytes.
    assert!(matcher.replacements("aaaa", "aa", 0, 0).unwrap().is_empty());
    assert!(
        matcher
            .replacements("aaaa!", "aa", 1, 0)
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        matcher.replacements("aaaaa", "aa", 1, 20),
        Err(Error::ReplaceLimit)
    ));
}

#[test]
fn changed_output_counts_identical_matches_and_the_unmatched_tail() {
    let matcher = Matcher::new(&literal("x")).unwrap();
    assert!(matches!(
        matcher.replacements("xX.", "x", 1, 3),
        Err(Error::ReplaceLimit)
    ));
    assert!(matches!(
        matcher.replacements("xX.", "x", 2, 2),
        Err(Error::ReplaceLimit)
    ));
    let edits = matcher.replacements("xX.", "x", 2, 3).unwrap();
    assert_eq!(edits.len(), 2);
    assert_eq!(apply_replacements("xX.", &edits), "xx.");
}

#[test]
fn capture_expansion_obeys_the_byte_budget_and_regex_interpolation_rules() {
    let query = Query {
        regex: true,
        ..literal(r"(?<word>é+)(?<optional>!)?")
    };
    let matcher = Matcher::new(&query).unwrap();
    let text = format!("{} ét é!", "é".repeat(1024));
    for replacement in [
        "${word}${1}$$${missing}$0",
        "${optional}|${unknown}|$2",
        "$1suffix ${1}suffix ${oops $${word} $$$1",
        "$0",
    ] {
        let expected = matcher.regex.replace_all(&text, replacement);
        let edits = matcher
            .replacements(&text, replacement, 3, expected.len())
            .unwrap();
        assert_eq!(apply_replacements(&text, &edits), expected, "{replacement}");
        let below_budget = matcher.replacements(&text, replacement, 3, expected.len() - 1);
        if expected == text {
            assert!(below_budget.unwrap().is_empty());
        } else {
            assert!(matches!(below_budget, Err(Error::ReplaceLimit)));
        }
    }
}

#[test]
fn the_whole_match_reference_is_an_identity_only_in_regex_mode() {
    let query = literal("x");
    let regex = Matcher::new(&Query {
        regex: true,
        ..query.clone()
    })
    .unwrap();
    let literal = Matcher::new(&query).unwrap();
    for replacement in ["$0", "${0}"] {
        assert!(
            regex
                .replacements("xX", replacement, 0, 0)
                .unwrap()
                .is_empty()
        );
        let edits = literal.replacements("xX", replacement, 2, 10).unwrap();
        assert_eq!(apply_replacements("xX", &edits), replacement.repeat(2));
    }
}

#[test]
fn search_and_replacement_use_the_same_text_for_open_and_closed_files() {
    let f = Fixture::new();
    for (raw, matched) in [
        ("a\r\nb\r\n", r"a\nb"),
        ("\u{feff}a\r\nb\r\n", r"a\nb"),
        ("\u{feff}a\r\nb\n", r"a\r\nb"),
    ] {
        let paths = [f.write("a.txt", raw)];
        let input = crate::files::Snapshot::parse(&paths[0], raw.as_bytes()).unwrap();
        for pattern in [r"a\nb", r"a\r\nb"] {
            let query = Query {
                text: pattern.into(),
                regex: true,
                ..Query::default()
            };
            let (closed, _) = f.search(&paths, &query);
            let mut open = Vec::new();
            search_with_buffers(
                &f.0,
                &paths,
                &query,
                &Cancellation::default(),
                |_| Some(input.text()),
                |file| open.push(file),
            )
            .unwrap();
            let matcher = Matcher::new(&query).unwrap();
            let edits = matcher.replacements(&input.text(), "x", 1, 100).unwrap();
            assert_eq!(closed, open);
            assert_eq!(closed.len(), usize::from(pattern == matched));
            assert_eq!(edits.len(), closed.len());
            if let Some(file) = closed.first() {
                let row = &file.lines[0];
                assert_eq!((row.line, row.column), (0, 0));
                assert_eq!(row.end, Some(lsp_types::Position::new(1, 1)));
                let replaced = apply_replacements(&input.text(), &edits);
                assert_eq!(input.encode(&replaced), raw.replace("a\r\nb", "x"));
            }
        }
    }
}
