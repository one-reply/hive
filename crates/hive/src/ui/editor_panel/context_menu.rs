//! The editor's right-click menu: Prepare Agent Draft above the editing items, each with its
//! icon. The editing items keep gpui-component's rules for when they are available.
use super::*;
use gpui_kit::base::input::{self as base_input, InputContextMenuCapabilities};
use gpui_kit::component::native_menu::NativeMenu;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    AgentDraft,
    FixWithAgent,
    Definition,
    TypeDefinition,
    Implementation,
    CodeActions,
    ShowChange,
    RevertChange,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

impl Item {
    fn label(self) -> &'static str {
        match self {
            // The ellipsis: a dialog asks for the task before anything is sent.
            Self::AgentDraft => "Prepare Agent Draft…",
            Self::FixWithAgent => "Fix with Agent…",
            Self::Definition => "Go to Definition",
            Self::TypeDefinition => "Go to Type Definition",
            Self::Implementation => "Go to Implementations",
            Self::CodeActions => "Show Code Actions",
            Self::ShowChange => "Show Changed Lines",
            Self::RevertChange => "Revert Changed Lines",
            Self::Cut => "Cut",
            Self::Copy => "Copy",
            Self::Paste => "Paste",
            Self::SelectAll => "Select All",
        }
    }

    fn icon(self) -> Lucide {
        match self {
            Self::AgentDraft => Lucide::BotMessageSquare,
            Self::FixWithAgent => Lucide::Wrench,
            Self::Definition => Lucide::SquareArrowOutUpRight,
            Self::TypeDefinition => Lucide::Shapes,
            Self::Implementation => Lucide::ListTree,
            Self::CodeActions => Lucide::Lightbulb,
            Self::ShowChange => Lucide::FileDiff,
            Self::RevertChange => Lucide::Undo2,
            Self::Cut => Lucide::Scissors,
            Self::Copy => Lucide::Copy,
            Self::Paste => Lucide::ClipboardPaste,
            Self::SelectAll => Lucide::SquareDashed,
        }
    }

    fn action(self) -> Box<dyn Action> {
        match self {
            Self::AgentDraft => Box::new(SelectionToAgent),
            Self::FixWithAgent => Box::new(FixWithAgent),
            Self::Definition => Box::new(base_input::GoToDefinition),
            Self::TypeDefinition => Box::new(GoToTypeDefinition),
            Self::Implementation => Box::new(GoToImplementation),
            Self::CodeActions => Box::new(base_input::ToggleCodeActions),
            Self::ShowChange => Box::new(ShowChange),
            Self::RevertChange => Box::new(RevertChange),
            Self::Cut => Box::new(base_input::Cut),
            Self::Copy => Box::new(base_input::Copy),
            Self::Paste => Box::new(base_input::Paste),
            Self::SelectAll => Box::new(base_input::SelectAll),
        }
    }
}

/// What the editor's surroundings add to the menu.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Extras {
    /// The caret is on a block that differs from the last commit.
    pub changed: bool,
    /// The language server reports problems on the selected lines; Fix with Agent appears
    /// only then.
    pub problems: bool,
    /// The language server answers these lookups; their items appear only then.
    pub type_definition: bool,
    pub implementation: bool,
}

/// The menu for what the editor offers now, in order: `None` is a separator, the flag says
/// whether the item is available.
fn entries(offers: &InputContextMenuCapabilities, extras: Extras) -> Vec<Option<(Item, bool)>> {
    let enabled = !offers.is_disabled();
    // A read-only editor still navigates the code; it only refuses to change the text.
    let editable = enabled && !offers.is_readonly();
    let copyable = offers.is_copyable();
    let mut entries = vec![Some((Item::AgentDraft, offers.has_selection()))];
    if extras.problems {
        entries.push(Some((Item::FixWithAgent, true)));
    }
    entries.push(None);
    if offers.is_code_editor() {
        entries.push(Some((Item::Definition, enabled && offers.has_definition())));
        if extras.type_definition {
            entries.push(Some((Item::TypeDefinition, enabled)));
        }
        if extras.implementation {
            entries.push(Some((Item::Implementation, enabled)));
        }
        entries.extend([
            Some((Item::CodeActions, editable && offers.has_code_actions())),
            None,
            Some((Item::ShowChange, extras.changed)),
            Some((Item::RevertChange, editable && extras.changed)),
            None,
        ]);
    }
    entries.extend([
        Some((Item::Cut, editable && copyable)),
        Some((Item::Copy, copyable)),
        // Offered whenever the text can change; an empty clipboard pastes nothing.
        Some((Item::Paste, editable)),
        None,
        Some((Item::SelectAll, true)),
    ]);
    entries
}

pub(super) fn build(
    menu: NativeMenu,
    offers: &InputContextMenuCapabilities,
    extras: Extras,
) -> NativeMenu {
    entries(offers, extras)
        .into_iter()
        .fold(menu, |menu, entry| match entry {
            None => menu.separator(),
            Some((item, enabled)) => {
                menu.menu_with_icon_disabled(item.label(), item.icon(), !enabled, item.action())
            }
        })
}

#[cfg(test)]
mod tests {
    use super::{Extras, InputContextMenuCapabilities, Item, entries};

    fn available(offers: InputContextMenuCapabilities) -> Vec<Item> {
        entries(&offers, Extras::default())
            .into_iter()
            .flatten()
            .filter_map(|(item, enabled)| enabled.then_some(item))
            .collect()
    }

    #[test]
    fn the_agent_draft_comes_first_and_needs_a_selection() {
        let editor = InputContextMenuCapabilities::new().code_editor(true);
        let order: Vec<_> = entries(&editor, Extras::default())
            .into_iter()
            .map(|entry| entry.map(|(item, _)| item))
            .collect();
        use Item::*;
        assert_eq!(
            order,
            [
                Some(AgentDraft),
                None,
                Some(Definition),
                Some(CodeActions),
                None,
                Some(ShowChange),
                Some(RevertChange),
                None,
                Some(Cut),
                Some(Copy),
                Some(Paste),
                None,
                Some(SelectAll)
            ]
        );
        assert_eq!(available(editor), [Paste, SelectAll]);
        assert_eq!(
            available(editor.selection(true)),
            [AgentDraft, Cut, Copy, Paste, SelectAll]
        );
    }

    #[test]
    fn a_read_only_editor_navigates_and_copies_but_changes_nothing() {
        use Item::*;
        let offers = InputContextMenuCapabilities::new()
            .code_editor(true)
            .readonly(true)
            .selection(true)
            .go_to_definition(true)
            .code_actions(true);
        assert_eq!(available(offers), [AgentDraft, Definition, Copy, SelectAll]);
    }

    #[test]
    fn a_changed_block_can_be_shown_anywhere_but_reverted_only_in_an_editable_editor() {
        use Item::*;
        let changed = |offers| {
            let extras = Extras {
                changed: true,
                ..Extras::default()
            };
            entries(&offers, extras)
                .into_iter()
                .flatten()
                .filter(|(item, _)| matches!(item, ShowChange | RevertChange))
                .collect::<Vec<_>>()
        };
        let editor = InputContextMenuCapabilities::new().code_editor(true);
        assert_eq!(changed(editor), [(ShowChange, true), (RevertChange, true)]);
        assert_eq!(
            changed(editor.readonly(true)),
            [(ShowChange, true), (RevertChange, false)]
        );
        assert_eq!(changed(InputContextMenuCapabilities::new()), []);
    }

    #[test]
    fn fix_with_agent_follows_the_agent_draft_only_when_the_lines_have_problems() {
        use Item::*;
        let editor = InputContextMenuCapabilities::new().code_editor(true);
        let first = |problems| {
            let extras = Extras {
                problems,
                ..Extras::default()
            };
            entries(&editor, extras)
                .into_iter()
                .take(3)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            first(true),
            [Some((AgentDraft, false)), Some((FixWithAgent, true)), None]
        );
        assert_eq!(first(false)[..2], [Some((AgentDraft, false)), None]);
    }

    #[test]
    fn lookups_the_server_answers_follow_go_to_definition() {
        use Item::*;
        let offers = InputContextMenuCapabilities::new()
            .code_editor(true)
            .go_to_definition(true);
        let extras = Extras {
            type_definition: true,
            implementation: true,
            ..Extras::default()
        };
        assert_eq!(
            available(offers)[..1],
            [Definition],
            "nothing more without a server answering them"
        );
        let navigation: Vec<_> = entries(&offers, extras)
            .into_iter()
            .flatten()
            .take(4)
            .collect();
        assert_eq!(
            navigation,
            [
                (AgentDraft, false),
                (Definition, true),
                (TypeDefinition, true),
                (Implementation, true)
            ]
        );
    }
}
