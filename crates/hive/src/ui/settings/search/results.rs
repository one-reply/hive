//! What the settings search finds: every setting, shortcut and project, ranked and grouped
//! by where it leads, and the results that stand in for the page while searching.

use std::path::PathBuf;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::*;
use hive_core::host::Host;

use super::{Entry, Query};
use crate::app::AppState;
use crate::ui::hover::{Hover, SmoothHoverBg as _};
use crate::ui::settings::page::Page;
use crate::ui::settings::section::{Item, Section, label, page_header};
use crate::ui::settings::{SettingsWindow, Target};

const HIT_HOVER_OPACITY: f32 = 0.05;

/// Where a result leads.
#[derive(Clone, PartialEq, Debug)]
pub(in crate::ui::settings) enum Destination {
    Page(Page),
    /// The Shortcuts page, filtered to the shortcut with this name.
    Shortcut(&'static str),
    Project(Host, PathBuf),
}

impl Destination {
    /// Results are grouped by where they lead, in the order of the navigation.
    fn group(&self) -> Option<Page> {
        match self {
            Destination::Page(page) => Some(*page),
            Destination::Shortcut(_) => Some(Page::Shortcuts),
            Destination::Project(..) => None,
        }
    }
}

/// Something the settings search can find: what its result shows and where it leads.
pub(in crate::ui::settings) struct Findable {
    pub(in crate::ui::settings) title: SharedString,
    pub(in crate::ui::settings) detail: SharedString,
    /// The shortcut's keys, shown beside its result.
    pub(in crate::ui::settings) keys: Option<SharedString>,
    pub(in crate::ui::settings) destination: Destination,
    /// A page itself, rather than something on it: found by its name, it leads the results.
    is_page: bool,
    entry: Entry,
}

impl Findable {
    /// A page itself, by its name and description.
    pub(in crate::ui::settings) fn page(page: Page) -> Self {
        Self {
            is_page: true,
            ..Self::new(
                page.label(),
                page.description(),
                &[],
                Destination::Page(page),
            )
        }
    }

    /// A setting of `page`, by the words of its row.
    pub(in crate::ui::settings) fn setting(page: Page, item: &Item) -> Self {
        Self::new(
            item.title,
            item.description,
            item.keywords,
            Destination::Page(page),
        )
    }

    pub(in crate::ui::settings) fn new(
        title: impl Into<SharedString>,
        detail: impl Into<SharedString>,
        keywords: &[&str],
        destination: Destination,
    ) -> Self {
        let (title, detail): (SharedString, SharedString) = (title.into(), detail.into());
        let entry = keywords.iter().fold(
            Entry::default().title(&title).text(&detail),
            |entry, word| entry.text(word),
        );
        Self {
            title,
            detail,
            keys: None,
            destination,
            is_page: false,
            entry,
        }
    }

    /// A shortcut, found by the words and keys of `entry`.
    pub(in crate::ui::settings) fn shortcut(
        label: &'static str,
        category: &'static str,
        keys: Option<SharedString>,
        entry: Entry,
    ) -> Self {
        Self {
            title: label.into(),
            detail: category.into(),
            keys,
            destination: Destination::Shortcut(label),
            is_page: false,
            entry,
        }
    }
}

/// How directly a result answers the query: a page found by its name, a setting by its
/// name, or something found by its description.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Tier {
    PageName,
    Name,
    Description,
}

/// The findables `query` matches, grouped by where they lead. Groups come by their best
/// result's tier, then in the order of the navigation with projects last; within a group,
/// by tier, then in their own order.
fn find<'a>(query: &Query, findables: &'a [Findable]) -> Vec<&'a Findable> {
    let order: Vec<Page> = Page::SECTIONS
        .iter()
        .flat_map(|(_, pages)| pages.iter().copied())
        .collect();
    let group = |findable: &Findable| {
        findable
            .destination
            .group()
            .and_then(|page| order.iter().position(|listed| *listed == page))
            .unwrap_or(order.len())
    };
    let hits: Vec<(usize, Tier, usize, &Findable)> = findables
        .iter()
        .enumerate()
        .filter(|(_, findable)| findable.entry.matches(query))
        .map(|(ix, findable)| {
            let tier = match (findable.entry.matches_title(query), findable.is_page) {
                (true, true) => Tier::PageName,
                (true, false) => Tier::Name,
                (false, _) => Tier::Description,
            };
            (group(findable), tier, ix, findable)
        })
        .collect();
    let mut best = vec![Tier::Description; order.len() + 1];
    for (group, tier, ..) in &hits {
        best[*group] = best[*group].min(*tier);
    }
    let mut hits = hits;
    hits.sort_by_key(|(group, tier, ix, _)| (best[*group], *group, *tier, *ix));
    hits.into_iter().map(|(.., findable)| findable).collect()
}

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
    use super::{Destination, Findable, find, static_findables};
    use crate::ui::settings::page::Page;
    use crate::ui::settings::search::Query;
    use gpui_kit::OperatingSystem;

    const MAC: OperatingSystem = OperatingSystem::Mac;

    fn query(text: &str) -> Query {
        Query::parse(text, MAC).expect("a query that is not blank")
    }

    #[test]
    fn results_follow_the_navigation_and_put_names_first() {
        let findables = vec![
            Findable::new(
                "Project zeta",
                "Font",
                &[],
                Destination::Project(Default::default(), "/zeta".into()),
            ),
            Findable::new(
                "Option as Meta",
                "Uses the font of the terminal",
                &[],
                Destination::Page(Page::Terminal),
            ),
            Findable::new(
                "Font size",
                "Text size in every terminal tab",
                &[],
                Destination::Page(Page::Terminal),
            ),
            Findable::new(
                "UI font",
                "Menus, panels and dialogs",
                &[],
                Destination::Page(Page::Appearance),
            ),
        ];
        let titles: Vec<_> = find(&query("font"), &findables)
            .iter()
            .map(|hit| hit.title.to_string())
            .collect();
        assert_eq!(
            titles,
            ["UI font", "Font size", "Option as Meta", "Project zeta"]
        );
    }

    #[test]
    fn a_page_found_by_its_name_leads_and_description_matches_trail() {
        let findables = vec![
            Findable::new(
                "Copy lines for agent",
                "Workspace",
                &[],
                Destination::Shortcut("Copy lines for agent"),
            ),
            Findable::new(
                "Software updates",
                "Finish active agent sessions first",
                &[],
                Destination::Page(Page::Updates),
            ),
            Findable::page(Page::Agents),
        ];
        let titles: Vec<_> = find(&query("agent"), &findables)
            .iter()
            .map(|hit| hit.title.to_string())
            .collect();
        assert_eq!(
            titles,
            ["Agents", "Copy lines for agent", "Software updates"]
        );
    }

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
