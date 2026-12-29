//! The library previews executable routes and the selected project's actual runs.
use super::*;
use crate::state::pipelines::RunStatus;
use crate::ui::hover::{SmoothHoverBg as _, WIDE_HOVER_DURATION};
use crate::ui::list_scroll::replace_rows;
use gpui_kit::component::{
    button::ButtonVariants as _,
    menu::{ContextMenuExt as _, PopupMenu},
};
use hive_core::pipeline::draft::LaunchDraft;

mod draft;
mod entries;
mod reorder;
mod runs;
use draft::draft_row;
pub(super) use draft::draft_title;
pub(super) use entries::Entry;
use entries::entries;
use runs::run_row;
pub(super) use runs::{DETAIL_SEPARATOR, RunRow};

/// Strength of the selection accent a hovered, unselected template card's border eases to.
const HOVER_BORDER_OPACITY: f32 = 0.6;
/// Space around the page, the same as around the other pipeline screens.
const PAGE_PADDING: Pixels = px(24.);
/// Space between the template cards and the run history.
const WORKFLOWS_GAP: Pixels = px(32.);
const ROW_GAP: Pixels = px(4.);
/// How far beyond the view rows are drawn, so scrolling and Tab meet rows that are already there.
pub(super) const HISTORY_OVERDRAW: Pixels = px(240.);
/// How often the ages of the listed runs are worded anew.
const AGE_TICK: Duration = Duration::from_secs(60);
impl PipelinePanel {
    /// The library page as a virtual list: the workflows block, then the project's runs.
    pub(super) fn library(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let state = AppState::get(cx);
        let pipelines = state.pipelines.read(cx);
        let runs: Vec<_> = state
            .store
            .read(cx)
            .state
            .pipelines
            .runs
            .iter()
            .rev()
            .filter(|run| run.host() == &self.host && run.owner() == self.project)
            .map(|run| (run.id(), pipelines.status(run, cx)))
            .collect();
        let elsewhere: Vec<_> = pipelines
            .attention(cx)
            .into_iter()
            .filter(|(_, (host, owner), _)| host != &self.host || owner != &self.project)
            .map(|(id, ..)| id)
            .collect();
        let has_draft = self.saved_draft(cx).is_some();
        let entries: Rc<[Entry]> = entries(&runs, has_draft, &elsewhere).into();
        if *self.entries != *entries {
            replace_rows(&self.history, &self.entries, &entries);
            self.entries = entries.clone();
        }
        if !runs.is_empty() {
            self.keep_ages_current(cx);
        }
        let view = cx.entity().downgrade();
        let page = list(self.history.clone(), move |ix, window, cx| {
            view.update(cx, |this, cx| this.entry(&entries, ix, window, cx))
                .unwrap_or_else(|_| div().into_any_element())
        });
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(page.size_full())
            .into_any_element()
    }

    /// Run ages are worded to the minute, and the cached panel repaints only when told to.
    /// The tick is armed by a render, so it stops once the library is no longer drawn.
    fn keep_ages_current(&mut self, cx: &mut Context<Self>) {
        if self.age_tick.is_some() {
            return;
        }
        self.age_tick = Some(cx.spawn(async move |panel, cx| {
            cx.background_executor().timer(AGE_TICK).await;
            let _ = panel.update(cx, |panel, cx| {
                panel.age_tick = None;
                cx.notify();
            });
        }));
    }

    fn entry(
        &self,
        entries: &[Entry],
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(entry) = entries.get(ix) else {
            return div().into_any_element();
        };
        let body = match *entry {
            Entry::Workflows => self.workflows(window, cx).into_any_element(),
            Entry::Section(title) => heading(title).into_any_element(),
            Entry::Run(id) => self.run_entry(id, window, cx),
            Entry::Draft => match self.saved_draft(cx).cloned() {
                Some(draft) => draft_row(&draft, window, cx),
                None => div().into_any_element(),
            },
            Entry::Elsewhere(id) => self.elsewhere_entry(id, window, cx),
            Entry::NoRuns => h_flex()
                .gap_2()
                .py_3()
                .child(
                    Icon::new(Lucide::Clock)
                        .size_4()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(subtle("No runs in this project yet.", cx))
                .into_any_element(),
        };
        let below = if ix + 1 == entries.len() {
            PAGE_PADDING
        } else if *entry == Entry::Workflows {
            WORKFLOWS_GAP
        } else {
            ROW_GAP
        };
        div()
            .px(PAGE_PADDING)
            .when(ix == 0, |el| el.pt(PAGE_PADDING))
            .pb(below)
            .child(body)
            .into_any_element()
    }

    /// The project's draft as it was last saved; the row reads its task from here.
    pub(super) fn saved_draft<'a>(&self, cx: &'a App) -> Option<&'a LaunchDraft> {
        let drafts = &AppState::get(cx).store.read(cx).state.pipelines.drafts;
        drafts
            .iter()
            .find(|draft| draft.host == self.host && draft.owner == self.project)
    }

    fn run_entry(&self, id: u64, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let state = AppState::get(cx);
        let runs = &state.store.read(cx).state.pipelines.runs;
        let Some(run) = runs.iter().find(|run| run.id() == id) else {
            return div().into_any_element();
        };
        let status = state.pipelines.read(cx).status(run, cx);
        let row = RunRow::of(run, status, hive_core::pipeline::now_ms());
        run_row(row, window, cx)
    }

    /// A run of another project that waits for the user; a click goes to it.
    fn elsewhere_entry(&self, id: u64, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let waiting = AppState::get(cx).pipelines.read(cx).attention(cx);
        let Some((_, (host, owner), task)) = waiting.into_iter().find(|(run, ..)| *run == id)
        else {
            return div().into_any_element();
        };
        button(
            ("other-project-run", id),
            match host {
                Host::Local => format!("{} · {task}", path_name(&owner)),
                Host::Ssh { target } => format!("{} · {target} · {task}", path_name(&owner)),
            },
            ButtonLook::Ghost,
            window,
            cx,
            move |_, _, cx| {
                AppState::get(cx)
                    .pipelines
                    .clone()
                    .update(cx, |p, cx| p.reveal(id, cx))
            },
        )
        .into_any_element()
    }

    /// The title, the actions and the template cards.
    fn workflows(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let templates = AppState::get(cx)
            .store
            .read(cx)
            .state
            .pipelines
            .templates
            .clone();
        let draft_template = self.draft_template(cx).cloned();
        let selected = templates
            .iter()
            .position(|t| Some(&t.name) == self.selected_template.as_ref())
            .unwrap_or(0);
        let mut actions = h_flex()
            .gap_2()
            .flex_wrap()
            .child(button_with_icon_and_size(
                "pipeline-prompts",
                "Prompts",
                Lucide::MessageSquareText,
                ButtonLook::Outline,
                ButtonSize::Small,
                window,
                cx,
                |_, _, cx| crate::ui::settings::open_pipelines(cx),
            ))
            .child(button_with_icon_and_size(
                "new-template",
                "New template",
                Lucide::Plus,
                ButtonLook::Outline,
                ButtonSize::Small,
                window,
                cx,
                |p, w, cx| p.edit(None, w, cx),
            ));
        let has_draft = draft_template.is_some();
        if let Some(launch) = draft_template.or_else(|| templates.get(selected).cloned()) {
            actions = actions.child(button_with_icon_and_size(
                "launch-template",
                if has_draft {
                    "Resume draft"
                } else {
                    "Start run"
                },
                Lucide::Play,
                ButtonLook::Primary,
                ButtonSize::Small,
                window,
                cx,
                move |p, w, cx| p.launch(launch.clone(), w, cx),
            ));
        }
        let mut cards = h_flex().items_stretch().gap_3().flex_wrap();
        for (i, t) in templates.iter().enumerate() {
            let id = SharedString::from(format!("workflow-template-{}", t.name));
            let hover = Hover::new(id.clone(), window, cx);
            let selected = selected == i;
            let name = t.name.clone();
            let pick = move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                this.selected_template = Some(name.clone());
                cx.notify()
            };
            let summary = summary_line(recipe_summary(t), cx);
            let accent = cx.theme().ring;
            let panel = cx.entity();
            let template = t.clone();
            let menu = move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
                template_menu(menu, &panel, &template)
            };
            let more = Button::new(("workflow-menu", i))
                .cursor_pointer()
                .ghost()
                .xsmall()
                .icon(Lucide::Ellipsis)
                .accessibility_label(format!("Actions for {}", t.name))
                .tooltip("Workflow actions")
                .dropdown_menu(menu.clone());
            let bottom = v_flex()
                .px_3()
                .py_2p5()
                .gap_1()
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .flex_1()
                                .truncate()
                                .child(t.name.clone()),
                        )
                        .child(
                            Icon::new(if selected {
                                Lucide::CircleCheck
                            } else {
                                Lucide::Circle
                            })
                            .size_4()
                            .text_color(if selected {
                                accent
                            } else {
                                cx.theme().muted_foreground
                            }),
                        ),
                )
                .child(
                    h_flex()
                        .items_start()
                        .gap_2()
                        .child(summary)
                        .child(div().flex_none().child(more)),
                );
            let card = v_flex()
                .id(id)
                .role(Role::Button)
                .aria_label(t.name.clone())
                .aria_toggled(if selected {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .tab_index(0)
                .min_w(rems(11.))
                .max_w(rems(20.))
                .flex_1()
                .border_1()
                .bg(if selected {
                    cx.theme().tab_active
                } else {
                    cx.theme().secondary
                })
                .border_color(if selected {
                    accent
                } else {
                    hover.mix(cx.theme().border, accent.opacity(HOVER_BORDER_OPACITY))
                })
                .on_hover(hover.listener())
                .rounded_lg()
                .overflow_hidden()
                .cursor_pointer()
                .focus_visible(move |s| s.border_color(accent))
                .child(map::miniature(t, cx))
                .child(bottom);
            let card = reorder::reorderable(card, t, |name, onto, cx| {
                AppState::get(cx)
                    .pipelines
                    .clone()
                    .update(cx, |p, cx| p.move_template(name, onto, cx));
            });
            cards = cards.child(on_activate(card, cx, pick).context_menu(menu));
        }
        if templates.is_empty() {
            cards = cards.child(subtle("Create a template to start a run.", cx));
        }
        v_flex()
            .gap_5()
            .child(
                h_flex()
                    .gap_3()
                    .flex_wrap()
                    .justify_between()
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Workflows"),
                    )
                    .child(actions),
            )
            .child(cards)
    }
}

fn template_menu(menu: PopupMenu, panel: &Entity<PipelinePanel>, template: &Template) -> PopupMenu {
    let duplicate_panel = panel.clone();
    let source = template.clone();
    let panel = panel.clone();
    let edit = template.clone();
    let delete = template.clone();
    menu.item(
        PopupMenuItem::new("Edit workflow")
            .icon(Lucide::Pencil)
            .on_click(move |_, window, cx| {
                panel.update(cx, |p, cx| p.edit(Some(edit.clone()), window, cx));
            }),
    )
    .item(
        PopupMenuItem::new("Duplicate template")
            .icon(Lucide::Copy)
            .on_click(move |_, window, cx| {
                let pipelines = AppState::get(cx).pipelines.clone();
                match pipelines.update(cx, |p, cx| p.duplicate_template(&source, cx)) {
                    Ok(copy) => duplicate_panel.update(cx, |p, cx| {
                        p.selected_template = Some(copy.name.clone());
                        p.edit(Some(copy), window, cx);
                    }),
                    Err(error) => window.push_notification(Notification::error(error), cx),
                }
            }),
    )
    .separator()
    .item(
        PopupMenuItem::new("Delete template…")
            .icon(Lucide::Trash)
            .on_click(move |_, window, cx| confirm_delete(&delete, window, cx)),
    )
}

fn confirm_delete(template: &Template, window: &mut Window, cx: &mut App) {
    let template = template.clone();
    window.open_alert_dialog(cx, move |alert, _, _| {
        let template = template.clone();
        crate::ui::destructive::confirmation(alert
            .confirm()
            .title(format!("Delete “{}”?", template.name))
            .description(
                "This removes the template from all projects. Existing runs keep their workflow.",
            ), "Delete", move |window, cx| {
                let pipelines = AppState::get(cx).pipelines.clone();
                if let Err(error) = pipelines.update(cx, |p, cx| p.delete_template(&template, cx)) {
                    window.push_notification(Notification::error(error), cx);
                }
                true
            })
    });
}

/// A recipe's shape: its lanes and reviews, or for a test recipe its testers. Both kinds wait
/// for the user twice: at the plan and at the end.
fn recipe_summary(t: &Template) -> Vec<String> {
    let mut parts = match t.kind {
        hive_core::pipeline::RecipeKind::Change => vec![
            count(t.lanes.len(), "lane", "lanes"),
            count(t.reviews.len(), "review", "reviews"),
        ],
        // The bug report stage tests nothing: it is named apart from the testers.
        hive_core::pipeline::RecipeKind::Test => {
            let reports = |step: &&hive_core::pipeline::Step| {
                step.review_role == hive_core::pipeline::ReviewRole::Report
            };
            let testers = t.reviews.iter().filter(|step| !reports(step)).count();
            let mut parts = vec!["Test".to_owned(), count(testers, "tester", "testers")];
            if t.reviews.iter().any(|step| reports(&step)) {
                parts.push("bug report".to_owned());
            }
            parts
        }
    };
    parts.push("2 decisions".to_owned());
    parts
}

/// The summary under a recipe card's name. A narrow card wraps it between parts, never inside
/// one, so every part stays readable instead of running past the card's edge.
fn summary_line(parts: Vec<String>, cx: &App) -> Div {
    let mut line = h_flex().flex_1().min_w_0().flex_wrap().gap_x_1p5();
    for (i, part) in parts.into_iter().enumerate() {
        if i > 0 {
            line = line.child(subtle("·", cx));
        }
        line = line.child(subtle(part, cx).whitespace_nowrap());
    }
    line
}

#[cfg(test)]
mod tests {
    use super::{Template, recipe_summary};

    #[test]
    fn a_recipe_summary_names_lanes_and_reviews_or_testers() {
        assert_eq!(
            recipe_summary(&Template::default()),
            ["1 lane", "3 reviews", "2 decisions"]
        );
        assert_eq!(
            recipe_summary(&Template::exploratory_test()),
            ["Test", "1 tester", "bug report", "2 decisions"]
        );
        assert_eq!(
            recipe_summary(&Template::release_qa()),
            ["Test", "4 testers", "bug report", "2 decisions"]
        );
    }
}
