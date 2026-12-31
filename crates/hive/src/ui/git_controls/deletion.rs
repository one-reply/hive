//! Local and remote branch deletion from the branch picker.
use super::{BranchPicker, Confirmation, Risk, confirm_at};
use crate::state::git::Git;
use gpui_kit::component::WindowExt as _;
use gpui_kit::{App, Context, Entity, Window};
use hive_core::git::{branches::Branch, changes::Action};
use hive_core::projects::Target;

impl BranchPicker {
    pub(super) fn confirm_delete(
        &self,
        branch: &Branch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(name) = branch.local_name() {
            confirm_local_delete(
                self.git.clone(),
                self.target.clone(),
                name.to_owned(),
                window,
                cx,
            );
            return;
        }
        let Some(preview) = self.git.update(cx, |git, cx| {
            git.prepare_remote_branch_deletion(&self.target, &branch.reference, cx)
        }) else {
            return;
        };
        cx.spawn_in(window, async move |picker, cx| {
            let Ok(result) = preview.recv().await else {
                return;
            };
            let _ = picker.update_in(cx, |picker, window, cx| {
                if !window.has_active_dialog(cx)
                    || picker.git.read(cx).target.as_ref() != Some(&picker.target)
                {
                    return;
                }
                match result {
                    Ok(deletion) => {
                        let confirmation = Confirmation {
                            title: "Delete Remote Branch",
                            description: format!(
                                "Delete branch {} from remote {}?",
                                deletion.branch(), deletion.remote()
                            ),
                            ok_text: "Delete Remote Branch",
                            risk: Risk::DestructiveAfterRead,
                        };
                        confirm_at(
                            picker.git.clone(),
                            picker.target.clone(),
                            Action::DeleteRemoteBranch(deletion),
                            confirmation,
                            window,
                            cx,
                        );
                    }
                    Err(error) => {
                        tracing::warn!(kind = error.log_kind(), path = ?picker.target.path, "remote branch deletion preview failed");
                        picker.git.update(cx, |git, cx| {
                            git.report_message(&picker.target, error.to_string(), cx)
                        });
                    }
                }
            });
        })
        .detach();
    }
}

/// Checks whether `name` is merged into HEAD, the worktree showing busy meanwhile, then asks
/// accordingly:
/// a plain delete, or a force delete that spells out what is discarded. A failed check
/// falls back to the safe delete, which Git explains itself.
fn confirm_local_delete(
    git: Entity<Git>,
    target: Target,
    name: String,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(check) = git.update(cx, |git, cx| git.check_merged(&target, &name, cx)) else {
        return;
    };
    window
        .spawn(cx, async move |cx| {
            // The sender goes away only with source control itself.
            let Ok(merged) = check.recv().await else {
                return;
            };
            let merged = merged.unwrap_or_else(|error| {
                tracing::warn!(kind = error.log_kind(), branch = %name, "merge check failed");
                true
            });
            let confirmation = if merged {
                Confirmation {
                    title: "Delete Branch",
                    description: format!("The local branch {name} will be deleted."),
                    ok_text: "Delete",
                    risk: Risk::DestructiveAfterRead,
                }
            } else {
                Confirmation {
                    title: "Branch Has Unmerged Commits",
                    description: format!(
                        "{name} has commits that are not merged into the current branch. Force delete discards them; Git keeps them in the reflog for a while."
                    ),
                    ok_text: "Force Delete",
                    risk: Risk::DestructiveAfterRead,
                }
            };
            let action = Action::DeleteBranch {
                name,
                force: !merged,
            };
            cx.update(|window, cx| confirm_at(git, target, action, confirmation, window, cx))
                .ok();
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use super::super::branches;
    use crate::state::{git::Git, projects::Projects, store::Store};
    use crate::ui::destructive::testing::{press, settle, window};
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, Modifiers, TestAppContext, VisualTestContext};
    use hive_core::{git::testing, host::Host};
    use std::{fs, path::PathBuf};

    struct Fixture(PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[gpui::test]
    fn the_remote_trash_button_deletes_only_after_confirmation(cx: &mut TestAppContext) {
        let fixture =
            Fixture(std::env::temp_dir().join(format!("hive-remote-trash-{}", std::process::id())));
        let local = fixture.0.join("local");
        let remote = fixture.0.join("upstream.git");
        testing::init(&local);
        let local = local.canonicalize().unwrap();
        testing::run(
            &local,
            &["init", "--bare", "--template=", remote.to_str().unwrap()],
        );
        testing::run(&local, &["commit", "--allow-empty", "-m", "initial"]);
        testing::run(&local, &["branch", "feature/topic"]);
        testing::run(
            &local,
            &["remote", "add", "upstream", remote.to_str().unwrap()],
        );
        testing::run(&local, &["push", "upstream", "feature/topic"]);

        let cx = window(cx);
        let git = cx.update(|_, cx| {
            let store = cx.new(Store::with_held_recovery);
            store.update(cx, |store, cx| {
                store.add_project(Host::Local, local.clone(), cx)
            });
            let projects = cx.new(|cx| Projects::new(&store, cx));
            projects.update(cx, |projects, cx| {
                projects.select(&Host::Local, &local, Some(&local), cx)
            });
            cx.new(|cx| Git::new(projects, cx))
        });
        settle(cx);
        cx.update(|window, cx| branches(git.clone(), false, window, cx));
        settle(cx);

        let open_confirmation = |cx: &mut VisualTestContext| {
            let trash = cx
                .debug_bounds("delete-Remote-0")
                .expect("remote branch trash button")
                .center();
            cx.simulate_mouse_move(trash, None, Modifiers::default());
            cx.simulate_click(trash, Modifiers::default());
            settle(cx);
        };
        let remote_branches = || {
            testing::run(
                &remote,
                &["for-each-ref", "--format=%(refname)", "refs/heads"],
            )
        };
        open_confirmation(cx);
        press("enter", cx);
        assert_eq!(remote_branches(), "refs/heads/feature/topic");
        press("escape", cx);
        open_confirmation(cx);
        press("tab", cx);
        press("tab", cx);
        press("space", cx);
        settle(cx);
        assert_eq!(remote_branches(), "");
        assert_eq!(testing::run(&local, &["branch", "--show-current"]), "main");
        let listed = git.read_with(cx, |git, _| git.branches.clone());
        assert!(
            listed
                .iter()
                .any(|b| b.local_name() == Some("feature/topic"))
        );
        assert!(listed.iter().all(|b| !b.remote));
        assert!(cx.debug_bounds("delete-Remote-0").is_none());
    }
}
