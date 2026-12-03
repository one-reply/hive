use super::{Disk, Matcher, OpenText, Query, preview_files};
use std::{collections::BTreeMap, path::Path, path::PathBuf};

fn disk(text: &str) -> Disk {
    Disk::parse(Path::new("a.txt"), text.as_bytes()).unwrap()
}

fn matcher(text: &str) -> Matcher {
    Matcher::new(&Query {
        text: text.into(),
        ..Query::default()
    })
    .unwrap()
}

fn paths(names: &[&str]) -> Vec<PathBuf> {
    names.iter().map(PathBuf::from).collect()
}

#[test]
fn an_open_buffer_is_replaced_in_its_unsaved_text_and_unchanged_files_are_left_out() {
    let mut open = BTreeMap::new();
    open.insert(
        PathBuf::from("open.txt"),
        OpenText {
            text: "old unsaved old".into(),
            disk: disk("old"),
        },
    );
    let read = |path: &Path| {
        Ok(disk(match path.to_str() {
            Some("open.txt") => "old",
            Some("same.txt") => "new already",
            _ => "keep old\r\n",
        }))
    };
    let files = preview_files(
        &paths(&["open.txt", "same.txt", "closed.txt"]),
        &open,
        read,
        &matcher("old"),
        "new",
    )
    .unwrap();
    let summary: Vec<_> = files
        .iter()
        .map(|f| (f.path.to_str().unwrap(), f.after.as_str(), f.edits.len()))
        .collect();
    assert_eq!(
        summary,
        [
            ("open.txt", "new unsaved new", 2),
            // The disk text is normalized as the editor would load it.
            ("closed.txt", "keep new\n", 1)
        ]
    );
}

#[test]
fn a_buffer_whose_file_changed_on_disk_refuses_the_whole_preview() {
    let mut open = BTreeMap::new();
    open.insert(
        PathBuf::from("a.txt"),
        OpenText {
            text: "old".into(),
            disk: disk("old"),
        },
    );
    let read = |_: &Path| Ok(disk("an agent rewrote this"));
    let error = preview_files(&paths(&["a.txt"]), &open, read, &matcher("old"), "new");
    assert!(error.unwrap_err().contains("changed on disk"));
}

#[test]
fn no_match_left_and_a_failed_read_are_errors_not_empty_previews() {
    let none = preview_files(
        &paths(&["a.txt"]),
        &BTreeMap::new(),
        |_: &Path| Ok(disk("nothing here")),
        &matcher("old"),
        "new",
    );
    assert!(none.unwrap_err().starts_with("Nothing to replace"));
    let unreadable = preview_files(
        &paths(&["a.txt"]),
        &BTreeMap::new(),
        |_: &Path| Err("denied".to_owned()),
        &matcher("old"),
        "new",
    );
    assert_eq!(unreadable.unwrap_err(), "denied");
}

#[test]
fn an_exactly_full_preview_skips_an_unchanged_file_and_refuses_one_more_edit() {
    let full = "X".repeat(super::EDIT_LIMIT);
    let unchanged = "x".repeat(super::EDIT_LIMIT + 1);
    let read = |path: &Path| {
        Ok(disk(match path.to_str().unwrap() {
            "full" => &full,
            "same" => &unchanged,
            _ => "X",
        }))
    };
    let open = BTreeMap::new();
    let matcher = matcher("x");
    let files = preview_files(&paths(&["full", "same"]), &open, read, &matcher, "x").unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].edits.len(), super::EDIT_LIMIT);
    let error = preview_files(
        &paths(&["full", "same", "extra"]),
        &open,
        read,
        &matcher,
        "x",
    )
    .unwrap_err();
    assert!(error.contains("Too many matches"));
}
