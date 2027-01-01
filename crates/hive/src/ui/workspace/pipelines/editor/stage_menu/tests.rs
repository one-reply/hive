use super::{
    Item, Lucide, RecipeKind, ReviewRole, StageAction, Step, Template, parallel_groups,
    selected_after_removal, stage_actions,
};
use crate::ui::workspace::pipelines::tests::reviews_in_turn;

/// The entries of `item`'s menu that can be used; `kept` says why the rest cannot.
fn menu(t: &Template, item: Item) -> Vec<(String, StageAction)> {
    let entries = stage_actions(t, item).into_iter();
    let usable = entries.filter(|entry| entry.unavailable.is_none());
    usable.map(|entry| (entry.label, entry.action)).collect()
}

/// Why `item` cannot be removed, `None` when it can.
fn kept(t: &Template, item: Item) -> Option<&'static str> {
    let entries = stage_actions(t, item);
    let remove = entries.last().expect("every stage menu ends with removal");
    assert_eq!(remove.action, StageAction::Remove);
    remove.unavailable
}

fn entry(label: &str, action: StageAction) -> (String, StageAction) {
    (label.to_owned(), action)
}

fn duplicate() -> (String, StageAction) {
    entry("Duplicate stage", StageAction::Duplicate)
}

#[test]
fn qa_moves_like_any_review_but_is_never_removed() {
    // Code review, QA, Security & performance, each on a row of its own.
    let t = reviews_in_turn();
    assert_eq!(
        menu(&t, Item::Review(1)),
        [
            duplicate(),
            entry("Move earlier", StageAction::Move(0)),
            entry("Run alongside Code review", StageAction::Join(0)),
            entry("Move later", StageAction::Move(3)),
        ]
    );
    assert_eq!(
        menu(&t, Item::Review(0)),
        [
            duplicate(),
            entry("Move later", StageAction::Move(2)),
            entry("Remove stage", StageAction::Remove),
        ]
    );
    assert_eq!(
        menu(&t, Item::Review(2)),
        [
            duplicate(),
            entry("Move earlier", StageAction::Move(1)),
            entry("Run alongside QA", StageAction::Join(1)),
            entry("Remove stage", StageAction::Remove),
        ]
    );
}

#[test]
fn the_menu_moves_a_stage_to_where_it_says() {
    let mut t = reviews_in_turn();
    let (_, later) = menu(&t, Item::Review(1))[3];
    assert_eq!(later, StageAction::Move(3));
    assert_eq!(t.move_review(1, 3), Some(2));
    let (_, earlier) = menu(&t, Item::Review(2))[1];
    assert_eq!(earlier, StageAction::Move(1));
    assert_eq!(t.move_review(2, 1), Some(1));
    assert_eq!(t.qa_index(), 1);
}

#[test]
fn a_review_joins_the_row_above_and_one_in_a_group_can_only_leave_it_first() {
    let mut t = reviews_in_turn();
    let (label, join) = menu(&t, Item::Review(2))[2].clone();
    assert_eq!(label, "Run alongside QA");
    let StageAction::Join(beside) = join else {
        panic!("{join:?}");
    };
    assert_eq!(t.join_review(2, beside, true), Some(2));
    assert_eq!(t.review_groups(), [0..1, 1..3]);
    // Both members of the group: one step takes either out, onto a row after it.
    for review in [1, 2] {
        let mut expected = vec![duplicate(), entry("Run on its own", StageAction::Move(2))];
        if review != t.qa_index() {
            expected.push(entry("Remove stage", StageAction::Remove));
        }
        assert_eq!(menu(&t, Item::Review(review)), expected);
    }
    assert_eq!(t.move_review(1, 2), Some(2));
    assert_eq!(t.review_groups(), [0..1, 1..2, 2..3]);
    assert_eq!(t.reviews[2].name, "QA");
    // A review joins the last review of the row above it.
    t.join_review(1, 0, true).unwrap();
    assert_eq!(
        menu(&t, Item::Review(2))[2],
        entry("Run alongside Security & performance", StageAction::Join(1))
    );
}

#[test]
fn the_only_lane_is_copied_but_neither_moved_nor_removed() {
    let mut t = reviews_in_turn();
    assert_eq!(menu(&t, Item::Lane(0)), [duplicate()]);
    t.insert_lane(1, "API");
    assert_eq!(
        menu(&t, Item::Lane(0)),
        [
            duplicate(),
            entry("Move later", StageAction::Move(2)),
            entry("Remove stage", StageAction::Remove),
        ]
    );
    assert_eq!(
        menu(&t, Item::Lane(1)),
        [
            duplicate(),
            entry("Move earlier", StageAction::Move(0)),
            entry("Remove stage", StageAction::Remove),
        ]
    );
}

#[test]
fn development_adds_a_lane_and_the_planner_has_nothing_to_do() {
    let t = reviews_in_turn();
    assert_eq!(
        menu(&t, Item::Development),
        [entry("Add development lane", StageAction::AddLane)]
    );
    assert!(menu(&t, Item::Planner).is_empty());
}

#[test]
fn a_required_stage_shows_removal_greyed_out_with_the_reason() {
    let mut t = reviews_in_turn();
    assert_eq!(
        kept(&t, Item::Planner),
        Some("Every recipe starts with the planner")
    );
    assert_eq!(
        kept(&t, Item::Development),
        Some("Every change recipe has development")
    );
    assert_eq!(
        kept(&t, Item::Lane(0)),
        Some("Development needs at least one lane")
    );
    assert_eq!(
        kept(&t, Item::Review(t.qa_index())),
        Some("A change recipe needs its QA review")
    );
    assert_eq!(kept(&t, Item::Review(0)), None);
    t.insert_lane(1, "API");
    assert_eq!(kept(&t, Item::Lane(0)), None);
    // Every reason matches a removal the recipe itself refuses.
    assert!(t.clone().remove_review(t.qa_index()).is_err());
    t.remove_lane(1).unwrap();
    assert!(t.remove_lane(0).is_err());
}

#[test]
fn a_test_recipe_keeps_its_first_tester() {
    let mut t = reviews_in_turn();
    t.set_kind(RecipeKind::Test);
    t.reviews.retain(|step| step.review_role != ReviewRole::Qa);
    assert_eq!(
        kept(&t, Item::Review(0)),
        Some("The first tester stays: a test recipe needs one")
    );
    assert!(t.clone().remove_review(0).is_err());
    assert_eq!(kept(&t, Item::Review(1)), None);
}

#[test]
fn the_bug_report_stage_is_not_copied() {
    let mut t = reviews_in_turn();
    t.set_kind(RecipeKind::Test);
    let mut report = Step::new("Bug report", "List the bugs.");
    report.review_role = ReviewRole::Report;
    t.reviews.push(report);
    assert_eq!(
        menu(&t, Item::Review(3)),
        [
            entry("Move earlier", StageAction::Move(2)),
            entry("Run alongside Security & performance", StageAction::Join(2)),
            entry("Remove stage", StageAction::Remove),
        ]
    );
    assert_eq!(menu(&t, Item::Review(2))[0], duplicate());
}

#[test]
fn moves_point_the_way_the_stage_goes_on_the_canvas() {
    let mut t = reviews_in_turn();
    t.insert_lane(1, "API");
    let icons = |item| -> Vec<Lucide> {
        let entries = stage_actions(&t, item).into_iter();
        entries.map(|entry| entry.icon).collect()
    };
    // Lanes stand side by side.
    assert_eq!(
        icons(Item::Lane(0)),
        [Lucide::Copy, Lucide::ArrowRight, Lucide::Trash]
    );
    assert_eq!(
        icons(Item::Lane(1)),
        [Lucide::Copy, Lucide::ArrowLeft, Lucide::Trash]
    );
    // Reviews stand one under another; a group stands in one row.
    assert_eq!(
        icons(Item::Review(1)),
        [
            Lucide::Copy,
            Lucide::ArrowUp,
            Lucide::Columns2,
            Lucide::ArrowDown,
            Lucide::Trash
        ]
    );
}

#[test]
fn the_selection_stays_on_its_stage_when_another_one_is_removed() {
    let change = RecipeKind::Change;
    // Stages after the removed one shift up by one; the rest keep their position.
    for (selected, removed, expected) in [
        (Item::Review(2), Item::Review(0), Item::Review(1)),
        (Item::Review(0), Item::Review(2), Item::Review(0)),
        (Item::Lane(1), Item::Lane(0), Item::Lane(0)),
        (Item::Lane(0), Item::Lane(1), Item::Lane(0)),
        (Item::Review(2), Item::Lane(0), Item::Review(2)),
        (Item::Lane(2), Item::Review(0), Item::Lane(2)),
        (Item::Planner, Item::Review(1), Item::Planner),
        (Item::Development, Item::Lane(0), Item::Development),
    ] {
        assert_eq!(
            selected_after_removal(selected, removed, change),
            expected,
            "{selected:?} after {removed:?}"
        );
    }
}

#[test]
fn removing_the_selected_stage_selects_one_the_canvas_shows() {
    let removed = Item::Review(1);
    assert_eq!(
        selected_after_removal(removed, removed, RecipeKind::Change),
        Item::Development
    );
    // A test recipe shows no development.
    assert_eq!(
        selected_after_removal(removed, removed, RecipeKind::Test),
        Item::Planner
    );
    let lane = Item::Lane(0);
    assert_eq!(
        selected_after_removal(lane, lane, RecipeKind::Change),
        Item::Development
    );
}

#[test]
fn the_parallel_picker_excludes_the_stage_itself_and_lists_each_group_once() {
    let mut recipe = reviews_in_turn();
    recipe.join_review(2, 0, true).unwrap();
    assert_eq!(
        parallel_groups(&recipe, 0),
        [
            (None, "Run on its own".into()),
            (Some(1), "Security & performance".into()),
            (Some(2), "QA".into()),
        ]
    );
    assert_eq!(
        parallel_groups(&recipe, 2),
        [
            (None, "Run on its own".into()),
            (Some(1), "Code review, Security & performance".into()),
        ]
    );
}
