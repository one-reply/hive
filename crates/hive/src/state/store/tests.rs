// No glob import of `super`: it re-exports `gpui_kit::test`, which `#[gpui::test]` expands to.
use super::Store;
use super::startup::open;
use gpui_kit as gpui;
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use hive_core::state::{Access, LoadedState, Recovery, RecoveryCause, State};
use std::sync::{Arc, Mutex};

/// A store whose saves are recorded instead of written, opened on `recovery`. It keeps no
/// editor drafts, so nothing here names the data folder.
fn store(
    recovery: Option<RecoveryCause>,
    access: Access,
    cx: &mut TestAppContext,
) -> (Entity<Store>, Arc<Mutex<Vec<State>>>) {
    let mut state = State::default();
    state.settings.set_git_panel_width(480.);
    let loaded = LoadedState {
        state,
        recovery: recovery.map(|cause| Recovery {
            backup: "/backup/state.original.json".into(),
            cause,
        }),
    };
    let opened = open(Ok(loaded), access);
    let saved = Arc::new(Mutex::new(Vec::new()));
    let written = saved.clone();
    let store = cx.new(|cx| {
        Store::start(
            opened,
            None,
            move |state| {
                written.lock().unwrap().push(state.clone());
                Ok(())
            },
            cx,
        )
    });
    cx.run_until_parked();
    (store, saved)
}

#[gpui::test]
fn a_session_that_can_only_keep_drafts_still_holds_the_folder(cx: &mut TestAppContext) {
    use hive_core::state::StateError;
    let folder = std::env::temp_dir().join(format!("hive-draft-lock-{}", std::process::id()));
    for (name, loaded) in [
        (
            "unreadable",
            Err(StateError::Io {
                operation: "read",
                path: folder.join("state.json"),
                source: std::io::Error::other("denied"),
            }),
        ),
        (
            "newer",
            Ok(LoadedState {
                state: State::default(),
                recovery: Some(Recovery {
                    backup: folder.join("backup"),
                    cause: RecoveryCause::Newer { version: u32::MAX },
                }),
            }),
        ),
    ] {
        let directory = folder.join(name);
        let opened = open(loaded, Access::acquire_in(&directory));
        let store = cx.new(|cx| {
            Store::start(
                opened,
                Some(directory.join("drafts")),
                |_| panic!("must not overwrite the original state"),
                cx,
            )
        });
        assert!(!store.read_with(cx, |store, _| store.can_save()));
        assert!(
            matches!(Access::acquire_in(&directory), Access::Held),
            "{name}"
        );
    }
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_file_with_unreadable_parts_is_rewritten_before_anything_changes(cx: &mut TestAppContext) {
    for cause in [
        RecoveryCause::Corrupt,
        RecoveryCause::Partial(vec!["settings.sidebar_width".into()]),
    ] {
        let (_store, saved) = store(Some(cause), Access::Unguarded, cx);
        let saved = saved.lock().unwrap();
        assert_eq!(saved.len(), 1, "the next launch must find a readable file");
        assert_eq!(saved[0].settings.git_panel_width(), 480.);
    }
}

#[gpui::test]
fn a_file_that_read_cleanly_or_is_not_this_sessions_to_write_is_left_alone(
    cx: &mut TestAppContext,
) {
    let partial = || Some(RecoveryCause::Partial(vec!["settings".into()]));
    for (recovery, access) in [
        (None, Access::Unguarded),
        (partial(), Access::Held),
        (
            Some(RecoveryCause::Newer { version: 99 }),
            Access::Unguarded,
        ),
    ] {
        let (store, saved) = store(recovery, access, cx);
        assert!(saved.lock().unwrap().is_empty());
        // And a session without a writer stays without one.
        store.update(cx, |store, cx| store.set_git_panel_width(500., cx));
        cx.run_until_parked();
        let writes = store.read_with(cx, |store, _| store.can_save());
        assert_eq!(saved.lock().unwrap().len(), usize::from(writes));
    }
}

#[gpui::test]
fn a_dictation_edit_is_saved_only_when_it_changes_the_recipe(cx: &mut TestAppContext) {
    use hive_core::llm::Provider;
    let (store, saved) = store(None, Access::Unguarded, cx);
    let edit = |cx: &mut TestAppContext, provider| {
        store.update(cx, |store, cx| {
            store.edit_dictation(cx, |recipe| recipe.set_provider(Some(provider)))
        });
        cx.run_until_parked();
    };
    edit(cx, Provider::OpenRouter);
    assert_eq!(saved.lock().unwrap().len(), 1);
    assert_eq!(
        saved.lock().unwrap()[0].settings.dictation.provider(),
        Some(Provider::OpenRouter)
    );
    // The same choice again leaves the file alone.
    edit(cx, Provider::OpenRouter);
    store.update(cx, |store, cx| {
        assert!(
            store
                .edit_dictation(cx, |recipe| recipe.set_prompt(String::new()))
                .is_err()
        );
    });
    cx.run_until_parked();
    assert_eq!(saved.lock().unwrap().len(), 1);
    let provider = store.read_with(cx, |store, _| store.state.settings.dictation.provider());
    assert_eq!(provider, Some(Provider::OpenRouter));
}

fn remote_layout(
    host: &hive_core::host::Host,
    id: &hive_core::remote::pty::Id,
) -> hive_core::state::workspace::ProjectWorkspace {
    serde_json::from_value(serde_json::json!({
        "project": "/repo", "host": host, "layout": {
            "kind": "split", "axis": "horizontal", "children": [
                {"kind":"leaf","value":{"items":[{"kind":"terminal","panes":{
                    "kind":"split","axis":"vertical","children":[
                        {"kind":"leaf","value":{"directory":"/repo","remote_pty":id}}
                    ]
                }}]}}
            ]
        }
    }))
    .unwrap()
}

#[gpui::test]
fn remote_launch_requires_a_successful_save_of_its_exact_host_and_pane(cx: &mut TestAppContext) {
    use hive_core::{host::Host, remote::pty::Id};
    let host = Host::Ssh {
        target: "fixture".into(),
    };
    let id = Id::fresh();
    let (store, written) = store(None, Access::Unguarded, cx);
    let ready = store.read_with(cx, |store, _| store.remote_pty_checkpoint(&host, &id));
    for (saved_host, saved_id) in [(&Host::Local, &id), (&host, &Id::fresh())] {
        store.update(cx, |store, cx| {
            store.set_project_workspace(remote_layout(saved_host, saved_id), cx)
        });
        cx.run_until_parked();
        assert!(ready.is_empty());
    }
    // Both changes reach the queue before the background writer takes its next snapshot.
    store.update(cx, |store, cx| {
        store.set_project_workspace(remote_layout(&host, &id), cx);
        store.set_project_workspace(remote_layout(&host, &Id::fresh()), cx);
    });
    cx.run_until_parked();
    assert!(ready.is_empty(), "a coalesced-away pane was never saved");
    store.update(cx, |store, cx| {
        store.set_project_workspace(remote_layout(&host, &id), cx)
    });
    cx.run_until_parked();
    assert_eq!(ready.try_recv().unwrap(), Ok(()));
    assert!(
        written
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .workspace
            .contains_remote_pty(&host, &id)
    );

    let another = Id::fresh();
    store.update(cx, |store, cx| {
        store.set_test_writer(cx, |_| {
            Err(hive_core::state::StateError::Io {
                operation: "write",
                path: "/test/state.json".into(),
                source: std::io::Error::other("disk full"),
            })
        })
    });
    let failed = store.read_with(cx, |store, _| store.remote_pty_checkpoint(&host, &another));
    store.update(cx, |store, cx| {
        store.set_project_workspace(remote_layout(&host, &another), cx)
    });
    cx.run_until_parked();
    assert!(
        failed
            .try_recv()
            .unwrap()
            .unwrap_err()
            .contains("disk full")
    );

    let cancelled = store.read_with(cx, |store, _| {
        store.remote_pty_checkpoint(&host, &Id::fresh())
    });
    store.update(cx, |store, _| store.stop());
    assert!(cancelled.is_closed());
    let stopped = store.read_with(cx, |store, _| {
        store.remote_pty_checkpoint(&host, &Id::fresh())
    });
    assert!(stopped.try_recv().unwrap().is_err());
}
