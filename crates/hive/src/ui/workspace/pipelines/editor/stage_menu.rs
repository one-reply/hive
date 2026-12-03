//! The menu of a stage, on a right click of its card and behind the ⋯ button of the selected
//! one: copying, moving and removing it. Lanes and reviews move among their own kind; the
//! required QA review moves like any other but cannot be removed.
use super::*;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::menu::PopupMenu;
use hive_core::pipeline::{RecipeKind, ReviewRole, Step};

/// What a stage menu can do with its stage.
#[derive(Clone, Copy, Debug, PartialEq)]
enum StageAction {
    /// Copy it next to itself.
    Duplicate,
    /// Move it into the gap before this position: among the lanes for a lane, among the
    /// rows of reviews for a review, which then stands on a row of its own.
    Move(usize),
    /// Put the review after the one at this position, to run together with it.
    Join(usize),
    /// Add a development lane after the last one.
    AddLane,
    Remove,
}

/// One entry of a stage menu.
#[derive(Clone, Debug, PartialEq)]
struct StageEntry {
    label: String,
    icon: Lucide,
    action: StageAction,
}

/// The menu of a stage, in order: the copy first, removal last. Empty for the planner,
/// which is neither copied, moved nor removed. Lanes stand side by side on the canvas and
/// reviews one under another, so their moves point sideways and up or down.
fn stage_actions(t: &Template, stage: Item) -> Vec<StageEntry> {
    let mut entries = Vec::new();
    let mut offer = |label: &str, icon, action| {
        entries.push(StageEntry {
            label: label.to_owned(),
            icon,
            action,
        });
    };
    let removable = match stage {
        Item::Lane(i) => {
            offer("Duplicate stage", Lucide::Copy, StageAction::Duplicate);
            if i > 0 {
                offer("Move earlier", Lucide::ArrowLeft, StageAction::Move(i - 1));
            }
            if i + 1 < t.lanes.len() {
                offer("Move later", Lucide::ArrowRight, StageAction::Move(i + 2));
            }
            t.lanes.len() > 1
        }
        Item::Review(i) => {
            // A test recipe has one bug report stage.
            let report = |step: &Step| step.review_role == ReviewRole::Report;
            if !t.reviews.get(i).is_some_and(report) {
                offer("Duplicate stage", Lucide::Copy, StageAction::Duplicate);
            }
            let rows = t.review_groups();
            let row = t.review_row(i);
            if rows[row].len() > 1 {
                // Leaving the group is one step; where it goes next is another.
                offer("Run on its own", Lucide::Rows2, StageAction::Move(row + 1));
            } else {
                if row > 0 {
                    offer("Move earlier", Lucide::ArrowUp, StageAction::Move(row - 1));
                    let previous = rows[row - 1].end - 1;
                    let label = format!("Run alongside {}", t.reviews[previous].name);
                    offer(&label, Lucide::Columns2, StageAction::Join(previous));
                }
                if row + 1 < rows.len() {
                    offer("Move later", Lucide::ArrowDown, StageAction::Move(row + 2));
                }
            }
            i != t.qa_index()
        }
        Item::Development => {
            offer("Add development lane", Lucide::Plus, StageAction::AddLane);
            false
        }
        Item::Planner => false,
    };
    if removable {
        offer("Remove stage", Lucide::Trash, StageAction::Remove);
    }
    entries
}

/// Where the selection is once `removed` is gone: on the stage it was on, under that
/// stage's new position. When the selected stage is the one removed it goes to development,
/// or to the planner in a test recipe, which shows no development.
fn selected_after_removal(selected: Item, removed: Item, kind: RecipeKind) -> Item {
    match (selected, removed) {
        (Item::Lane(at), Item::Lane(gone)) if at > gone => Item::Lane(at - 1),
        (Item::Review(at), Item::Review(gone)) if at > gone => Item::Review(at - 1),
        _ if selected != removed => selected,
        _ if kind == RecipeKind::Test => Item::Planner,
        _ => Item::Development,
    }
}

/// Fills `menu` with the entries of `stage`'s menu. Removal stands apart, after a separator.
fn fill_stage_menu(
    mut menu: PopupMenu,
    editor: &WeakEntity<TemplateEditor>,
    stage: Item,
    entries: &[StageEntry],
) -> PopupMenu {
    for (position, entry) in entries.iter().enumerate() {
        if entry.action == StageAction::Remove && position > 0 {
            menu = menu.separator();
        }
        let editor = editor.clone();
        let action = entry.action;
        menu = menu.item(
            PopupMenuItem::new(entry.label.clone())
                .icon(entry.icon)
                .on_click(move |_, window, cx| {
                    let _ = editor.update(cx, |editor, cx| {
                        editor.perform(stage, action, window, cx);
                    });
                }),
        );
    }
    menu
}

impl TemplateEditor {
    /// The menu of `stage` as the builder a dropdown or a right-click menu takes; `None`
    /// for a stage that has nothing to offer.
    pub(super) fn stage_menu(
        &self,
        stage: Item,
        cx: &Context<Self>,
    ) -> Option<impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + use<>> {
        let entries = stage_actions(&self.template, stage);
        if entries.is_empty() {
            return None;
        }
        let editor = cx.weak_entity();
        Some(
            move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
                fill_stage_menu(menu, &editor, stage, &entries)
            },
        )
    }

    /// The ⋯ button of the selected stage: its menu for the keyboard.
    pub(in crate::ui::workspace::pipelines) fn ordering(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.stage_menu(self.selected, cx)?;
        Some(
            Button::new("selected-stage-actions")
                .ghost()
                .small()
                .cursor_pointer()
                .icon(Lucide::Ellipsis)
                .accessibility_label("Stage actions")
                .tooltip("Stage actions")
                .dropdown_menu(menu)
                .into_any_element(),
        )
    }

    /// Does what an entry of `stage`'s menu says. The stage need not be the selected one: a
    /// right click opens the menu of the card under the pointer.
    fn perform(
        &mut self,
        stage: Item,
        action: StageAction,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (action, stage) {
            (StageAction::Duplicate, _) => self.duplicate(stage, w, cx),
            (StageAction::Move(before), _) => self.move_to(stage, before, w, cx),
            (StageAction::Join(beside), Item::Review(review)) => {
                self.join(review, beside, true, w, cx)
            }
            (StageAction::Join(_), _) => {}
            (StageAction::AddLane, _) => self.add(StageChoice::Lane, None, w, cx),
            (StageAction::Remove, _) => self.remove(stage, w, cx),
        }
    }

    /// Copies a lane or a review next to itself and selects the copy.
    fn duplicate(&mut self, stage: Item, w: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        // The inspector's fields go into the recipe first: a copy of the selected stage takes
        // them, and they survive the copy of another stage being selected.
        if !self.apply(cx) {
            return;
        }
        let copy = match stage {
            Item::Lane(i) => self.template.duplicate_lane(i).map(Item::Lane),
            Item::Review(i) => self.template.duplicate_review(i).map(Item::Review),
            Item::Planner | Item::Development => None,
        };
        if let Some(copy) = copy {
            self.load(copy, w, cx);
            self.show_inspector = true;
        }
    }

    /// Removes a lane or a review; `selected_after_removal` says what is selected then.
    fn remove(&mut self, stage: Item, w: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        // The removed stage's unsaved fields go with it; another stage's are kept first.
        if stage != self.selected && !self.apply(cx) {
            return;
        }
        let removed = match stage {
            Item::Lane(i) => self.template.remove_lane(i),
            Item::Review(i) => self.template.remove_review(i),
            Item::Planner | Item::Development => return,
        };
        if removed.is_err() {
            return;
        }
        self.error = None;
        let selected = selected_after_removal(self.selected, stage, self.template.kind);
        self.load(selected, w, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Item, Lucide, RecipeKind, ReviewRole, StageAction, Step, Template, selected_after_removal,
        stage_actions,
    };

    /// The menu of `item` as labels with what each does.
    fn menu(t: &Template, item: Item) -> Vec<(String, StageAction)> {
        let entries = stage_actions(t, item).into_iter();
        entries.map(|entry| (entry.label, entry.action)).collect()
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
        let t = Template::default();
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
        let mut t = Template::default();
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
        let mut t = Template::default();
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
        let mut t = Template::default();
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
    fn development_adds_a_lane_and_the_planner_has_no_menu() {
        let t = Template::default();
        assert_eq!(
            menu(&t, Item::Development),
            [entry("Add development lane", StageAction::AddLane)]
        );
        assert!(menu(&t, Item::Planner).is_empty());
    }

    #[test]
    fn the_bug_report_stage_is_not_copied() {
        let mut t = Template::default();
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
        let mut t = Template::default();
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
                Lucide::ArrowDown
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
}
