use super::{Disk, Path, byte_edits, position, relative_uri};
use lsp_types::{Position, Range, TextEdit};

#[test]
fn rename_rejects_git_parent_and_sibling_worktrees() {
    let root = Path::new("/work");
    for bad in [
        "/work/.git/config",
        "/work/.GiT/config",
        "/work/../a",
        "/work2/file",
        "/work",
    ] {
        assert!(relative_uri(root, &position::uri(Path::new(bad)).unwrap()).is_none());
    }
    assert_eq!(
        relative_uri(root, &position::uri(Path::new("/work/src/a.tsx")).unwrap()).unwrap(),
        Path::new("src/a.tsx")
    );
}

#[test]
fn rename_only_uses_unsaved_text_known_to_the_requesting_server() {
    let disk = Disk::parse(Path::new("a.ts"), b"disk").unwrap();
    let mut source = super::OpenVersion {
        text: "unsaved".into(),
        disk: disk.clone(),
        version: None,
    };
    assert!(super::rename_source(&disk, Some(&source), None).is_err());
    source.text = "disk".into();
    assert!(super::rename_source(&disk, Some(&source), Some(1)).is_err());
    assert_eq!(
        super::rename_source(&disk, Some(&source), None).unwrap(),
        "disk"
    );
    source.text = "unsaved".into();
    source.version = Some(1);
    assert_eq!(
        super::rename_source(&disk, Some(&source), Some(1)).unwrap(),
        "unsaved"
    );
}

#[test]
fn server_edits_become_sorted_byte_ranges_or_are_refused() {
    let edit = |line, from, to, text: &str| TextEdit {
        range: Range::new(Position::new(line, from), Position::new(line, to)),
        new_text: text.into(),
    };
    let before = "λx = 1\nx += x\n";
    let edits = [edit(1, 5, 6, "y"), edit(0, 1, 2, "y"), edit(1, 0, 1, "y")];
    assert_eq!(
        byte_edits(before, &edits).unwrap(),
        [(2..3, "y".into()), (8..9, "y".into()), (13..14, "y".into())]
    );
    assert!(byte_edits(before, &[edit(9, 0, 1, "y")]).is_none());
}
