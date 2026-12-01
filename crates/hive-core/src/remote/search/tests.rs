use super::*;
use crate::files::{
    content_search::{BufferPath, LineMatch, Query},
    exclusions::{Exclusions, Scope},
};
use std::fs;

fn query(root: PathBuf) -> WorktreeQuery {
    WorktreeQuery {
        root,
        folder: "src".into(),
        query: Query {
            text: "needle".into(),
            whole_word: true,
            ..Default::default()
        },
        scope: Scope::new(Exclusions::new(&["vendor".into()]).0, false),
        buffers: vec![
            ("src/b", false),
            ("src/new", true),
            ("src/clean", false),
            ("src/vendor/draft", true),
        ]
        .into_iter()
        .map(|(p, dirty)| BufferPath {
            path: p.into(),
            dirty,
        })
        .collect(),
    }
}

fn buffer(path: &Path) -> Option<String> {
    Some(match path.to_str()? {
        "src/b" => "🙂 NEEDLE in unsaved tab".into(),
        "src/new" | "src/clean" | "src/vendor/draft" => "needle draft".into(),
        _ => return None,
    })
}

fn decode(query: &WorktreeQuery, bytes: &[u8]) -> (Vec<FileMatches>, WorktreeSummary) {
    let matcher = Matcher::new(&query.query).unwrap();
    let mut receiver = Receiver::new(query, &matcher);
    let mut frames = protocol::FrameStream::default();
    let mut found = Vec::new();
    for chunk in bytes.chunks(7) {
        frames
            .push(chunk, |event| {
                receiver.accept(event, buffer, |file| found.push(file))
            })
            .unwrap();
    }
    frames.finish().unwrap();
    (found, receiver.done.unwrap())
}

#[test]
fn streamed_search_matches_local_scope_overlays_and_navigation_without_shipping_draft_text() {
    let root = std::env::temp_dir().join(format!("hive-search-stream-{}", std::process::id()));
    crate::git::testing::init(&root);
    fs::create_dir_all(root.join("src/vendor")).unwrap();
    for (name, text) in [
        ("other", "needle"),
        (".gitignore", "src/clean\nsrc/new\nsrc/build/\n"),
        ("src/a", "a needle"),
        ("src/b", "old needle\nstale needle"),
        ("src/z", "needle"),
        ("src/clean", "ignored needle"),
        ("src/vendor/skipped", "needle"),
    ] {
        fs::write(root.join(name), text).unwrap();
    }
    fs::create_dir(root.join("src/build")).unwrap();
    fs::write(root.join("src/build/output"), "needle").unwrap();
    crate::git::testing::run(&root, &["add", "src/a"]);
    let mut query = query(root.clone());
    for include_ignored in [false, true] {
        query.scope = Scope::new(Exclusions::new(&["vendor".into()]).0, include_ignored);
        let mut local = Vec::new();
        let summary = query
            .clone()
            .run(&Host::Local, &Cancellation::default(), buffer, |f| {
                local.push(f)
            })
            .unwrap();
        let input = protocol::encode(&Request::Search(query.clone())).unwrap();
        let mut wire = b"hello from ssh\n".to_vec();
        super::super::service::serve(&mut input.as_slice(), &mut wire).unwrap();
        assert!(!String::from_utf8_lossy(&wire).contains("unsaved tab"));
        assert!(!String::from_utf8_lossy(&wire).contains("stale needle"));
        // The helper has finished. Give the client different disk contents at exactly
        // the same absolute path to catch any local re-index or fallback read.
        fs::write(root.join("src/a"), "client file without a match").unwrap();
        let (found, remote) = decode(&query, &wire);
        let host_file = found.iter().find(|f| f.path == Path::new("src/a")).unwrap();
        assert_eq!(host_file.lines[0].preview, "a needle");
        fs::write(root.join("src/a"), "a needle").unwrap();
        assert_eq!((found.as_slice(), remote), (local.as_slice(), summary));
        let paths: Vec<_> = found.iter().map(|f| f.path.to_str().unwrap()).collect();
        assert_eq!(paths.contains(&"src/build/output"), include_ignored);
        assert_eq!(paths.contains(&"src/clean"), include_ignored);
        assert!(paths.contains(&"src/new"));
        assert!(!paths.iter().any(|p| p.contains("vendor")));
        let edited = found.iter().find(|f| f.path == Path::new("src/b")).unwrap();
        assert_eq!(edited.lines.len(), 1);
        assert_eq!(edited.lines[0].column, 2);
    }
    fs::remove_dir_all(root).unwrap();
}

fn disk(path: &str, count: usize) -> Event {
    Event::Disk(FileMatches {
        path: path.into(),
        lines: (0..count)
            .map(|ix| LineMatch {
                line: ix as u32,
                column: 0,
                end: None,
                preview: "x".into(),
                ranges: std::iter::once(0..1).collect(),
            })
            .collect(),
    })
}

#[test]
fn disk_and_open_buffer_share_one_ordered_result_cap() {
    let query = query("/remote".into());
    let matcher = Matcher::new(&query.query).unwrap();
    let mut receiver = Receiver::new(&query, &matcher);
    let mut found = Vec::new();
    for event in [
        disk("src/a", MAX_MATCHED_LINES - 1),
        Event::Buffer("src/b".into()),
        disk("src/z", 1),
        Event::Finished(WorktreeSummary::default()),
    ] {
        receiver.accept(event, buffer, |f| found.push(f)).unwrap();
    }
    assert!(receiver.done.unwrap().truncated);
    assert_eq!(found.len(), 2);
    assert_eq!(found[1].path, Path::new("src/b"));
}

#[test]
fn malformed_results_cannot_open_another_path_or_slice_an_invalid_preview() {
    let query = query("/remote".into());
    let matcher = Matcher::new(&query.query).unwrap();
    let Event::Disk(mut bad_range) = disk("src/a", 1) else {
        panic!()
    };
    bad_range.lines[0].preview = "🙂".into();
    for bad in [
        disk("../escape", 1),
        disk("/absolute", 1),
        disk("other/file", 1),
        disk("src/b", 1),
        Event::Buffer("src/other".into()),
        disk("src/vendor/x", 1),
        Event::Disk(bad_range),
    ] {
        let mut receiver = Receiver::new(&query, &matcher);
        assert!(receiver.accept(bad, buffer, |_| panic!()).is_err());
    }
    let mut receiver = Receiver::new(&query, &matcher);
    receiver.accept(disk("src/z", 1), buffer, |_| {}).unwrap();
    assert!(
        receiver
            .accept(disk("src/a", 1), buffer, |_| panic!())
            .is_err()
    );
}

#[test]
fn frames_reject_truncation_trailing_bytes_late_banner_and_oversized_length() {
    let bytes = protocol::encode(&Event::Finished(Default::default())).unwrap();
    let accept = |_: Event| Ok(());
    let mut frames = protocol::FrameStream::default();
    frames.push(&bytes[..bytes.len() - 1], accept).unwrap();
    assert!(frames.finish().is_err());
    let mut frames = protocol::FrameStream::default();
    frames.push(&bytes, accept).unwrap();
    frames.push(b"x", accept).unwrap();
    assert!(frames.finish().is_err());
    assert!(
        protocol::FrameStream::default()
            .push(&vec![b'x'; 9000], accept)
            .is_err()
    );
    assert!(
        protocol::FrameStream::default()
            .push(b"HIVE-REMOTE\n\xff\xff\xff\xff", accept)
            .is_err()
    );
}
