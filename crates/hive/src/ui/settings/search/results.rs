//! What the settings search can find, gathered from every page, and the results that stand
//! in for the page while the search field holds a query.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::*;

use super::Query;
use super::rank::{Destination, Findable, find};
use crate::app::AppState;
use crate::ui::hover::{Hover, SmoothHoverBg as _};
use crate::ui::settings::page::Page;
use crate::ui::settings::section::{Section, label, page_header};
use crate::ui::settings::{SettingsWindow, Target};

const HIT_HOVER_OPACITY: f32 = 0.05;

/// Every findable setting, shortcut and project, page by page.
fn findables(cx: &App) -> Vec<Findable> {
    let pages = Page::SECTIONS
        .iter()
        .flat_map(|(_, pages)| pages.iter().copied());
    let mut all = Vec::new();
    for page in pages {
        all.push(Findable::page(page));
        all.extend(match page {
            Page::Shortcuts => crate::ui::settings::shortcuts::findables(cx),
            page => static_findables(page),
        });
    }
    let projects = AppState::get(cx).projects.read(cx);
    all.extend(projects.items.iter().map(|project| {
        Findable::new(
            project.name.clone(),
            project.path.display().to_string(),
            &["project"],
            Destination::Project(project.host.clone(), project.path.clone()),
        )
    }));
    all
}

/// The settings of `page` that do not depend on the app's state.
fn static_findables(page: Page) -> Vec<Findable> {
    match page {
        Page::Appearance => crate::ui::settings::appearance::findables(),
        Page::Shortcuts => Vec::new(),
        Page::Updates => crate::ui::settings::updates::findables(),
        Page::Agents => crate::ui::settings::agents::findables(),
        Page::Terminal => crate::ui::settings::terminal::findables(),
        Page::Editor => crate::ui::settings::editor::findables(),
        Page::Files => crate::ui::settings::files::findables(),
        Page::Git => crate::ui::settings::git::findables(),
        Page::Pipelines => crate::ui::settings::pipelines::findables(),
        Page::Dictation => crate::ui::settings::dictation::findables(),
        Page::Ai => crate::ui::settings::ai::findables(),
    }
}

impl SettingsWindow {
    /// What the search field holds, when it holds a query.
    pub(in crate::ui::settings) fn query(&self, cx: &App) -> Option<Query> {
        Query::parse(&self.search.read(cx).value(), cx.platform_info().os)
    }

    pub(in crate::ui::settings) fn clear_search(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.search.read(cx).value().is_empty() {
            self.search
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    /// Enter in the search field opens the first result, as the results list it.
    pub(in crate::ui::settings) fn open_first_hit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(query) = self.query(cx) else {
            return;
        };
        let findables = findables(cx);
        let first = find(&query, &findables)
            .first()
            .map(|hit| hit.destination.clone());
        if let Some(destination) = first {
            self.open_hit(destination, window, cx);
        }
    }

    fn open_hit(&mut self, destination: Destination, window: &mut Window, cx: &mut Context<Self>) {
        match destination {
            Destination::Page(page) => self.show(Target::Page(page), window, cx),
            Destination::Project(host, path) => self.show(Target::Project(host, path), window, cx),
            Destination::Shortcut(label) => {
                self.show(Target::Page(Page::Shortcuts), window, cx);
                self.shortcuts
                    .update(cx, |page, cx| page.set_filter(label, window, cx));
            }
        }
    }

    /// The results of `query`, grouped by page, in place of the page.
    pub(in crate::ui::settings) fn render_results(
        &self,
        query: &Query,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let text = self.search.read(cx).value();
        let findables = findables(cx);
        let hits = find(query, &findables);
        let count = match hits.len() {
            0 => format!("Nothing matches “{}”.", text.trim()),
            1 => format!("1 result for “{}”.", text.trim()),
            count => format!("{count} results for “{}”.", text.trim()),
        };
        let mut groups: Vec<(Option<Page>, Vec<Stateful<Div>>)> = Vec::new();
        for (ix, hit) in hits.iter().enumerate() {
            let row = self.render_hit(ix, hit, window, cx);
            match groups.last_mut() {
                Some((group, rows)) if *group == hit.destination.group() => rows.push(row),
                _ => groups.push((hit.destination.group(), vec![row])),
            }
        }
        v_flex()
            .gap_6()
            .child(page_header("Search", count, None, cx))
            .children(groups.into_iter().map(|(group, rows)| {
                Section::titled(group.map_or("Projects", Page::label)).rows(rows)
            }))
    }

    fn render_hit(
        &self,
        ix: usize,
        hit: &Findable,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = ("settings-search-hit", ix);
        let hover = Hover::new(id, window, cx);
        let theme = cx.theme();
        let (fg, muted, border) = (theme.foreground, theme.muted_foreground, theme.border);
        let keys = hit.keys.clone().map(|keys| {
            div()
                .flex_none()
                .px_1p5()
                .rounded_md()
                .border_1()
                .border_color(border)
                .text_xs()
                .text_color(muted)
                .child(keys)
        });
        let destination = hit.destination.clone();
        h_flex()
            .id(id)
            .role(Role::Button)
            .aria_label(hit.title.clone())
            .tab_index(0)
            .gap_3()
            .items_center()
            .px_4()
            .py_3()
            .rounded_lg()
            .cursor_pointer()
            .hover_bg(&hover, theme.transparent, fg.opacity(HIT_HOVER_OPACITY))
            .child(label(hit.title.clone(), hit.detail.clone(), cx).flex_1())
            .children(keys)
            .child(
                Icon::new(Lucide::ChevronRight)
                    .size_4()
                    .flex_none()
                    .text_color(muted),
            )
            // Enter and Space on the focused result arrive as this click too.
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_hit(destination.clone(), window, cx)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::static_findables;
    use crate::ui::settings::page::Page;
    use crate::ui::settings::search::Destination;

    #[test]
    fn every_page_has_findable_settings_with_distinct_names() {
        for (_, pages) in Page::SECTIONS {
            for page in pages
                .iter()
                .copied()
                .filter(|page| *page != Page::Shortcuts)
            {
                let findables = static_findables(page);
                assert!(!findables.is_empty(), "{page:?} has nothing to find");
                for (ix, findable) in findables.iter().enumerate() {
                    assert!(!findable.title.is_empty(), "{page:?}");
                    assert!(
                        !findables[..ix]
                            .iter()
                            .any(|other| other.title == findable.title),
                        "{page:?}: {} twice",
                        findable.title
                    );
                    assert_eq!(findable.destination, Destination::Page(page));
                }
            }
        }
    }
}
