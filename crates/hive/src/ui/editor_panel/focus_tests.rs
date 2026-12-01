use super::EditorPanel;
use crate::state::{
    documents::{DocumentEvent, Documents, OpenFile},
    git::Git,
    projects::Projects,
    store::Store,
};
use gpui::prelude::*;
use gpui::{Context, Entity, FocusHandle, Focusable as _, TestAppContext, WeakEntity, Window, div};
use gpui_kit as gpui;
use hive_core::{files::Snapshot, host::Host, projects::Target};
use std::{cell::RefCell, path::PathBuf, rc::Rc};

struct FocusTargets {
    panel: Entity<EditorPanel>,
    sidebar: FocusHandle,
}

impl Render for FocusTargets {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = self.panel.read(cx);
        div()
            .child(div().track_focus(&self.sidebar))
            .child(div().track_focus(&panel.focus_handle(cx)))
            .child(div().track_focus(&panel.image_focus))
    }
}

#[gpui::test]
fn settled_text_and_image_focus_announce_the_file_while_a_preview_keeps_search(
    cx: &mut TestAppContext,
) {
    cx.update(gpui::init);
    let store = cx.new(Store::with_held_recovery);
    let projects = cx.new(|cx| Projects::new(&store, cx));
    let git = cx.new(|cx| Git::new(projects, cx));
    let documents = cx.new(|cx| Documents::new(store, Default::default(), cx));
    let events = Rc::new(RefCell::new(Vec::new()));
    let _subscription = cx.update(|cx| {
        cx.subscribe(&documents, {
            let events = events.clone();
            move |_, event, _| {
                if let DocumentEvent::Focused(target, path) = event {
                    events.borrow_mut().push((target.clone(), path.clone()));
                }
            }
        })
    });
    let target = Target {
        host: Host::Local,
        project: "/unused".into(),
        path: "/unused".into(),
    };
    let path = PathBuf::from("src/hooks/file.txt");
    let (view, cx) = cx.add_window_view(|window, cx| {
        let request = OpenFile {
            target: target.clone(),
            path: path.clone(),
            preview: true,
            position: None,
            placement: Default::default(),
        };
        let document = documents.update(cx, |documents, cx| {
            documents.open_edited_for_test(
                request,
                Snapshot::parse(&path, b"text").unwrap(),
                "text",
                window,
                cx,
            )
        });
        FocusTargets {
            panel: cx.new(|cx| {
                EditorPanel::with_document(document, git, WeakEntity::new_invalid(), window, cx)
            }),
            sidebar: cx.focus_handle(),
        }
    });
    let (text, image, sidebar) = cx.read(|cx| {
        let view = view.read(cx);
        let panel = view.panel.read(cx);
        (
            panel.focus_handle(cx),
            panel.image_focus.clone(),
            view.sidebar.clone(),
        )
    });
    cx.update(|window, cx| {
        window.activate_window();
        sidebar.focus(window, cx);
    });
    cx.run_until_parked();

    cx.update(|window, cx| {
        text.focus(window, cx);
        window.defer(cx, move |window, cx| sidebar.focus(window, cx));
    });
    cx.run_until_parked();
    assert!(events.borrow().is_empty());

    for focus in [text, image] {
        cx.update(|window, cx| focus.focus(window, cx));
        cx.run_until_parked();
        assert_eq!(&*events.borrow(), &[(target.clone(), path.clone())]);
        events.borrow_mut().clear();
    }
}
