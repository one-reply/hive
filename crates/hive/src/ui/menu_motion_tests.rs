//! The library's dropdown and context menus fade in and out: `vendor/gpui-component`
//! (`popover.rs`, `menu/dropdown_menu.rs`, `menu/context_menu.rs`). Its own tests read files
//! that exist only in the upstream repository, so the behaviour Hive relies on is checked here.
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit as gpui;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu};
use gpui_kit::{
    Bounds, Context, InteractiveElement as _, IntoElement, KeyBinding, MouseButton,
    ParentElement as _, Pixels, Point, Render, Styled as _, TestAppContext, VisualTestContext,
    WeakEntity, Window, actions, div, point, px,
};

actions!(menu_motion_tests, [CopyText]);

const CONTEXT: &str = "menu_motion_tests";
/// The shortcut hint of the menu's only item: painted exactly while the menu is.
const HINT: &str = "kbd:ctrl-c";
const TRIGGER: Point<Pixels> = point(px(10.), px(10.));
/// Inside the area that carries the context menu, well below the dropdown's menu.
const AREA: Point<Pixels> = point(px(50.), px(300.));

#[derive(Default)]
struct Probe {
    copies: Cell<usize>,
    menu: RefCell<Option<WeakEntity<PopupMenu>>>,
}

impl Probe {
    fn menu(&self) -> Option<WeakEntity<PopupMenu>> {
        self.menu.borrow().clone()
    }
}

struct Menus {
    probe: Rc<Probe>,
}

impl Render for Menus {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let copies = self.probe.clone();
        let dropdown = self.probe.clone();
        let context = self.probe.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .key_context(CONTEXT)
            .on_action(move |_: &CopyText, _, _| copies.copies.set(copies.copies.get() + 1))
            .child(
                Button::new("trigger")
                    .label("Edit")
                    .w(px(100.))
                    .h(px(30.))
                    .dropdown_menu(move |menu, _, cx| {
                        *dropdown.menu.borrow_mut() = Some(cx.weak_entity());
                        menu.menu("Copy", Box::new(CopyText))
                    }),
            )
            .child(
                div()
                    .id("area")
                    .mt(px(200.))
                    .size(px(200.))
                    .context_menu(move |menu, _, cx| {
                        *context.menu.borrow_mut() = Some(cx.weak_entity());
                        menu.menu("Copy", Box::new(CopyText))
                    }),
            )
    }
}

fn open_window(
    cx: &mut TestAppContext,
    reduce_motion: bool,
) -> (Rc<Probe>, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.bind_keys([KeyBinding::new("ctrl-c", CopyText, Some(CONTEXT))]);
        cx.set_reduce_motion(reduce_motion);
    });
    let probe = Rc::new(Probe::default());
    let (_, cx) = cx.add_window_view({
        let probe = probe.clone();
        move |_, _| Menus { probe }
    });
    draw(cx);
    (probe, cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn past_fade(cx: &mut VisualTestContext) {
    let fade = cx.update(|_, cx| cx.theme().motion_tokens().duration_fast);
    cx.executor().advance_clock(fade + Duration::from_millis(1));
    draw(cx);
    draw(cx);
}

fn item(cx: &mut VisualTestContext) -> Option<Bounds<Pixels>> {
    cx.debug_bounds(HINT)
}

/// Opens the dropdown and lets it finish appearing: a menu dismissed before it has faded in
/// at all turns back at once.
fn open_dropdown(cx: &mut VisualTestContext) {
    cx.simulate_mouse_down(TRIGGER, MouseButton::Left, Default::default());
    past_fade(cx);
}

fn open_context_menu(cx: &mut VisualTestContext) {
    cx.simulate_mouse_down(AREA, MouseButton::Right, Default::default());
    past_fade(cx);
}

fn press_escape(cx: &mut VisualTestContext) {
    cx.simulate_keystrokes("escape");
    draw(cx);
}

fn is_alive(menu: &Option<WeakEntity<PopupMenu>>) -> bool {
    menu.as_ref().and_then(WeakEntity::upgrade).is_some()
}

#[gpui::test]
fn a_dismissed_dropdown_menu_fades_out_and_then_lets_its_menu_go(cx: &mut TestAppContext) {
    let (probe, cx) = open_window(cx, false);
    open_dropdown(cx);
    assert!(item(cx).is_some(), "the menu opens");

    press_escape(cx);
    assert!(item(cx).is_some(), "the menu is still drawn while it fades");
    assert!(is_alive(&probe.menu()));

    past_fade(cx);
    assert!(item(cx).is_none(), "the menu is gone once it has faded");
    assert!(!is_alive(&probe.menu()), "the faded menu is released");
    cx.update(|window, cx| assert!(window.focused(cx).is_none(), "focus is not left on it"));
}

#[gpui::test]
fn a_row_of_a_fading_dropdown_menu_takes_no_click(cx: &mut TestAppContext) {
    let (probe, cx) = open_window(cx, false);
    open_dropdown(cx);
    let row = item(cx).expect("the menu opens").center();
    cx.simulate_click(row, Default::default());
    draw(cx);
    assert_eq!(
        probe.copies.get(),
        1,
        "a click on the open menu runs its item"
    );
    past_fade(cx);

    open_dropdown(cx);
    press_escape(cx);
    assert!(item(cx).is_some(), "the menu is fading, not gone");
    cx.simulate_click(row, Default::default());
    draw(cx);
    assert_eq!(
        probe.copies.get(),
        1,
        "a click on the fading menu runs nothing"
    );
}

#[gpui::test]
fn the_trigger_reopens_a_dropdown_menu_that_is_still_fading(cx: &mut TestAppContext) {
    let (probe, cx) = open_window(cx, false);
    open_dropdown(cx);
    let first = probe.menu();
    press_escape(cx);
    assert!(item(cx).is_some(), "the menu is fading, not gone");

    open_dropdown(cx);
    assert!(
        item(cx).is_some(),
        "the dropdown is open again and stays open"
    );
    let second = probe.menu();
    assert!(is_alive(&second));
    assert_ne!(
        first
            .and_then(|menu| menu.upgrade())
            .map(|menu| menu.entity_id()),
        second
            .and_then(|menu| menu.upgrade())
            .map(|menu| menu.entity_id()),
        "the reopened dropdown builds its items afresh"
    );
}

#[gpui::test]
fn with_reduced_motion_a_dropdown_menu_goes_at_once(cx: &mut TestAppContext) {
    let (_, cx) = open_window(cx, true);
    open_dropdown(cx);
    assert!(item(cx).is_some());
    press_escape(cx);
    assert!(item(cx).is_none());
}

#[gpui::test]
fn a_dismissed_context_menu_fades_out_and_hands_back_no_focus(cx: &mut TestAppContext) {
    let (probe, cx) = open_window(cx, false);
    open_context_menu(cx);
    assert!(item(cx).is_some(), "the context menu opens");

    press_escape(cx);
    assert!(
        item(cx).is_some(),
        "the context menu is still drawn while it fades"
    );
    cx.update(|window, cx| {
        assert!(
            window.focused(cx).is_none(),
            "nothing had focus before the menu, so the fading menu does not keep it"
        )
    });

    past_fade(cx);
    assert!(
        item(cx).is_none(),
        "the context menu is gone once it has faded"
    );
    assert!(
        !is_alive(&probe.menu()),
        "the faded context menu is released"
    );
}

#[gpui::test]
fn a_row_of_a_fading_context_menu_takes_no_click(cx: &mut TestAppContext) {
    let (probe, cx) = open_window(cx, false);
    open_context_menu(cx);
    let row = item(cx).expect("the context menu opens").center();
    press_escape(cx);
    assert!(item(cx).is_some(), "the context menu is fading, not gone");
    cx.simulate_click(row, Default::default());
    draw(cx);
    assert_eq!(probe.copies.get(), 0);
}
