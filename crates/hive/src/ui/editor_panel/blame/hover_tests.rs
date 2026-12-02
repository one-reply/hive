use super::{EditorPanel, SHOW_DELAY, Shown};
use crate::state::{
    documents::{Documents, OpenFile},
    git::Git,
    projects::Projects,
    store::Store,
};
use gpui::prelude::*;
use gpui::{
    Bounds, Context, Entity, HitboxBehavior, HitboxId, Modifiers, StyleRefinement, TestAppContext,
    VisualTestContext, WeakEntity, Window, canvas, div, point, px, size,
};
use gpui_kit as gpui;
use gpui_kit::component::input::Position;
use hive_core::{files::Snapshot, git::blame::Commit, host::Host, projects::Target};
use std::{cell::Cell, path::Path, rc::Rc, time::Duration};

struct Surface(Rc<Cell<Option<HitboxId>>>);

impl Render for Surface {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let id = self.0.clone();
        canvas(
            move |bounds, window, _| {
                id.set(Some(
                    window.insert_hitbox(bounds, HitboxBehavior::Normal).id,
                ));
            },
            |_, _, _, _| {},
        )
        .size_full()
    }
}

struct Harness {
    panel: Entity<EditorPanel>,
    surface: Entity<Surface>,
    covered: bool,
}

impl Render for Harness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(
                self.surface
                    .clone()
                    .cached(StyleRefinement::default().size_full()),
            )
            .when(self.covered, |root| {
                root.child(div().absolute().top_0().left_0().size_full().occlude())
            })
    }
}

/// Exercise the panel's own timers without starting the app's Git or language services.
fn panel(cx: &mut TestAppContext) -> (Entity<Harness>, &mut VisualTestContext) {
    cx.update(gpui::init);
    let store = cx.new(Store::with_held_recovery);
    let projects = cx.new(|cx| Projects::new(&store, cx));
    let git = cx.new(|cx| Git::new(projects, cx));
    let documents = cx.new(|cx| Documents::new(store, Default::default(), cx));
    let (harness, cx) = cx.add_window_view(|window, cx| {
        let path = Path::new("source.txt");
        let request = OpenFile {
            target: Target {
                host: Host::Local,
                project: "/unused".into(),
                path: "/unused".into(),
            },
            path: path.into(),
            position: None,
            preview: true,
            placement: Default::default(),
        };
        let base = Snapshot::parse(path, b"one\ntwo\n").unwrap();
        let document = documents.update(cx, |documents, cx| {
            documents.open_edited_for_test(request, base, "one\ntwo\n", window, cx)
        });
        Harness {
            panel: cx.new(|cx| {
                EditorPanel::with_document(document, git, WeakEntity::new_invalid(), window, cx)
            }),
            surface: cx.new(|_| Surface(Default::default())),
            covered: false,
        }
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    (harness, cx)
}

fn label(x: f32) -> Shown {
    Shown {
        // The message reader rejects this before running Git. The card still has its summary.
        commit: Commit {
            oid: "unavailable".into(),
            summary: "Change this line".into(),
            ..Default::default()
        },
        bounds: Bounds::new(point(px(x), px(42.)), size(px(40.), px(18.))),
    }
}

fn point_at(harness: &Entity<Harness>, target: Option<Shown>, cx: &mut VisualTestContext) {
    let position = target
        .as_ref()
        .map(|label| label.bounds.center())
        .unwrap_or_default();
    cx.simulate_mouse_move(position, None, Modifiers::default());
    cx.update(|window, cx| {
        let harness = harness.read(cx);
        let id = harness.surface.read(cx).0.get().unwrap();
        assert!(id.is_hovered(window));
        harness
            .panel
            .clone()
            .update(cx, |panel, cx| panel.point_at_blame(target, id, window, cx));
    });
    cx.run_until_parked();
}

const MILLISECOND: Duration = Duration::from_millis(1);

fn pass(time: Duration, cx: &mut VisualTestContext) {
    cx.executor().advance_clock(time);
    cx.run_until_parked();
}

fn assert_shown(harness: &Entity<Harness>, target: Option<&Shown>, cx: &VisualTestContext) {
    harness.read_with(cx, |harness, cx| {
        assert!(harness.panel.read(cx).blame_card.shown.as_ref() == target);
    });
}

#[gpui::test]
fn moving_within_the_label_counts_the_delay_from_entry(cx: &mut TestAppContext) {
    let (panel, cx) = panel(cx);
    let target = label(80.);
    let half = SHOW_DELAY / 2;
    point_at(&panel, Some(target.clone()), cx);
    pass(half, cx);
    point_at(&panel, Some(target.clone()), cx);
    pass(SHOW_DELAY - half - MILLISECOND, cx);
    assert_shown(&panel, None, cx);
    pass(MILLISECOND, cx);
    assert_shown(&panel, Some(&target), cx);
}

#[gpui::test]
fn leaving_the_label_or_moving_the_caret_requires_a_fresh_dwell(cx: &mut TestAppContext) {
    let (panel, cx) = panel(cx);
    let target = label(80.);
    point_at(&panel, Some(target.clone()), cx);
    pass(SHOW_DELAY / 2, cx);
    point_at(&panel, None, cx);
    pass(SHOW_DELAY, cx);
    assert_shown(&panel, None, cx);

    point_at(&panel, Some(target.clone()), cx);
    pass(SHOW_DELAY - MILLISECOND, cx);
    assert_shown(&panel, None, cx);
    let editor = panel.read_with(cx, |harness, cx| {
        harness.panel.read(cx).document.read(cx).editor.clone()
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_cursor_position(Position::new(1, 0), window, cx);
        });
    });
    pass(SHOW_DELAY, cx);
    assert_shown(&panel, None, cx);

    point_at(&panel, Some(target.clone()), cx);
    pass(SHOW_DELAY, cx);
    assert_shown(&panel, Some(&target), cx);
}

#[gpui::test]
fn switching_labels_drops_the_old_timer_even_when_the_commit_is_the_same(cx: &mut TestAppContext) {
    let (panel, cx) = panel(cx);
    point_at(&panel, Some(label(80.)), cx);
    pass(SHOW_DELAY / 2, cx);
    let second = label(160.);
    point_at(&panel, Some(second.clone()), cx);
    pass(SHOW_DELAY - MILLISECOND, cx);
    assert_shown(&panel, None, cx);
    pass(MILLISECOND, cx);
    assert_shown(&panel, Some(&second), cx);
}

#[gpui::test]
fn covering_a_stationary_label_discards_its_pending_card(cx: &mut TestAppContext) {
    let (harness, cx) = panel(cx);
    let target = label(80.);
    point_at(&harness, Some(target.clone()), cx);
    let hitbox = harness.read_with(cx, |harness, cx| harness.surface.read(cx).0.get().unwrap());
    pass(SHOW_DELAY - MILLISECOND, cx);
    harness.update(cx, |harness, cx| {
        harness.covered = true;
        cx.notify();
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(harness.read(cx).surface.read(cx).0.get(), Some(hitbox));
        assert_eq!(window.mouse_position(), target.bounds.center());
        assert!(!hitbox.is_hovered(window));
    });
    pass(MILLISECOND, cx);
    assert_shown(&harness, None, cx);
    harness.read_with(cx, |harness, cx| {
        assert!(harness.panel.read(cx).blame_card.pending.is_none());
    });
}
