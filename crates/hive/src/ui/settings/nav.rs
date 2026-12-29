//! The settings navigation: the fixed pages by section, then one item per project.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

use super::{Page, SettingsWindow, TITLE_BAR_HEIGHT, View};
use crate::app::AppState;
use crate::ui::hover::{Hover, SmoothHoverBg as _, mix_colors};
use crate::ui::project_badge;
use crate::ui::text_field::TextField;
use gpui_kit::base::motion::{Transition, transition};
use std::time::Duration;

const NAV_WIDTH: Pixels = px(232.);
const NAV_BADGE: Pixels = px(14.);
const NAV_SELECTION_DURATION: Duration = Duration::from_millis(160);

impl SettingsWindow {
    pub(super) fn render_nav(&self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut sections: Vec<Div> = Page::SECTIONS
            .iter()
            .map(|(title, pages)| {
                nav_section(title, cx).children(
                    pages
                        .iter()
                        .map(|page| self.render_nav_item(*page, window, cx)),
                )
            })
            .collect();
        let projects = self.render_nav_projects(window, cx);
        if !projects.is_empty() {
            sections.push(nav_section("Projects", cx).children(projects));
        }
        let theme = cx.theme();
        v_flex()
            .id("settings-navigation")
            .w(NAV_WIDTH)
            .h_full()
            .flex_none()
            .bg(theme.sidebar)
            // The window's traffic lights and the draggable title bar sit over this strip.
            .child(div().h(TITLE_BAR_HEIGHT).flex_none())
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .pb_2()
                    .child(self.render_search(cx)),
            )
            .child(
                v_flex()
                    .id("settings-navigation-list")
                    .tab_group()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pt_1()
                    .pb_3()
                    .gap_4()
                    .children(sections),
            )
    }

    fn render_search(&self, cx: &App) -> TextField {
        TextField::input(
            Input::new(&self.search)
                .small()
                .prefix(
                    Icon::new(Lucide::Search)
                        .small()
                        .text_color(cx.theme().muted_foreground),
                )
                .cleanable(true)
                .aria_label("Search settings"),
            &self.search,
            cx,
        )
    }

    fn render_nav_item(
        &self,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = ("settings-nav-page", page as usize);
        let hover = Hover::new(id, window, cx);
        let selected = matches!(self.view, View::Page(shown) if shown == page);
        nav_item(id, selected, &hover, window, cx)
            .aria_label(page.label())
            .child(Icon::new(page.icon()).size_4())
            .child(page.label())
            // Enter and Space on the focused item arrive as this click too.
            .on_click(cx.listener(move |this, _, window, cx| this.show_page(page, window, cx)))
    }

    /// One item per project, the Projects section of the navigation.
    fn render_nav_projects(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let shown = self.shown_project(cx);
        let projects = AppState::get(cx).projects.read(cx);
        let items: Vec<_> = projects
            .items
            .iter()
            .enumerate()
            .map(|(ix, project)| {
                let selected = shown
                    .as_ref()
                    .is_some_and(|(host, path)| *host == project.host && *path == project.path);
                let badge = project_badge::render(
                    &project.identity,
                    &project.name,
                    project_badge::color(&project.identity, ix),
                    NAV_BADGE,
                );
                (
                    ix,
                    (project.host.clone(), project.path.clone()),
                    project.name.clone(),
                    badge,
                    selected,
                )
            })
            .collect();
        items
            .into_iter()
            .map(|(ix, path, name, badge, selected)| {
                let id = ("settings-nav-project", ix);
                let hover = Hover::new(id, window, cx);
                nav_item(id, selected, &hover, window, cx)
                    .aria_label(name.clone())
                    .child(badge)
                    .child(div().min_w_0().truncate().child(name))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_project(path.clone(), window, cx)
                    }))
            })
            .collect()
    }
}

/// A titled group of navigation items.
fn nav_section(title: &str, cx: &App) -> Div {
    v_flex().flex_none().gap_0p5().child(
        div()
            .px_2()
            .pb_1()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(cx.theme().muted_foreground)
            .child(title.to_owned()),
    )
}

/// The row every navigation item shares: a selected item keeps its surface, the others are
/// clear until hovered.
fn nav_item(
    id: impl Into<ElementId>,
    selected: bool,
    hover: &Hover,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let selected_t = transition(
        (id.clone(), "selected"),
        if selected { 1.0_f32 } else { 0. },
        Transition::new(NAV_SELECTION_DURATION).ease(ease_in_out),
        window,
        cx,
    );
    let theme = cx.theme();
    let idle = mix_colors(theme.transparent, theme.button_hover, selected_t);
    let hover_fill = mix_colors(theme.button, theme.button_active, selected_t);
    let ink = mix_colors(theme.sidebar_foreground, theme.foreground, selected_t);
    let focus = theme.button_hover;
    h_flex()
        .id(id)
        .role(Role::Button)
        .aria_toggled(if selected {
            Toggled::True
        } else {
            Toggled::False
        })
        .tab_index(0)
        .gap_2()
        .px_2()
        .py_1()
        .rounded(theme.radius_lg)
        .cursor_pointer()
        .text_sm()
        .font_weight(if selected {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        })
        .text_color(crate::ui::theme::readable(
            ink,
            theme.sidebar.blend(hover_fill),
        ))
        .hover_bg(hover, idle, hover_fill)
        .focus_visible(move |style| style.bg(focus).underline())
}
