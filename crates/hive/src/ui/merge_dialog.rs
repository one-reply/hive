//! What a merge into the checked-out branch brings in and how: the branch to merge, local or
//! remote, the mode, and the commit message.
use crate::state::git::Git;
use crate::ui::dialog::field;
use crate::ui::text_field::TextField;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::{ActiveTheme as _, Icon, IndexPath, WindowExt as _, v_flex};
use gpui_kit::*;
use hive_core::git::branches::{self, Branch};
use hive_core::git::changes::Action;
use hive_core::git::merge::MergeMode;
use std::sync::Arc;

const DIALOG_WIDTH: Pixels = px(460.);

/// The modes in the order the dialog lists them, with their names there.
const MODES: [(MergeMode, &str); 4] = [
    (MergeMode::Default, "Fast-forward if possible"),
    (MergeMode::NoFastForward, "Always create a merge commit"),
    (MergeMode::FastForwardOnly, "Fast-forward only"),
    (MergeMode::Squash, "Squash into one commit"),
];

/// Opens the dialog on the active worktree, offering every branch but the checked-out one.
pub(crate) fn open(git: Entity<Git>, window: &mut Window, cx: &mut App) {
    let state = git.read(cx);
    let (Some(target), Some(into)) = (
        state.target.clone(),
        state
            .status
            .as_ref()
            .and_then(|status| status.branch.clone()),
    ) else {
        return;
    };
    let sources = Sources::new(&state.branches, &into, state.base.as_deref());
    let source = cx.new(|cx| {
        SelectState::new(
            SearchableVec::new(sources.names.clone()),
            sources.selected.map(|row| IndexPath::default().row(row)),
            window,
            cx,
        )
        .searchable(true)
    });
    let mode = cx.new(|cx| {
        SelectState::new(
            SearchableVec::new(MODES.map(|(_, name)| name.to_owned()).to_vec()),
            Some(IndexPath::default()),
            window,
            cx,
        )
    });
    let message = cx.new(|cx| InputState::new(window, cx).placeholder("Git's standard message"));
    let references = sources.references;
    window.open_alert_dialog(cx, move |dialog, _, cx| {
        let (git, target, branch) = (git.clone(), target.clone(), into.clone());
        let (source, mode, message) = (source.clone(), mode.clone(), message.clone());
        let references = references.clone();
        let chosen = selected(&source, &references, cx);
        let chosen_mode = selected_mode(&mode, cx);
        dialog
            .icon(Icon::new(Lucide::GitMerge))
            .title(format!("Merge into {into}"))
            .description(description(&into, chosen.as_deref(), chosen_mode))
            .w(DIALOG_WIDTH)
            .child(
                v_flex()
                    .gap_3()
                    .child(field("Merge from", Select::new(&source).w_full(), cx))
                    .child(field("Mode", Select::new(&mode).w_full(), cx))
                    .child(field(
                        "Commit message",
                        TextField::input(
                            Input::new(&message).disabled(!chosen_mode.takes_message()),
                            &message,
                            cx,
                        ),
                        cx,
                    ))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("Worktree: {}", target.path.display())),
                    ),
            )
            .button_props(
                DialogButtonProps::default()
                    .ok_text("Merge")
                    .show_cancel(true)
                    .on_ok(move |_, _, cx| {
                        // The dialog is drawn from a snapshot, so the worktree is asked again.
                        if git.read(cx).is_busy_at(&target) {
                            return false;
                        }
                        let Some(from) = selected(&source, &references, cx) else {
                            return false;
                        };
                        let action = Action::Merge {
                            from,
                            mode: selected_mode(&mode, cx),
                            message: message.read(cx).value().to_string(),
                            branch: branch.clone(),
                        };
                        git.update(cx, |g, cx| g.perform_at(target.clone(), action, cx));
                        true
                    }),
            )
    });
}

fn selected(
    source: &Entity<SelectState<SearchableVec<String>>>,
    references: &[String],
    cx: &App,
) -> Option<String> {
    let row = source.read(cx).selected_index(cx)?.row;
    references.get(row).cloned()
}

fn selected_mode(mode: &Entity<SelectState<SearchableVec<String>>>, cx: &App) -> MergeMode {
    mode.read(cx)
        .selected_index(cx)
        .and_then(|ix| MODES.get(ix.row))
        .map_or(MergeMode::default(), |(mode, _)| *mode)
}

/// The branches a merge into `into` can take from: every local and remote branch but `into`
/// itself, by name for the list and by full ref for Git.
struct Sources {
    names: Vec<String>,
    references: Arc<[String]>,
    /// The review base when it is offered, else the usual base of the repository.
    selected: Option<usize>,
}

impl Sources {
    fn new(branches: &[Branch], into: &str, base: Option<&str>) -> Self {
        let checked_out = format!("refs/heads/{into}");
        let offered: Vec<&Branch> = branches
            .iter()
            .filter(|branch| branch.reference != checked_out)
            .collect();
        let position = |reference: &str| offered.iter().position(|b| b.reference == reference);
        let start = base
            .and_then(position)
            .or_else(|| {
                branches::default_start(branches, None).and_then(|b| position(&b.reference))
            })
            .or((!offered.is_empty()).then_some(0));
        Self {
            names: offered.iter().map(|b| b.name.clone()).collect(),
            references: offered.iter().map(|b| b.reference.clone()).collect(),
            selected: start,
        }
    }
}

/// What the merge of `from` into `into` will do in `mode`, as the dialog says it.
fn description(into: &str, from: Option<&str>, mode: MergeMode) -> String {
    let Some(from) = from else {
        return "Pick the branch to merge.".to_owned();
    };
    let name = branches::short_name(from);
    let fetch = if from.starts_with("refs/remotes/") {
        format!("Hive fetches {name} first. ")
    } else {
        String::new()
    };
    let result = match mode {
        MergeMode::Default => format!(
            "{into} moves up to {name} when it has nothing of its own, otherwise gets a merge commit."
        ),
        MergeMode::NoFastForward => {
            format!("{into} gets a merge commit, even if it could move up.")
        }
        MergeMode::FastForwardOnly => {
            format!("{into} moves up to {name}; Git refuses if {into} has commits of its own.")
        }
        MergeMode::Squash => format!(
            "{into} gets one ordinary commit with the changes of {name}; its commits are not linked."
        ),
    };
    let conflict = match mode {
        MergeMode::FastForwardOnly => "",
        MergeMode::Squash => " A conflict waits for you to resolve it and commit.",
        _ => " A conflict pauses the merge until you continue or abort it.",
    };
    format!("{fetch}{result}{conflict}")
}

#[cfg(test)]
mod tests {
    use super::{Sources, description};
    use hive_core::git::branches::Branch;
    use hive_core::git::merge::MergeMode;

    fn branch(reference: &str) -> Branch {
        let name = reference
            .strip_prefix("refs/heads/")
            .or_else(|| reference.strip_prefix("refs/remotes/"))
            .unwrap_or(reference);
        Branch {
            reference: reference.into(),
            name: name.into(),
            remote: reference.starts_with("refs/remotes/"),
            worktree: None,
        }
    }

    fn list() -> Vec<Branch> {
        [
            "refs/heads/feature",
            "refs/heads/main",
            "refs/remotes/origin/develop",
            "refs/remotes/origin/feature",
        ]
        .map(branch)
        .to_vec()
    }

    #[test]
    fn sources_leave_out_only_the_checked_out_branch() {
        let sources = Sources::new(&list(), "feature", None);
        // Its remote namesake is another branch, and a common thing to merge.
        assert_eq!(sources.names, ["main", "origin/develop", "origin/feature"]);
        assert_eq!(
            sources.references[1].as_str(),
            "refs/remotes/origin/develop"
        );
    }

    #[test]
    fn sources_preselect_the_review_base_then_develop_then_the_first() {
        let review = Sources::new(&list(), "feature", Some("refs/heads/main"));
        assert_eq!(review.selected, Some(0));
        let usual = Sources::new(&list(), "feature", None);
        assert_eq!(usual.selected, Some(1));
        // The base is the checked-out branch itself, so it is not offered.
        let on_base = Sources::new(&list(), "main", Some("refs/heads/main"));
        assert_eq!(on_base.names[on_base.selected.unwrap()], "origin/develop");

        let alone = Sources::new(&[branch("refs/heads/main")], "main", None);
        assert!(alone.names.is_empty());
        assert_eq!(alone.selected, None);
    }

    #[test]
    fn the_description_names_the_fetch_and_what_each_mode_does() {
        let remote = description(
            "feature",
            Some("refs/remotes/origin/develop"),
            MergeMode::Default,
        );
        assert!(remote.starts_with("Hive fetches origin/develop first. feature moves up"));
        assert!(remote.ends_with("until you continue or abort it."));

        let local = description("feature", Some("refs/heads/main"), MergeMode::Squash);
        assert!(local.starts_with("feature gets one ordinary commit with the changes of main"));
        assert!(local.ends_with("resolve it and commit."));

        let fast = description(
            "feature",
            Some("refs/heads/main"),
            MergeMode::FastForwardOnly,
        );
        assert!(fast.contains("Git refuses"));
        assert!(!fast.contains("conflict"));

        assert_eq!(
            description("feature", None, MergeMode::NoFastForward),
            "Pick the branch to merge."
        );
    }
}
