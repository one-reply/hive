//! Terminals that run on without a pane: saying so at launch, and opening one in a tab.

use std::path::{Path, PathBuf};

use gpui_kit::component::{WindowExt as _, notification::Notification};

use super::*;
use crate::state::local_hosts::{LocalHostsEvent, Orphan};
use crate::ui::settings;

impl Workspace {
    pub(super) fn watch_jobs(window: &mut Window, cx: &mut Context<Self>) -> Option<Subscription> {
        let hosts = AppState::get(cx).local_hosts.clone()?;
        Some(cx.subscribe_in(
            &hosts,
            window,
            |this, _, event: &LocalHostsEvent, window, cx| {
                match event {
                    LocalHostsEvent::Open(orphan) => this.open_job(orphan, window, cx),
                    LocalHostsEvent::Found(count) => window.push_notification(
                        Notification::warning(found_message(*count))
                            .title("Terminals without a tab")
                            .autohide(false)
                            .on_click(|_, _, cx| settings::open_terminal(cx)),
                        cx,
                    ),
                }
            },
        ))
    }

    /// Opens a tab on the job in the project whose folder it works in, or else in the
    /// selected one.
    fn open_job(&mut self, orphan: &Orphan, window: &mut Window, cx: &mut Context<Self>) {
        let owner = orphan
            .directory
            .as_deref()
            .and_then(|directory| self.holding(directory, cx));
        let Some((project, worktree)) = owner.or_else(|| self.selected_local_target(cx)) else {
            window.push_notification(
                Notification::warning("Add a project on this Mac to open the terminal in."),
                cx,
            );
            return;
        };
        self.shown = Some(project.clone());
        self.restore_dock(window, cx);
        self.center(&project, window, cx)
            .open_job(orphan.id.clone(), &worktree, window, cx);
        self.sync_active_worktrees(cx);
        self.save_center(&project, window, cx);
        // The saved layout names the job now, which takes it off the list.
        if let Some(hosts) = AppState::get(cx).local_hosts.clone() {
            hosts.update(cx, |hosts, cx| hosts.refresh(cx));
        }
        cx.notify();
    }

    /// The local project and worktree `directory` is in.
    fn holding(&self, directory: &Path, cx: &App) -> Option<((Host, PathBuf), PathBuf)> {
        directory.ancestors().find_map(|folder| {
            let project = self.project_of(&Host::Local, folder, cx)?;
            Some((project, folder.to_path_buf()))
        })
    }

    fn selected_local_target(&self, cx: &App) -> Option<((Host, PathBuf), PathBuf)> {
        self.selected_target(cx)
            .filter(|((host, _), _)| host.is_local())
    }
}

fn found_message(count: usize) -> String {
    let running = if count == 1 {
        "1 terminal is still running".to_owned()
    } else {
        format!("{count} terminals are still running")
    };
    let them = if count == 1 { "it" } else { "them" };
    format!("{running} with no tab. Open or stop {them} in Settings → Terminal.")
}

#[cfg(test)]
mod tests {
    use super::found_message;

    #[test]
    fn the_notice_counts_the_terminals() {
        assert!(found_message(1).starts_with("1 terminal is still"));
        assert!(found_message(2).starts_with("2 terminals are still"));
    }
}
