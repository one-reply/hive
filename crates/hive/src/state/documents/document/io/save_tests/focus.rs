use super::{Document, Host, OpenFile, Store, Target, Worktree, fs};
use gpui::{
    Context, Entity, FocusHandle, Focusable as _, TestAppContext, VisualTestContext, WeakEntity,
    Window, div, prelude::*,
};
use gpui_kit as gpui;

struct FocusTargets {
    document: Entity<Document>,
    other: gpui::FocusHandle,
}

impl Render for FocusTargets {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editor = self.document.read(cx).editor.read(cx).focus_handle(cx);
        div()
            .child(div().track_focus(&editor))
            .child(div().track_focus(&self.other))
    }
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    tree: &Worktree,
) -> (
    Entity<Document>,
    FocusHandle,
    FocusHandle,
    &'a mut VisualTestContext,
) {
    fs::write(tree.0.join("focus.txt"), "base").unwrap();
    cx.update(gpui::init);
    let (host, cx) = cx.add_window_view(|window, cx| {
        let request = OpenFile {
            target: Target {
                host: Host::Local,
                project: tree.0.clone(),
                path: tree.0.clone(),
            },
            path: "focus.txt".into(),
            position: None,
            preview: false,
            placement: Default::default(),
        };
        let store = cx.new(Store::with_held_recovery);
        let document = cx.new(|cx| {
            Document::new(
                request,
                None,
                store,
                WeakEntity::new_invalid(),
                Default::default(),
                window,
                cx,
            )
        });
        FocusTargets {
            document,
            other: cx.focus_handle(),
        }
    });
    cx.run_until_parked();
    let (document, editor, other) = cx.read(|cx| {
        let host = host.read(cx);
        (
            host.document.clone(),
            host.document.read(cx).editor.read(cx).focus_handle(cx),
            host.other.clone(),
        )
    });
    (document, editor, other, cx)
}

fn edit(document: &Entity<Document>, text: &str, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        document.update(cx, |d, cx| {
            d.replace_preserving_view(text.into(), window, cx)
        })
    });
}

#[gpui::test]
fn dirty_editor_saves_on_control_and_window_focus_loss_while_enabled(cx: &mut TestAppContext) {
    let tree = Worktree::new();
    let path = tree.0.join("focus.txt");
    let (document, editor, other, cx) = open(cx, &tree);
    for (enabled, deactivate, text, expected) in [
        (true, false, "one", "one"),
        (true, true, "two", "two"),
        (false, false, "three", "two"),
        (false, true, "four", "two"),
    ] {
        cx.update(|window, cx| {
            document.read(cx).store.clone().update(cx, |store, _| {
                store.state.settings.files.save_on_focus_change = enabled
            });
            window.activate_window();
            editor.focus(window, cx);
        });
        cx.run_until_parked();
        edit(&document, text, cx);
        assert!(cx.read(|cx| document.read(cx).dirty));
        if deactivate {
            cx.deactivate_window();
        } else {
            cx.update(|window, cx| other.focus(window, cx));
        }
        cx.run_until_parked();
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        assert_eq!(cx.read(|cx| document.read(cx).dirty), !enabled);
    }
}

#[gpui::test]
fn a_second_focus_loss_during_a_save_writes_the_version_that_lost_focus(cx: &mut TestAppContext) {
    let tree = Worktree::new();
    let path = tree.0.join("focus.txt");
    let (document, editor, other, cx) = open(cx, &tree);
    for (first, blurred, later) in [
        ("first", "base", None),
        ("second", "next", Some("still typing")),
    ] {
        cx.update(|window, cx| {
            window.activate_window();
            editor.focus(window, cx);
        });
        cx.run_until_parked();
        edit(&document, first, cx);
        let saved = cx.update(|window, cx| document.update(cx, |d, cx| d.save(None, window, cx)));
        edit(&document, blurred, cx);
        cx.update(|window, cx| {
            assert!(document.read(cx).saving);
            assert!(editor.is_focused(window));
            assert!(window.is_window_active());
            other.focus(window, cx);
            window.draw(cx).clear(cx);
        });
        let joined = cx.update(|window, cx| document.update(cx, |d, cx| d.save(None, window, cx)));
        if let Some(later) = later {
            cx.update(|window, cx| editor.focus(window, cx));
            edit(&document, later, cx);
        }
        cx.run_until_parked();
        assert_eq!(saved.try_recv(), Ok(later.is_none()));
        assert_eq!(joined.try_recv(), Ok(later.is_none()));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            if later.is_none() { blurred } else { first }
        );
        assert_eq!(
            cx.read(|cx| document.read(cx).text(cx)),
            later.unwrap_or(blurred)
        );
    }
}
