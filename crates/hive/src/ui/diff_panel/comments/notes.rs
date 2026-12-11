//! The collected review comments card at the top of the feedback dialog: file icons, concise
//! line coordinates, one-line excerpts, per-comment removal, and whole-draft clearing.
use super::DraftPrompt;
use crate::{
    state::git::Git,
    ui::{
        count::counted,
        files_panel::icons,
        hover::{ButtonLook, Hover, SmoothButton as _},
    },
};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _, button::Button, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hive_core::{
    git::{
        diff::DiffSource,
        review_notes::{self, Line, Note},
    },
    projects::Target,
    settings::FileIcons,
};
use std::{collections::HashSet, path::Path};

const NOTES_LIST_MAX_HEIGHT: Pixels = px(136.);
const FILE_ICON_SIZE: f32 = 0.875;
const PATH_MAX_WIDTH: Pixels = px(180.);

pub(super) fn render_notes_card(
    git: &Entity<Git>,
    target: &Target,
    draft: &DraftPrompt,
    icon_mode: FileIcons,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let notes = git.read(cx).notes(target).to_vec();
    let clear_hover = Hover::new("clear-review", window, cx);
    let (cleared_git, cleared_target) = (git.clone(), target.clone());
    let rows: Vec<_> = notes
        .iter()
        .enumerate()
        .map(|(ix, note)| {
            let remove_id = ElementId::NamedInteger("remove-review-note".into(), ix as u64);
            let remove_hover = Hover::new(remove_id.clone(), window, cx);
            let (git, target, draft) = (git.clone(), target.clone(), draft.clone());
            let theme = cx.theme();
            let excerpt = note_excerpt(&note.text);
            h_flex()
                .flex_none()
                .w_full()
                .min_w_0()
                .items_center()
                .gap_2()
                .px_3()
                .py_1p5()
                .when(ix > 0, |row| row.border_t_1().border_color(theme.border))
                .text_xs()
                .child(icons::render(
                    Path::new(&note.path),
                    false,
                    false,
                    icon_mode,
                    rems(FILE_ICON_SIZE),
                    cx,
                ))
                .child(
                    div()
                        .flex_none()
                        .max_w(PATH_MAX_WIDTH)
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(note.path.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(theme.mono_font_family.clone())
                        .text_color(theme.muted_foreground)
                        .child(note_location(note)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .child(excerpt),
                )
                .child(
                    Button::new(remove_id)
                        .cursor_pointer()
                        .xsmall()
                        .icon(Lucide::X)
                        .accessibility_label("Remove comment")
                        .tooltip("Remove comment")
                        .on_click(move |_, window, cx| {
                            remove_note_and_sync(&git, &target, ix, &draft, window, cx)
                        })
                        .smooth_hover(ButtonLook::Ghost, &remove_hover, cx),
                )
        })
        .collect();
    let theme = cx.theme();
    v_flex()
        .overflow_hidden()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .px_3()
                .py_1()
                .bg(theme.muted)
                .border_b_1()
                .border_color(theme.border)
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.muted_foreground)
                        .child(notes_heading(&notes)),
                )
                .child(
                    Button::new("clear-review")
                        .cursor_pointer()
                        .xsmall()
                        .icon(Lucide::Trash)
                        .label("Clear draft")
                        .on_click(move |_, window, cx| {
                            cleared_git.update(cx, |git, cx| git.clear_notes(&cleared_target, cx));
                            window.close_dialog(cx);
                        })
                        .smooth_hover(ButtonLook::Ghost, &clear_hover, cx),
                ),
        )
        .child(
            v_flex()
                .id("review-feedback-notes")
                .max_h(NOTES_LIST_MAX_HEIGHT)
                .overflow_y_scroll()
                .children(rows),
        )
}

/// Removes `ix` from `git` and regenerates the feedback textarea only if the reviewer has not
/// customized it by hand; closes the dialog when removing the last untouched comment.
fn remove_note_and_sync(
    git: &Entity<Git>,
    target: &Target,
    ix: usize,
    draft: &DraftPrompt,
    window: &mut Window,
    cx: &mut App,
) {
    let untouched = draft.is_untouched(cx);
    git.update(cx, |git, cx| git.remove_note(target, ix, cx));
    let remaining = git.read(cx).notes(target);
    if remaining.is_empty() && untouched {
        window.close_dialog(cx);
        return;
    }
    let next_prompt = review_notes::prompt(remaining);
    if untouched {
        draft.replace(next_prompt, window, cx);
    } else {
        *draft.last_generated.borrow_mut() = next_prompt;
    }
}

pub(super) fn range_label(start: usize, end: usize) -> String {
    if start == end {
        format!("line {start}")
    } else {
        format!("lines {start}–{end}")
    }
}

fn notes_heading(notes: &[Note]) -> String {
    let files: HashSet<&str> = notes.iter().map(|note| note.path.as_str()).collect();
    let comments = counted(notes.len(), "comment", "comments");
    if files.len() > 1 {
        format!(
            "{comments} across {}",
            counted(files.len(), "file", "files")
        )
    } else {
        comments
    }
}

fn note_location(note: &Note) -> String {
    let lines = match (note.start, note.end) {
        (Line::Modified(a), Line::Modified(b)) if a == b => format!("L{a}"),
        (Line::Modified(a), Line::Modified(b)) => format!("L{a}–{b}"),
        (Line::Original(a), Line::Original(b)) if a == b => format!("−L{a}"),
        (Line::Original(a), Line::Original(b)) => format!("−L{a}–{b}"),
        (start, end) => format!("{}–{}", short_line(start), short_line(end)),
    };
    let source = match &note.source {
        DiffSource::WorkingTree => "unstaged".into(),
        DiffSource::Staged => "staged".into(),
        DiffSource::Untracked => "untracked".into(),
        DiffSource::Commit(oid) => oid.chars().take(7).collect(),
        DiffSource::Compare(base) => base.clone(),
    };
    format!("{lines} · {source}")
}

fn short_line(endpoint: Line) -> String {
    match endpoint {
        Line::Original(n) => format!("−L{n}"),
        Line::Modified(n) => format!("+L{n}"),
    }
}

fn note_excerpt(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::{
        DraftPrompt, note_excerpt, note_location, notes_heading, range_label, remove_note_and_sync,
    };
    use crate::state::{git::Git, projects::Projects, store::Store};
    use crate::ui::destructive::testing::window;
    use gpui_kit as gpui;
    use gpui_kit::component::input::TextareaState;
    use gpui_kit::{AppContext as _, TestAppContext};
    use hive_core::{
        git::{
            diff::DiffSource,
            review_notes::{self, Line, Note},
        },
        host::Host,
        projects::Target,
        state::{Access, StateError},
    };
    use std::{cell::RefCell, rc::Rc};

    #[test]
    fn note_summaries_format_compact_human_labels() {
        let first = Note {
            path: "src/lib.rs".into(),
            source: DiffSource::WorkingTree,
            start: Line::Modified(2),
            end: Line::Modified(2),
            text: "  guard   empty\ninput ".into(),
        };
        let second = Note {
            path: "src/main.rs".into(),
            source: DiffSource::Commit("abcdef0123456".into()),
            start: Line::Original(4),
            end: Line::Modified(9),
            text: "check error path".into(),
        };
        assert_eq!(note_location(&first), "L2 · unstaged");
        assert_eq!(note_location(&second), "−L4–+L9 · abcdef0");
        assert_eq!(note_excerpt(&first.text), "guard empty input");
        assert_eq!(notes_heading(std::slice::from_ref(&first)), "1 comment");
        assert_eq!(notes_heading(&[first, second]), "2 comments across 2 files");
        assert_eq!(range_label(2, 2), "line 2");
        assert_eq!(range_label(2, 7), "lines 2–7");
    }

    #[gpui::test]
    fn removing_a_comment_regenerates_an_untouched_prompt_and_preserves_custom_edits(
        cx: &mut TestAppContext,
    ) {
        let cx = window(cx);
        let target = Target {
            host: Host::Local,
            project: "/fixture".into(),
            path: "/fixture/worktree".into(),
        };
        let note = |text: &str| Note {
            path: "lib.rs".into(),
            source: DiffSource::WorkingTree,
            start: Line::Modified(1),
            end: Line::Modified(2),
            text: text.into(),
        };
        cx.update(|window, cx| {
            let store = cx.new(|cx| {
                Store::new(
                    Err(StateError::Io {
                        operation: "test",
                        path: "/fixture/state.json".into(),
                        source: std::io::Error::other("read only"),
                    }),
                    Access::Held,
                    cx,
                )
            });
            let projects = cx.new(|cx| Projects::new(&store, cx));
            let git = cx.new(|cx| {
                let mut git = Git::new(projects, cx);
                git.add_note(target.clone(), note("first"), cx);
                git.add_note(target.clone(), note("second"), cx);
                git.add_note(target.clone(), note("third"), cx);
                git
            });
            let initial = review_notes::prompt(git.read(cx).notes(&target));
            let draft = DraftPrompt {
                input: cx.new(|cx| TextareaState::new(window, cx).default_value(initial.clone())),
                last_generated: Rc::new(RefCell::new(initial)),
            };

            remove_note_and_sync(&git, &target, 0, &draft, window, cx);
            assert_eq!(git.read(cx).notes(&target).len(), 2);
            assert!(!draft.input.read(cx).value().contains("first"));
            assert!(draft.input.read(cx).value().contains("1. \"lib.rs\""));

            let custom = "Custom instructions written by reviewer";
            draft
                .input
                .update(cx, |input, cx| input.set_value(custom, window, cx));
            remove_note_and_sync(&git, &target, 0, &draft, window, cx);
            assert_eq!(git.read(cx).notes(&target).len(), 1);
            assert_eq!(draft.input.read(cx).value().as_ref(), custom);
        });
    }
}
