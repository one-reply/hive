use super::*;

#[test]
fn linux_names_are_case_sensitive_and_local_names_keep_their_matching_rule() {
    let host = Host::Ssh {
        target: "home".into(),
    };
    assert!(!name_taken(&host, [Path::new("README")], "readme", None));
    assert!(name_taken(&host, [Path::new("README")], "README", None));
    assert!(name_taken(
        &Host::Local,
        [Path::new("README")],
        "readme",
        None
    ));
}
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::{
    fs,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);

pub(super) struct Fixture(pub(super) PathBuf);
impl Fixture {
    pub(super) fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "hive-file-mutations-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn create_move_and_delete_preserve_content_and_never_replace() {
    let f = Fixture::new();
    create_directory(&Host::Local, &f.0, Path::new("папка")).unwrap();
    create_file(&Host::Local, &f.0, Path::new("папка/a b.rs")).unwrap();
    fs::write(f.0.join("папка/a b.rs"), "draft").unwrap();
    assert!(create_file(&Host::Local, &f.0, Path::new("папка/a b.rs")).is_err());
    move_entry(
        &Host::Local,
        &f.0,
        Path::new("папка/a b.rs"),
        Path::new("moved.rs"),
    )
    .unwrap();
    fs::write(f.0.join("exists"), "safe").unwrap();
    assert!(
        move_entry(
            &Host::Local,
            &f.0,
            Path::new("moved.rs"),
            Path::new("exists")
        )
        .is_err()
    );
    assert_eq!(fs::read_to_string(f.0.join("exists")).unwrap(), "safe");
    assert_eq!(fs::read_to_string(f.0.join("moved.rs")).unwrap(), "draft");
    delete_entry(&Host::Local, &f.0, Path::new("папка")).unwrap();
    delete_entry(&Host::Local, &f.0, Path::new("moved.rs")).unwrap();
}

#[test]
fn invalid_roots_symlinks_and_nested_repositories_are_protected() {
    let f = Fixture::new();
    fs::create_dir(f.0.join("safe")).unwrap();
    symlink("safe", f.0.join("link")).unwrap();
    for path in ["", "../outside", ".git/config", "/absolute", "link/file"] {
        assert!(
            create_file(&Host::Local, &f.0, Path::new(path)).is_err(),
            "{path}"
        );
    }
    assert!(delete_entry(&Host::Local, &f.0, Path::new("")).is_err());
    assert!(delete_entry(&Host::Local, &f.0, Path::new("link")).is_err());
    fs::create_dir_all(f.0.join("nested/.git")).unwrap();
    fs::write(f.0.join("nested/keep"), "safe").unwrap();
    assert!(delete_entry(&Host::Local, &f.0, Path::new("nested")).is_err());
    assert!(f.0.join("nested/keep").exists());
    assert!(
        move_entry(
            &Host::Local,
            &f.0,
            Path::new("safe"),
            Path::new("safe/child")
        )
        .is_err()
    );
}

#[test]
fn recursive_delete_never_follows_symlinks() {
    let f = Fixture::new();
    fs::create_dir(f.0.join("keep")).unwrap();
    fs::write(f.0.join("keep/a"), "safe").unwrap();
    fs::create_dir(f.0.join("remove")).unwrap();
    symlink("../keep", f.0.join("remove/link")).unwrap();
    delete_entry(&Host::Local, &f.0, Path::new("remove")).unwrap();
    assert_eq!(fs::read_to_string(f.0.join("keep/a")).unwrap(), "safe");
}

#[test]
fn case_only_rename_preserves_data() {
    let f = Fixture::new();
    fs::write(f.0.join("lower.rs"), "source").unwrap();
    move_entry(
        &Host::Local,
        &f.0,
        Path::new("lower.rs"),
        Path::new("LOWER.rs"),
    )
    .unwrap();
    assert_eq!(fs::read_to_string(f.0.join("LOWER.rs")).unwrap(), "source");
    assert!(
        fs::read_dir(&f.0)
            .unwrap()
            .any(|p| p.unwrap().file_name() == "LOWER.rs")
    );
}

#[test]
fn inline_names_do_not_become_paths() {
    for name in [
        "",
        ".",
        "..",
        "../escape",
        "a/b",
        ".GIT",
        "a\0b",
        ".hive-write-x",
    ] {
        assert!(entry_path(Path::new("src"), name).is_err(), "{name:?}");
    }
    assert_eq!(
        entry_path(Path::new("src"), "тест file.rs").unwrap(),
        Path::new("src/тест file.rs")
    );
}

#[test]
fn relocated_file_paths_have_no_trailing_separator() {
    let from = Path::new("src/old.rs");
    let to = Path::new("src/new.ts");
    assert_eq!(
        relocated_path(from, from, to).unwrap().as_os_str(),
        to.as_os_str()
    );
    assert_eq!(
        relocated_path(
            Path::new("src/deep/file.rs"),
            Path::new("src"),
            Path::new("lib")
        )
        .unwrap(),
        Path::new("lib/deep/file.rs")
    );
    assert_eq!(
        relocated_path(
            Path::new("src-other/file.rs"),
            Path::new("src"),
            Path::new("lib")
        ),
        None
    );
}

#[test]
fn inaccessible_parent_and_partial_delete_keep_surviving_data() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let locked = f.0.join("folder/locked");
    fs::create_dir_all(&locked).unwrap();
    fs::write(locked.join("keep"), "survivor").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    let create = create_file(&Host::Local, &f.0, Path::new("folder/locked/new"));
    let delete = delete_entry(&Host::Local, &f.0, Path::new("folder"));
    // Restore permissions before assertions so a failed check still cleans its fixture.
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(create.is_err());
    assert!(matches!(delete, Err(FileError::PartialDelete { .. })));
    assert_eq!(fs::read_to_string(locked.join("keep")).unwrap(), "survivor");
}

#[test]
fn batched_ignore_rules_preserve_spaces_and_unicode() {
    let f = Fixture::new();
    let git = |args: &[&str]| {
        crate::git::testing::run(&f.0, args);
    };
    crate::git::testing::init(&f.0);
    fs::write(f.0.join(".gitignore"), "ignored/\n*.cache\n").unwrap();
    fs::create_dir(f.0.join("ignored")).unwrap();
    fs::write(f.0.join("ignored/з пробілом.rs"), "x").unwrap();
    fs::write(f.0.join("tracked.cache"), "x").unwrap();
    git(&["add", "-f", "tracked.cache"]);
    let paths = [
        "ignored",
        "ignored/з пробілом.rs",
        "tracked.cache",
        ".gitignore",
    ]
    .map(PathBuf::from);
    let ignored = super::super::decorations::ignored(&Host::Local, &f.0, &paths).unwrap();
    assert_eq!(
        ignored,
        [paths[0].clone(), paths[1].clone()].into_iter().collect()
    );
}

#[test]
fn submodule_contents_do_not_hide_ignored_paths_in_the_parent_repository() {
    use crate::git::testing::{init, run};
    let f = Fixture::new();
    let (parent, child) = (f.0.join("parent"), f.0.join("child"));
    init(&child);
    fs::write(child.join("file.cache"), "tracked by child").unwrap();
    run(&child, &["add", "file.cache"]);
    run(&child, &["commit", "-qm", "child"]);
    init(&parent);
    run(
        &parent,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "../child",
            "lib",
        ],
    );
    fs::write(parent.join(".gitignore"), "*.cache\n").unwrap();
    fs::create_dir(parent.join("lib-other")).unwrap();
    fs::write(parent.join("lib-other/file.cache"), "ignored").unwrap();
    let paths = ["lib", "lib/file.cache", "lib-other/file.cache"].map(PathBuf::from);
    let ignored = super::super::decorations::ignored(&Host::Local, &parent, &paths).unwrap();
    assert_eq!(ignored, [paths[2].clone()].into_iter().collect());
}

#[test]
fn name_taken_matches_siblings_ignoring_case() {
    let siblings = [Path::new("src/main.rs"), Path::new("src/Lib.rs")];
    assert!(name_taken(&Host::Local, siblings, "main.rs", None));
    assert!(name_taken(&Host::Local, siblings, "lib.RS", None));
    assert!(!name_taken(&Host::Local, siblings, "mod.rs", None));
    assert!(!name_taken(&Host::Local, siblings, "main", None));
}

#[test]
fn name_taken_skips_the_entry_being_renamed() {
    let siblings = [Path::new("src/main.rs"), Path::new("src/lib.rs")];
    let renaming = Some(Path::new("src/main.rs"));
    assert!(!name_taken(&Host::Local, siblings, "main.rs", renaming));
    assert!(!name_taken(&Host::Local, siblings, "Main.rs", renaming));
    assert!(name_taken(&Host::Local, siblings, "lib.rs", renaming));
}

#[test]
fn name_taken_is_false_without_a_listing() {
    assert!(!name_taken(&Host::Local, [], "main.rs", None));
    assert!(!name_taken(&Host::Local, [Path::new("тест.rs")], "", None));
}

#[test]
#[cfg(any(feature = "desktop", feature = "remote-helper"))]
fn cleanup_removes_only_the_owned_directory_and_never_follows_substitutions() {
    let root = Fixture::new();
    let other = Fixture::new();
    let relative = Path::new("pipeline-runs/23");
    let runs = root.0.join("pipeline-runs");
    let folder = root.0.join(relative);
    fs::create_dir(other.0.join("23")).unwrap();
    let evidence = other.0.join("23/proof.png");
    fs::write(&evidence, b"preserve").unwrap();
    symlink(&other.0, &runs).unwrap();
    assert!(ensure_directory(&root.0, relative).is_err());
    assert!(delete_directory(&root.0, relative).is_err());
    fs::remove_file(&runs).unwrap();
    fs::create_dir(&runs).unwrap();
    symlink(other.0.join("23"), &folder).unwrap();
    assert!(ensure_directory(&root.0, relative).is_err());
    assert!(delete_directory(&root.0, relative).is_err());
    fs::remove_file(&folder).unwrap();
    fs::write(&folder, b"not a folder").unwrap();
    assert!(delete_directory(&root.0, relative).is_err());
    fs::remove_file(&folder).unwrap();
    ensure_directory(&root.0, relative).unwrap();
    ensure_directory(&root.0, relative).unwrap();
    fs::write(folder.join("pay.png"), b"png").unwrap();
    symlink(&other.0, folder.join("linked")).unwrap();
    delete_directory(&root.0, relative).unwrap();
    assert!(!folder.exists());
    delete_directory(&root.0, relative).unwrap();
    assert_eq!(fs::read(evidence).unwrap(), b"preserve");
}
