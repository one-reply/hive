//! The fixed pages of the settings window: where the navigation lists them, and what each
//! is called.

use gpui_kit::assets::IconName as Lucide;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Page {
    Appearance,
    Shortcuts,
    Terminal,
    Ai,
    Git,
    Pipelines,
    Files,
    Updates,
}

impl Page {
    /// The navigation: section titles and their pages, in order.
    pub(super) const SECTIONS: [(&'static str, &'static [Page]); 2] = [
        (
            "Application",
            &[Page::Appearance, Page::Shortcuts, Page::Updates],
        ),
        (
            "Workspace",
            &[
                Page::Terminal,
                Page::Ai,
                Page::Git,
                Page::Pipelines,
                Page::Files,
            ],
        ),
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Page::Appearance => "Appearance",
            Page::Shortcuts => "Shortcuts",
            Page::Terminal => "Terminal",
            Page::Ai => "AI",
            Page::Git => "Git",
            Page::Pipelines => "Pipelines",
            Page::Files => "Files",
            Page::Updates => "Updates",
        }
    }

    pub(super) fn description(self) -> &'static str {
        match self {
            Page::Appearance => "Theme, fonts and scrollbars of every Hive window.",
            Page::Shortcuts => {
                "Keyboard shortcuts of the main window. Click Edit and press new keys."
            }
            Page::Terminal => "Terminal appearance and the default CLI agent.",
            Page::Git => "Hosting accounts and commit generation.",
            Page::Pipelines => {
                "Dictation of tasks, and reusable prompts for the stages of your templates."
            }
            Page::Files => "File appearance and navigation for every local worktree.",
            Page::Updates => "Your version of Hive and software updates.",
            Page::Ai => {
                "Connect LLM providers. Keys are verified online and stored in macOS Keychain."
            }
        }
    }

    pub(super) fn icon(self) -> Lucide {
        match self {
            Page::Appearance => Lucide::Palette,
            Page::Shortcuts => Lucide::Keyboard,
            Page::Terminal => Lucide::SquareTerminal,
            Page::Ai => Lucide::Sparkles,
            Page::Git => Lucide::GitBranch,
            Page::Pipelines => Lucide::Workflow,
            Page::Files => Lucide::Folder,
            Page::Updates => Lucide::Download,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Page;

    /// Every page; the match below stops compiling when a page is added, so this list and
    /// the navigation get updated together.
    fn every_page() -> [Page; 8] {
        let _exhaustive = |page: Page| match page {
            Page::Appearance
            | Page::Shortcuts
            | Page::Terminal
            | Page::Ai
            | Page::Git
            | Page::Pipelines
            | Page::Files
            | Page::Updates => (),
        };
        [
            Page::Appearance,
            Page::Shortcuts,
            Page::Terminal,
            Page::Ai,
            Page::Git,
            Page::Pipelines,
            Page::Files,
            Page::Updates,
        ]
    }

    #[test]
    fn navigation_lists_every_page_exactly_once() {
        let listed: Vec<Page> = Page::SECTIONS
            .iter()
            .flat_map(|(_, pages)| pages.iter().copied())
            .collect();
        for page in every_page() {
            let times = listed.iter().filter(|listed| **listed == page).count();
            assert_eq!(times, 1, "{page:?} is listed {times} times");
        }
        assert_eq!(listed.len(), every_page().len());
    }
}
