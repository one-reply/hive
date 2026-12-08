//! Where `hive agent start` opens its agent: beside the caller, in a tab of another worktree of
//! the caller's project, or in a worktree created for it first.
use super::*;
use crate::app::AppState;
use hive_core::agent::api::Checkout;
use hive_core::projects::Project;

/// How far a kept `start` has come.
pub(in crate::state::agents) enum Stage {
    /// Its worktree is being created on `host`; the pane opens once it exists.
    Creating { host: Host },
    /// The workspace was asked to open its pane.
    Opening,
    /// The workspace opened its pane.
    Opened(WeakEntity<TerminalSession>),
}

/// A `start`'s checkout, decided before anything is created or opened.
#[derive(Debug, PartialEq)]
pub(super) enum Placement {
    /// Open the agent in `worktree`, beside the caller or, with `tab`, in a new tab.
    Open { worktree: PathBuf, tab: bool },
    /// Create a worktree of `project` named after the agent, then open it there.
    Create {
        project: PathBuf,
        base: Option<String>,
    },
}

/// The rules for a `start`'s checkout, given the caller's project as Hive lists it.
pub(super) fn placement(
    project: Option<&Project>,
    caller_worktree: &Path,
    name: &str,
    tab: bool,
    checkout: &Checkout,
) -> Result<Placement, ApiError> {
    let listed = || {
        project.ok_or_else(|| {
            ApiError::new(
                ErrorCode::UnknownWorktree,
                "Your pane is not in a worktree of a project open in Hive",
            )
        })
    };
    match checkout {
        Checkout::Current => Ok(Placement::Open {
            worktree: caller_worktree.to_owned(),
            tab,
        }),
        Checkout::Existing { worktree } => {
            let project = listed()?;
            let found = project.find_worktree(worktree).ok_or_else(|| {
                ApiError::new(
                    ErrorCode::UnknownWorktree,
                    format!(
                        "{} has no worktree {worktree:?}; name one by path, folder or branch",
                        project.name
                    ),
                )
            })?;
            // A tab belongs to the worktree its panes work in, so another worktree gets a tab.
            Ok(Placement::Open {
                tab: tab || found.path != caller_worktree,
                worktree: found.path.clone(),
            })
        }
        Checkout::New { base } => {
            let project = listed()?;
            if project.worktrees.is_empty() {
                return Err(ApiError::new(
                    ErrorCode::Unsupported,
                    format!(
                        "{} is not a Git repository, so it has no worktrees",
                        project.name
                    ),
                ));
            }
            if project.find_worktree(name).is_some() {
                return Err(ApiError::new(
                    ErrorCode::NameTaken,
                    format!(
                        "{} already has a worktree called {name}; start the agent there with --worktree {name}",
                        project.name
                    ),
                ));
            }
            Ok(Placement::Create {
                project: project.path.clone(),
                base: base.clone(),
            })
        }
    }
}

impl Agents {
    /// The project the caller's worktree belongs to; `None` in tests without an app.
    pub(super) fn caller_project<'a>(
        &self,
        host: &Host,
        worktree: &Path,
        cx: &'a App,
    ) -> Option<&'a Project> {
        cx.try_global::<AppState>()?
            .projects
            .read(cx)
            .owner(host, worktree)
    }

    /// Creates the worktree of a kept `start`; [`Agents::worktree_ready`] opens its pane.
    pub(super) fn create_worktree(
        &self,
        host: Host,
        project: &Path,
        name: &str,
        kind: AgentKind,
        base: Option<String>,
        cx: &mut Context<Self>,
    ) -> Result<(), ApiError> {
        let projects = cx
            .try_global::<AppState>()
            .map(|app| app.projects.clone())
            .ok_or_else(|| ApiError::new(ErrorCode::Unavailable, "Hive is not ready"))?;
        let created = projects.update(cx, |projects, cx| {
            projects.create_worktree(
                &host,
                project,
                name.to_owned(),
                base.unwrap_or_default(),
                Some(Launch::New(kind)),
                cx,
            )
        });
        let name = name.to_owned();
        // The result is answered inside; only a quitting app drops it.
        cx.spawn(async move |agents, cx| {
            let created = created.await;
            agents
                .update(cx, |agents, cx| agents.worktree_ready(&name, created, cx))
                .ok();
        })
        .detach();
        Ok(())
    }

    /// The worktree of `hive agent start <name> --new-worktree` exists, or could not be made.
    fn worktree_ready(
        &mut self,
        name: &str,
        created: Result<PathBuf, String>,
        cx: &mut Context<Self>,
    ) {
        let index = self
            .starts
            .iter()
            .position(|start| start.name == name && matches!(start.stage, Stage::Creating { .. }));
        let Some(index) = index else {
            // The caller gave up first; its answer told it how to start the agent there.
            match created {
                Ok(path) => tracing::info!(?path, name, "worktree created after its start ended"),
                Err(error) => tracing::warn!(%error, name, "worktree for an ended start failed"),
            }
            return;
        };
        let worktree = match created {
            Ok(worktree) => worktree,
            Err(error) => {
                let start = self.starts.remove(index);
                start.reply.reply(Outcome::Error(ApiError::new(
                    ErrorCode::WorktreeFailed,
                    error,
                )));
                return;
            }
        };
        let start = &mut self.starts[index];
        let Stage::Creating { host } = std::mem::replace(&mut start.stage, Stage::Opening) else {
            return;
        };
        cx.emit(AgentsEvent::Spawn(SpawnRequest {
            caller: start.parent,
            host,
            worktree,
            program: Program::Agent(start.kind),
            name: name.to_owned(),
            tab: true,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::{Checkout, ErrorCode, Placement, placement};
    use hive_core::host::Host;
    use hive_core::identity::ProjectIdentity;
    use hive_core::projects::{Head, Project, Worktree};
    use hive_core::state::WorktreeFilter;
    use std::path::{Path, PathBuf};

    fn project() -> Project {
        let worktree = |path: &str, branch: &str| Worktree {
            path: path.into(),
            head: Head::Branch(branch.into()),
        };
        Project {
            name: "app".into(),
            path: "/app".into(),
            host: Host::Local,
            filter: WorktreeFilter::Hive,
            identity: ProjectIdentity::default(),
            worktrees: vec![
                worktree("/app", "main"),
                worktree("/app-worktrees/fix", "fix"),
            ],
        }
    }

    #[test]
    fn a_helper_in_another_worktree_needs_a_listed_project_and_opens_as_a_tab() {
        let project = project();
        let caller = Path::new("/app");
        let place = |project: Option<&Project>, checkout: Checkout| {
            placement(project, caller, "helper", false, &checkout)
        };
        assert_eq!(
            place(None, Checkout::Current).unwrap(),
            Placement::Open {
                worktree: caller.into(),
                tab: false
            }
        );
        let existing = |worktree: &str| Checkout::Existing {
            worktree: worktree.into(),
        };
        assert_eq!(
            place(Some(&project), existing("fix")).unwrap(),
            Placement::Open {
                worktree: PathBuf::from("/app-worktrees/fix"),
                tab: true
            }
        );
        // The caller's own worktree, named: a pane beside it, as without the flag.
        assert_eq!(
            place(Some(&project), existing("main")).unwrap(),
            Placement::Open {
                worktree: caller.into(),
                tab: false
            }
        );
        let code = |project: Option<&Project>, checkout| place(project, checkout).unwrap_err().code;
        assert_eq!(
            code(Some(&project), existing("gone")),
            ErrorCode::UnknownWorktree
        );
        assert_eq!(code(None, existing("fix")), ErrorCode::UnknownWorktree);
        assert_eq!(
            code(None, Checkout::New { base: None }),
            ErrorCode::UnknownWorktree
        );
    }

    #[test]
    fn a_new_worktree_needs_a_repository_and_a_free_name() {
        let project = project();
        let new = Checkout::New {
            base: Some("origin/main".into()),
        };
        assert_eq!(
            placement(Some(&project), Path::new("/app"), "helper", false, &new).unwrap(),
            Placement::Create {
                project: "/app".into(),
                base: Some("origin/main".into())
            }
        );
        let taken = placement(Some(&project), Path::new("/app"), "fix", false, &new);
        assert_eq!(taken.unwrap_err().code, ErrorCode::NameTaken);
        let mut folder = project;
        folder.worktrees.clear();
        let plain = placement(Some(&folder), Path::new("/app"), "helper", false, &new);
        assert_eq!(plain.unwrap_err().code, ErrorCode::Unsupported);
    }
}
