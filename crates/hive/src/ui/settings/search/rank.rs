//! How the settings search ranks what it finds: every result knows where it leads, and the
//! results come grouped by that place, the most direct answers first.

use std::path::PathBuf;

use gpui_kit::SharedString;
use hive_core::host::Host;

use super::{Entry, Query};
use crate::ui::settings::page::Page;
use crate::ui::settings::section::Item;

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
    pub(super) fn group(&self) -> Option<Page> {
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
        // The page's name finds its settings too: "files font" is the Files font size.
        let place = destination.group().map_or("Projects", Page::label);
        let entry = keywords.iter().fold(
            Entry::default().title(&title).text(&detail).text(place),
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

/// How directly a result answers the query: a shortcut by its exact keys, a page by its
/// name, a setting by its name, or something found by its description.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Tier {
    /// The query spells the shortcut's keys exactly: `cmd-s` is Save file before the ⌘⇧
    /// shortcuts it is also the start of.
    Keys,
    PageName,
    Name,
    Description,
}

/// The findables `query` matches, grouped by where they lead. Groups come by their best
/// result's tier, then in the order of the navigation with projects last; within a group,
/// by tier, then in their own order.
pub(super) fn find<'a>(query: &Query, findables: &'a [Findable]) -> Vec<&'a Findable> {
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
            let tier = if findable.entry.is_keystroke(query) {
                Tier::Keys
            } else {
                match (findable.entry.matches_title(query), findable.is_page) {
                    (true, true) => Tier::PageName,
                    (true, false) => Tier::Name,
                    (false, _) => Tier::Description,
                }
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

#[cfg(test)]
mod tests {
    use super::{Destination, Findable, find};
    use crate::ui::settings::page::Page;
    use crate::ui::settings::search::{Entry, Query};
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
    fn exact_keys_come_before_keys_they_only_start() {
        let shortcut = |label: &'static str, shown: &str, keys: &str| {
            Findable::shortcut(
                label,
                "Workspace",
                None,
                Entry::default().title(label).keys(shown, keys),
            )
        };
        let findables = vec![
            shortcut("Command palette", "⌘⇧P", "cmd-shift-p"),
            shortcut("Reopen closed file", "⌘⇧T", "cmd-shift-t"),
            shortcut("Save file", "⌘S", "cmd-s"),
        ];
        let first = find(&query("cmd-s"), &findables)
            .first()
            .map(|hit| hit.title.to_string());
        assert_eq!(first.as_deref(), Some("Save file"));
    }

    #[test]
    fn a_page_name_narrows_its_settings() {
        let findables = vec![
            Findable::new(
                "Font size",
                "Text size in every terminal tab",
                &[],
                Destination::Page(Page::Terminal),
            ),
            Findable::new(
                "Font size",
                "Scales with the UI font",
                &[],
                Destination::Page(Page::Files),
            ),
        ];
        let hits = find(&query("files font"), &findables);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].destination, Destination::Page(Page::Files));
    }
}
