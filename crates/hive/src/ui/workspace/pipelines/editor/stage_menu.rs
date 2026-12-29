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
    /// Why the entry cannot be used, shown under it; `None` when it can.
    unavailable: Option<&'static str>,
}

/// The menu of a stage, in order: the copy first, removal last. Every stage offers removal,
/// so a required one says why it stays instead of leaving the user to look for the entry.
/// Lanes stand side by side on the canvas and reviews one under another, so their moves
/// point sideways and up or down.
fn stage_actions(t: &Template, stage: Item) -> Vec<StageEntry> {
    let mut entries = Vec::new();
    let mut offer = |label: &str, icon, action| {
        entries.push(StageEntry {
            label: label.to_owned(),
            icon,
            action,
            unavailable: None,
        });
    };
    let kept_because = match stage {
        Item::Lane(i) => {
            offer("Duplicate stage", Lucide::Copy, StageAction::Duplicate);
            if i > 0 {
                offer("Move earlier", Lucide::ArrowLeft, StageAction::Move(i - 1));
            }
            if i + 1 < t.lanes.len() {
                offer("Move later", Lucide::ArrowRight, StageAction::Move(i + 2));
            }
            (t.lanes.len() <= 1).then_some("Development needs at least one lane")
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
            kept_review(t, i)
        }
        Item::Development => {
            offer("Add development lane", Lucide::Plus, StageAction::AddLane);
            Some("Every change recipe has development")
        }
        Item::Planner => Some("Every recipe starts with the planner"),
    };
    entries.push(StageEntry {
        label: "Remove stage".to_owned(),
        icon: Lucide::Trash,
        action: StageAction::Remove,
        unavailable: kept_because,
    });
    entries
}

/// Why review `i` cannot be removed: it is the one `Template::remove_review` keeps, the QA
/// review, or the first tester of a test recipe, which has no QA.
fn kept_review(t: &Template, i: usize) -> Option<&'static str> {
    if i != t.qa_index() {
        return None;
    }
    if t.reviews
        .get(i)
        .is_some_and(|step| step.review_role == ReviewRole::Qa)
    {
        Some("A change recipe needs its QA review")
    } else {
        Some("The first tester stays: a test recipe needs one")
    }
}

/// Where the selection is once `removed` is gone: on the stage it was on, under that
/// stage's new position. When the selected stage is the one removed it goes to development,
/// or to the planner in a test recipe, which shows no development.
pub(super) fn selected_after_removal(selected: Item, removed: Item, kind: RecipeKind) -> Item {
    match (selected, removed) {
        (Item::Lane(at), Item::Lane(gone)) if at > gone => Item::Lane(at - 1),
        (Item::Review(at), Item::Review(gone)) if at > gone => Item::Review(at - 1),
        _ if selected != removed => selected,
        _ if kind == RecipeKind::Test => Item::Planner,
        _ => Item::Development,
    }
}

/// Fills `menu` with the entries of `stage`'s menu. Removal stands apart, after a separator;
/// an entry that cannot be used is greyed out, with the reason under it.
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
                .disabled(entry.unavailable.is_some())
                .on_click(move |_, window, cx| {
                    let _ = editor.update(cx, |editor, cx| {
                        editor.perform(stage, action, window, cx);
                    });
                }),
        );
        if let Some(reason) = entry.unavailable {
            menu = menu.label(reason);
        }
    }
    menu
}

/// One option per parallel group. Picking the current group never reorders its members.
fn parallel_groups(template: &Template, selected: usize) -> Vec<(Option<usize>, String)> {
    let mut groups = vec![(None, "Run on its own".into())];
    for group in template.review_groups() {
        let peers = group.filter(|&index| index != selected);
        if let Some(last) = peers.clone().next_back() {
            let names = peers
                .map(|index| template.reviews[index].name.as_str())
                .collect::<Vec<_>>();
            groups.push((Some(last), names.join(", ")));
        }
    }
    groups
}

impl TemplateEditor {
    pub(in crate::ui::workspace::pipelines) fn parallel_picker(
        &self,
        review: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group = self.template.review_group(review);
        let current = group.clone().rev().find(|&index| index != review);
        choice(
            "review-parallel",
            &current,
            parallel_groups(&self.template, review),
            cx,
            move |editor: &mut Self, selected, w, cx| match selected {
                Some(index) if !group.contains(&index) => editor.join(review, index, true, w, cx),
                None if current.is_some() => {
                    let after = editor.template.review_row(review) + 1;
                    editor.move_to(Item::Review(review), after, w, cx);
                }
                _ => {}
            },
        )
    }

    /// The menu of `stage` as the builder a dropdown or a right-click menu takes.
    pub(super) fn stage_menu(
        &self,
        stage: Item,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + use<> {
        let entries = stage_actions(&self.template, stage);
        let editor = cx.weak_entity();
        move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
            fill_stage_menu(menu, &editor, stage, &entries)
        }
    }

    /// The ⋯ button of the selected stage: its menu for the keyboard.
    pub(in crate::ui::workspace::pipelines) fn ordering(
        &self,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        Button::new("selected-stage-actions")
            .ghost()
            .small()
            .cursor_pointer()
            .icon(Lucide::Ellipsis)
            .accessibility_label("Stage actions")
            .tooltip("Stage actions")
            .dropdown_menu(self.stage_menu(self.selected, cx))
            .into_any_element()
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
mod tests;
