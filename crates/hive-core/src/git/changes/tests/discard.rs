use super::*;

fn discard(repo: &Repo, kind: Discard, paths: &[&str]) -> Result<Option<Synced>, GitError> {
    let paths = paths.iter().map(|path| (*path).into()).collect();
    repo.action(kind.preview(&Host::Local, &repo.0, paths)?)
}

#[test]
fn bulk_actions_only_touch_the_confirmed_paths_and_preserve_the_index() {
    let repo = Repo::new();
    repo.write("partial", "base");
    repo.write("missing", "restore me");
    repo.write(".gitignore", "*.ignored\n");
    repo.commit();
    repo.write("partial", "staged");
    repo.git(&["add", "partial"]);
    repo.write("partial", "unstaged");
    std::fs::remove_file(repo.0.join("missing")).unwrap();
    let names = ["keep", "keep.ignored", ":(glob)*", "-new\nfile"];
    for path in names {
        repo.write(path, "new");
    }
    discard(&repo, Discard::Restore, &["partial", "missing"]).unwrap();
    assert_eq!(
        std::fs::read_to_string(repo.0.join("partial")).unwrap(),
        "staged"
    );
    assert_eq!(repo.git(&["show", ":partial"]), "staged");
    assert_eq!(
        std::fs::read_to_string(repo.0.join("missing")).unwrap(),
        "restore me"
    );
    assert!(names.iter().all(|path| repo.0.join(path).exists()));

    discard(&repo, Discard::Delete, &names[2..]).unwrap();
    assert!(names[..2].iter().all(|path| repo.0.join(path).exists()));
    assert!(names[2..].iter().all(|path| !repo.0.join(path).exists()));
}

#[test]
fn a_file_added_with_intent_to_add_is_never_emptied() {
    let repo = Repo::new();
    repo.write("tracked", "base");
    repo.commit();
    // What an agent runs before `git diff` shows a new file.
    repo.write("new", "agent work");
    repo.git(&["add", "-N", "new"]);
    let status = status::read(&Host::Local, &repo.0).unwrap();
    let new = status.files.iter().find(|file| file.path == "new").unwrap();

    assert_eq!(Discard::for_file(new), None);
    assert!(discard(&repo, Discard::Restore, &["new"]).is_err());
    assert_eq!(
        std::fs::read_to_string(repo.0.join("new")).unwrap(),
        "agent work"
    );
}

#[test]
fn a_changed_group_aborts_the_whole_selection_before_mutation() {
    let repo = Repo::new();
    repo.write("tracked", "base");
    repo.commit();
    repo.write("tracked", "edit");
    repo.write("untracked", "new");
    assert!(discard(&repo, Discard::Restore, &["tracked", "untracked"]).is_err());
    assert!(discard(&repo, Discard::Delete, &["untracked", "tracked"]).is_err());
    assert_eq!(
        std::fs::read_to_string(repo.0.join("tracked")).unwrap(),
        "edit"
    );
    assert!(repo.0.join("untracked").exists());
}

#[test]
fn restore_refuses_to_overwrite_ignored_files_blocking_checkout() {
    let repo = Repo::new();
    repo.write("entry", "tracked");
    repo.write(".gitignore", "*.ignored\n");
    repo.commit();
    std::fs::remove_file(repo.0.join("entry")).unwrap();
    std::fs::create_dir(repo.0.join("entry")).unwrap();
    repo.write("entry/new.ignored", "keep");
    assert!(discard(&repo, Discard::Restore, &["entry"]).is_err());
    assert!(repo.0.join("entry/new.ignored").exists());
}

#[test]
fn clean_does_not_descend_into_a_replacement_directory() {
    let repo = Repo::new();
    std::fs::create_dir(repo.0.join("new")).unwrap();
    repo.write("new/arrived", "keep");
    repo.write("other", "delete");
    super::super::discard::delete_untracked(&Host::Local, &repo.0, &["new".into(), "other".into()])
        .unwrap();
    assert!(repo.0.join("new/arrived").exists());
    assert!(!repo.0.join("other").exists());
}

#[test]
fn discard_refuses_a_changed_file_with_the_same_status() {
    let repo = Repo::new();
    repo.write("tracked", "base");
    repo.commit();
    for (name, kind) in [("new", Discard::Delete), ("tracked", Discard::Restore)] {
        repo.write(name, "A");
        let s = status::read(&Host::Local, &repo.0).unwrap();
        let file = s.files.iter().find(|f| f.path == name).unwrap();
        assert_eq!(Discard::for_file(file), Some(kind));
        let action = kind
            .preview(&Host::Local, &repo.0, vec![file.path.clone()])
            .unwrap();
        repo.write(name, "agent B");
        assert!(repo.action(action).unwrap_err().to_string().contains(name));
    }
    for name in ["new", "tracked"] {
        assert_eq!(
            std::fs::read_to_string(repo.0.join(name)).ok().as_deref(),
            Some("agent B")
        );
    }
}

#[test]
fn one_changed_file_protects_the_entire_selection_including_earlier_clean_batches() {
    for kind in [Discard::Delete, Discard::Restore] {
        let repo = Repo::new();
        let selected: Vec<_> = (0..10).map(|i| format!("file-{i}")).collect();
        if kind == Discard::Restore {
            for path in &selected {
                repo.write(path, "base");
            }
            repo.commit();
        }
        for path in &selected {
            repo.write(path, "user");
        }
        let action = kind
            .preview(&Host::Local, &repo.0, selected.clone())
            .unwrap();
        repo.write("file-9", "edit");
        assert!(
            repo.action(action)
                .unwrap_err()
                .to_string()
                .contains("file-9")
        );
        for path in &selected {
            let text = if path == "file-9" { "edit" } else { "user" };
            assert_eq!(std::fs::read_to_string(repo.0.join(path)).unwrap(), text);
        }
    }
}

#[test]
fn restore_refuses_an_index_edit_even_when_the_working_copy_has_the_same_bytes() {
    let repo = Repo::new();
    repo.write("file", "base");
    repo.commit();
    repo.write("file", "working");
    let action = Discard::Restore
        .preview(&Host::Local, &repo.0, vec!["file".into()])
        .unwrap();
    repo.write("file", "new index");
    repo.git(&["add", "file"]);
    repo.write("file", "working");
    assert!(
        repo.action(action)
            .unwrap_err()
            .to_string()
            .contains("file")
    );
    assert_eq!(repo.git(&["show", ":file"]), "new index");
    assert_eq!(
        std::fs::read_to_string(repo.0.join("file")).unwrap(),
        "working"
    );
}

#[test]
fn delete_checks_type_and_symlink_target_and_rejects_an_old_unbound_action() {
    use std::os::unix::fs::symlink;
    let repo = Repo::new();
    let path = repo.0.join("entry");
    let preview = || {
        Discard::Delete
            .preview(&Host::Local, &repo.0, vec!["entry".into()])
            .unwrap()
    };
    repo.write("entry", "same");
    let file = preview();
    std::fs::remove_file(&path).unwrap();
    symlink("same", &path).unwrap();
    assert!(repo.action(file).is_err());
    let link = preview();
    std::fs::remove_file(&path).unwrap();
    symlink("other", &path).unwrap();
    assert!(repo.action(link).is_err());
    let old = serde_json::from_str(r#"{"Discard":{"kind":"Delete","paths":["entry"]}}"#).unwrap();
    assert!(repo.action(old).is_err());
    assert_eq!(std::fs::read_link(path).unwrap(), Path::new("other"));
}
