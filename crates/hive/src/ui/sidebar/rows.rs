//! The worktree cards under a project header, joined to it by tree lines. A card that
//! arrives unfolds into place and a removed one folds away, so the cards below it slide.
use super::*;

/// A card the list moves: a worktree, or a placeholder while one is being created.
#[derive(Clone)]
enum Listed {
    Worktree(Worktree),
    Creating(usize),
}

impl Listed {
    fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Worktree(a), Self::Worktree(b)) => a.path == b.path,
            (Self::Creating(a), Self::Creating(b)) => a == b,
            _ => false,
        }
    }
}

/// A row with the height it takes at rest and how far it is unfolded.
struct Row {
    element: AnyElement,
    height: Pixels,
    unfolded: f32,
}

impl Row {
    fn at_rest((element, height): (AnyElement, Pixels)) -> Self {
        Self {
            element,
            height,
            unfolded: 1.,
        }
    }
}

impl Sidebar {
    /// The cards under a project header, `unfolded` of their height while the project folds.
    pub(super) fn render_list(
        &self,
        project: &Project,
        unfolded: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = self.render_rows(project, window, cx);
        let last = rows.len().saturating_sub(1);
        let line = cx.theme().sidebar_foreground.opacity(TREE_LINE_OPACITY);
        let prefix = format!("worktree-row:{:?}:{:?}", project.host, project.path);
        v_flex()
            .overflow_hidden()
            .when(unfolded < 1., |list| {
                let height = rows
                    .iter()
                    .map(|row| (row.height + ROW_GAP) * row.unfolded)
                    .sum::<Pixels>();
                list.h(height * unfolded)
            })
            .children(rows.into_iter().enumerate().map(|(ix, row)| {
                let branch = tree_branch(row.element, row.height, ix == last, line);
                if row.unfolded < 1. {
                    reveal(
                        SharedString::from(format!("{prefix}:{ix}")),
                        row.unfolded,
                        branch,
                    )
                } else {
                    branch.into_any_element()
                }
            }))
            .into_any_element()
    }

    /// Cards under a project header with their heights.
    fn render_rows(
        &self,
        project: &Project,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Row> {
        let mut rows = vec![];
        if let Some(error) = self
            .projects
            .read(cx)
            .errors
            .get(&(project.host.clone(), project.path.clone()))
            .cloned()
        {
            rows.push(Row::at_rest(
                self.render_scan_retry(project, error, window, cx),
            ));
        }
        let host = host_label(&project.host);
        if project.worktrees.is_empty() {
            let target = CardTarget {
                host: &project.host,
                project: &project.path,
                worktree: None,
                path: &project.path,
            };
            let agents = self.agents_section(target, window, cx);
            let projects = self.projects.read(cx);
            let folder = WorktreeCard {
                path: project.path.clone(),
                title: project.name.clone().into(),
                meta: Some(Meta::Path(project.path.display().to_string().into())),
                is_primary: false,
                is_active: projects.is_active(&project.host, &project.path),
                is_selected: projects.is_selected(&project.host, &project.path, None),
                agents,
            };
            rows.push(Row::at_rest(self.render_card(
                project,
                None,
                folder,
                host.as_ref(),
                window,
                cx,
            )));
        }
        let creating = self
            .projects
            .read(cx)
            .creating_count(&project.host, &project.path);
        let listed: Vec<Listed> = project
            .visible_worktrees()
            .map(|(_, worktree)| Listed::Worktree(worktree.clone()))
            .chain((0..creating).map(Listed::Creating))
            .collect();
        let moved = moved_item(
            SharedString::from(format!(
                "worktree-list:{:?}:{:?}",
                project.host, project.path
            )),
            &listed,
            Listed::is_same,
            window,
            cx,
        );
        for (item, unfolded) in placed(&listed, moved) {
            let (element, height) = match &item {
                Listed::Worktree(worktree) => {
                    self.render_worktree(project, worktree, host.as_ref(), window, cx)
                }
                Listed::Creating(_) => (render_creating(cx).into_any_element(), CREATING_HEIGHT),
            };
            rows.push(Row {
                element,
                height,
                unfolded,
            });
        }
        rows
    }

    fn render_scan_retry(
        &self,
        project: &Project,
        error: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Pixels) {
        let hover = Hover::new(
            SharedString::from(format!("scan-retry:{:?}:{:?}", project.host, project.path)),
            window,
            cx,
        );
        let projects = self.projects.clone();
        (
            Button::new(SharedString::from(format!(
                "retry:{:?}:{:?}",
                project.host, project.path
            )))
            .cursor_pointer()
            .small()
            .label("Scan failed · Retry")
            .tooltip(error)
            .on_click(move |_, _, cx| {
                projects.update(cx, |projects, cx| projects.rescan(cx).detach())
            })
            .smooth_hover(ButtonLook::Ghost, &hover, cx)
            .into_any_element(),
            CREATING_HEIGHT,
        )
    }

    fn render_worktree(
        &self,
        project: &Project,
        worktree: &Worktree,
        host: Option<&SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Pixels) {
        let target = CardTarget {
            host: &project.host,
            project: &project.path,
            worktree: Some(&worktree.path),
            path: &worktree.path,
        };
        let agents = self.agents_section(target, window, cx);
        let card = WorktreeCard::new(project, worktree, self.projects.read(cx), agents);
        self.render_card(project, Some(worktree), card, host, window, cx)
    }
}

/// Paint both segments in the gutter without making the layout engine position each line.
pub(super) fn tree_branch(
    row: AnyElement,
    height: Pixels,
    is_last: bool,
    color: Hsla,
) -> impl IntoElement {
    let branch_y = branch_y(height);
    let guide = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let stem_height = if is_last {
                branch_y + TREE_LINE_WIDTH
            } else {
                bounds.size.height
            };
            window.paint_quad(fill(
                Bounds::new(bounds.origin, size(TREE_LINE_WIDTH, stem_height)),
                color,
            ));
            window.paint_quad(fill(
                Bounds::new(
                    bounds.origin + point(px(0.), branch_y),
                    size(bounds.size.width, TREE_LINE_WIDTH),
                ),
                color,
            ));
        },
    )
    .absolute()
    .top_0()
    .bottom_0()
    .left(TREE_LINE_X)
    .w(TREE_INDENT - TREE_LINE_X - TREE_BRANCH_GAP);
    div().relative().pl(TREE_INDENT).child(row).child(guide)
}

/// Where a row's branch meets it: the middle of its title line, which for a card is the
/// middle of the title-only card height (a meta line sits below without moving it much).
pub(super) fn branch_y(row_height: Pixels) -> Pixels {
    ROW_GAP + row_height.min(CARD_HEIGHT) / 2.
}

/// Placeholder card while `git worktree add` runs.
fn render_creating(cx: &App) -> impl IntoElement {
    h_flex()
        .h(CREATING_HEIGHT)
        .flex_none()
        .mt(ROW_GAP)
        .pl_2()
        .gap_2()
        .text_size(META_TEXT)
        .text_color(cx.theme().muted_foreground)
        .child(Spinner::new().icon(IconName::LoaderCircle).xsmall())
        .child("Creating worktree…")
}
