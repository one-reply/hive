//! Everything Hive persists between runs, in one JSON file (`~/.hive/state.json`).
//! Move to SQLite only when
//! we need queries over history.

use crate::host::Host;
use crate::identity::ProjectIdentity;

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[cfg(feature = "desktop")]
mod access;
pub(crate) mod lenient;
#[cfg(feature = "desktop")]
mod persistence;
#[cfg(feature = "desktop")]
mod retention;
#[cfg(feature = "desktop")]
mod sidebar;
#[cfg(feature = "desktop")]
pub use access::{Access, Lock};
#[cfg(feature = "desktop")]
mod desktop;
#[cfg(feature = "desktop")]
pub use desktop::State;
#[cfg(feature = "desktop")]
pub mod workspace;
#[cfg(feature = "desktop")]
pub use persistence::{LoadedState, Recovery, RecoveryCause, SCHEMA_VERSION, StateError};
#[cfg(feature = "desktop")]
pub use retention::tidy;

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct ProjectRef {
    #[serde(with = "crate::path_encoding::persisted")]
    pub path: PathBuf,
    #[serde(default)]
    pub host: Host,
    #[serde(default)]
    pub worktrees: WorktreeFilter,
    /// Display details; an unreadable badge or color must not cost the project itself.
    #[serde(default, deserialize_with = "lenient::or_default")]
    pub identity: ProjectIdentity,
    /// Manual sidebar choice; automatic uses the saved workspace at launch.
    #[serde(default, deserialize_with = "lenient::or_default")]
    pub expansion: ProjectExpansion,
    /// Setup command last used for a new worktree of this project, offered again next time.
    #[serde(default)]
    pub setup: String,
}

/// A user's explicit choice takes precedence over automatic startup visibility.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectExpansion {
    /// Keep the project expanded across launches.
    Expanded,
    /// Keep the project collapsed across launches, even when it has open tabs.
    Collapsed,
    /// Derive the initial visibility from the saved selection and open tabs.
    #[default]
    #[serde(other)]
    Automatic,
}

impl ProjectRef {
    /// A project with default view settings.
    pub fn new(path: PathBuf, host: Host) -> Self {
        Self {
            path,
            host,
            worktrees: WorktreeFilter::default(),
            identity: ProjectIdentity::default(),
            expansion: ProjectExpansion::default(),
            setup: String::new(),
        }
    }

    /// Same folder on the same host, whatever the view settings.
    pub fn is_same_folder(&self, other: &ProjectRef) -> bool {
        self.path == other.path && self.host == other.host
    }

    /// Whether scanning these references would produce the same project metadata.
    pub fn has_same_scan_settings(&self, other: &Self) -> bool {
        self.is_same_folder(other)
            && self.worktrees == other.worktrees
            && self.identity == other.identity
    }
}

/// Which of a project's worktrees the sidebar lists.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum WorktreeFilter {
    /// Also worktrees created by other tools (Claude Code, Codex, plain `git worktree add`).
    All,
    /// The primary worktree and the ones Hive created; also what an unknown value means.
    #[default]
    #[serde(other)]
    Hive,
}

impl WorktreeFilter {
    /// The other filter: what "Show/Hide other worktrees" switches to.
    pub fn toggled(self) -> Self {
        match self {
            WorktreeFilter::Hive => WorktreeFilter::All,
            WorktreeFilter::All => WorktreeFilter::Hive,
        }
    }
}

/// Variable that moves a debug build's data folder, so smoke tests stay out of `~/.hive`.
const DEV_DATA_DIR: &str = "HIVE_DEV_DATA_DIR";

/// Why `HIVE_DEV_DATA_DIR` cannot name the data folder. Whoever set it asked for a folder other
/// than `~/.hive`, so an unusable value stops the application instead of being ignored.
#[derive(Clone, Debug, thiserror::Error, PartialEq, Eq)]
pub enum DataFolderError {
    /// The variable is set to nothing.
    #[error("HIVE_DEV_DATA_DIR is set but empty; give it an absolute path or unset it")]
    Empty,
    /// The variable holds a path relative to wherever the process happens to start.
    #[error("HIVE_DEV_DATA_DIR must be an absolute path, got {0:?}")]
    Relative(PathBuf),
}

/// The folder a debug build was told to keep its data in instead of `~/.hive`; `None` when it
/// was not told, and always for a release build, which ignores the variable.
pub fn dev_data_dir() -> Result<Option<PathBuf>, DataFolderError> {
    if cfg!(debug_assertions) {
        dev_data_dir_from(std::env::var_os(DEV_DATA_DIR))
    } else {
        Ok(None)
    }
}

fn dev_data_dir_from(
    value: Option<std::ffi::OsString>,
) -> Result<Option<PathBuf>, DataFolderError> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_empty() {
        return Err(DataFolderError::Empty);
    }
    let path = PathBuf::from(value);
    if path.is_absolute() {
        Ok(Some(path))
    } else {
        Err(DataFolderError::Relative(path))
    }
}

/// Application data directory. Debug builds can isolate smoke tests from the running app.
pub fn hive_dir() -> PathBuf {
    data_dir(dev_data_dir(), home_dir())
}

fn data_dir(dev: Result<Option<PathBuf>, DataFolderError>, home: Option<PathBuf>) -> PathBuf {
    match (dev, home) {
        (Ok(Some(path)), _) => path,
        (Ok(None), Some(home)) => home.join(".hive"),
        (Ok(None), None) => {
            // Never a relative `.hive` in whatever the current directory happens to be.
            let fallback = std::env::temp_dir().join("hive");
            tracing::error!(path = ?fallback, "no home directory; using a temporary data folder");
            fallback
        }
        (Err(error), _) => {
            // The application refuses to start on this error. A caller that did not ask first
            // still must not reach the folder the variable was set to stay out of.
            let fallback = std::env::temp_dir().join("hive-dev");
            tracing::error!(%error, path = ?fallback, "using a temporary data folder");
            fallback
        }
    }
}

/// The user's home directory: `$HOME`, else the account database. Independent of
/// `HIVE_DEV_DATA_DIR`, so CLI credentials under `~/.claude` and `~/.codex` are found
/// even when Hive's own data is redirected.
pub fn home_dir() -> Option<PathBuf> {
    std::env::home_dir().filter(|home| home.is_absolute())
}

#[cfg(all(test, feature = "desktop"))]
mod tests {
    use super::*;
    use crate::identity;
    use std::path::Path;

    #[test]
    fn forwards_survive_old_or_damaged_records_until_the_last_project_on_that_host_is_removed() {
        let mut state = State::default();
        let old: workspace::Workspace = serde_json::from_str("{}").unwrap();
        assert!(old.forwarded_ports.is_empty());
        state.workspace = serde_json::from_str(
            r#"{"forwarded_ports":[
            {"target":"dev","remote":3000,"local":4567,"future":true},
            {"target":"broken","remote":0,"local":1},
            {"target":"other","remote":8000,"local":8000}
        ]}"#,
        )
        .unwrap();
        let host = Host::Ssh {
            target: "dev".into(),
        };
        for path in ["/one", "/two"] {
            state.add_project(ProjectRef::new(path.into(), host.clone()));
        }
        assert!(state.remove_project(&host, Path::new("/one")));
        assert_eq!(state.workspace.forwarded_ports.len(), 2);
        assert!(state.remove_project(&host, Path::new("/two")));
        assert_eq!(state.workspace.forwarded_ports.len(), 1);
        assert_eq!(state.workspace.forwarded_ports[0].target, "other");
    }

    #[test]
    fn equal_paths_on_three_hosts_keep_independent_state_and_layouts() {
        use super::workspace::{ProjectWorkspace, Selection};
        let hosts = [
            Host::Local,
            Host::Ssh {
                target: "home".into(),
            },
            Host::Ssh {
                target: "other".into(),
            },
        ];
        let mut state = State::default();
        for host in &hosts {
            assert!(state.add_project(ProjectRef::new("/project".into(), host.clone())));
            assert!(!state.add_project(ProjectRef::new("/project".into(), host.clone())));
            state.workspace.projects.push(ProjectWorkspace {
                host: host.clone(),
                project: "/project".into(),
                worktree: None,
                focused: 0,
                layout: None,
                unavailable: Vec::new(),
            });
        }
        state.workspace.selection = Some(Selection {
            host: hosts[2].clone(),
            project: "/project".into(),
            worktree: None,
        });
        assert!(state.remove_project(&hosts[1], Path::new("/project")));
        assert_eq!(state.projects.len(), 2);
        assert_eq!(state.workspace.projects.len(), 2);
        assert_eq!(state.workspace.selection.as_ref().unwrap().host, hosts[2]);
        assert!(state.remove_project(&hosts[2], Path::new("/project")));
        assert!(state.workspace.selection.is_none());
        assert_eq!(state.projects[0].host, Host::Local);
    }

    #[test]
    fn old_selection_defaults_to_local_and_byte_paths_roundtrip() {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt};
        let old: workspace::Selection =
            serde_json::from_str(r#"{"project":"/project","future":true}"#).unwrap();
        assert_eq!(old.host, Host::Local);
        let mut state = State::default();
        let path = PathBuf::from(OsString::from_vec(b"/project-\xff".to_vec()));
        let host = Host::Ssh {
            target: "home".into(),
        };
        state.add_project(ProjectRef::new(path.clone(), host.clone()));
        state.workspace.selection = Some(workspace::Selection {
            host,
            project: path.clone(),
            worktree: Some(path),
        });
        let loaded: State = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(loaded.projects, state.projects);
        assert_eq!(loaded.workspace.selection, state.workspace.selection);
    }

    #[test]
    fn release_highlights_are_presented_once_per_installed_version() {
        let mut state = State::default();
        assert!(state.mark_release_seen("0.1.4"));
        assert!(!state.mark_release_seen("0.1.4"));
        assert!(state.mark_release_seen("0.1.5"));
        assert!(!state.mark_release_seen("0.1.5"));
        assert_eq!(state.last_seen_release.as_deref(), Some("0.1.5"));
    }

    #[test]
    fn a_dev_data_folder_is_used_only_when_it_is_an_absolute_path() {
        let from = |value: &str| dev_data_dir_from(Some(value.into()));
        assert_eq!(dev_data_dir_from(None), Ok(None));
        assert_eq!(from("/tmp/hive-dev"), Ok(Some("/tmp/hive-dev".into())));
        assert_eq!(from(""), Err(DataFolderError::Empty));
        // `~` reaches the process unexpanded when the value was quoted.
        for relative in ["relative/dir", "./data", "~/.hive-dev", " /tmp/x", ".."] {
            assert_eq!(
                from(relative),
                Err(DataFolderError::Relative(relative.into())),
                "{relative:?}"
            );
        }
    }

    #[test]
    fn an_unusable_dev_data_folder_never_falls_back_to_the_real_one() {
        let home = PathBuf::from("/Users/someone");
        for error in [
            DataFolderError::Empty,
            DataFolderError::Relative("relative/dir".into()),
        ] {
            let message = error.to_string();
            assert!(message.contains("HIVE_DEV_DATA_DIR"), "{message}");
            for home in [Some(home.clone()), None] {
                let folder = data_dir(Err(error.clone()), home);
                assert!(folder.is_absolute(), "{folder:?}");
                assert!(!folder.starts_with("/Users/someone"), "{folder:?}");
                assert_ne!(
                    folder,
                    std::env::temp_dir().join("hive"),
                    "the no-home folder"
                );
            }
        }
        assert_eq!(data_dir(Ok(None), Some(home.clone())), home.join(".hive"));
        assert_eq!(
            data_dir(Ok(Some("/tmp/hive-dev".into())), Some(home)),
            Path::new("/tmp/hive-dev")
        );
    }

    fn project(path: &str) -> ProjectRef {
        ProjectRef::new(PathBuf::from(path), Host::Local)
    }

    #[test]
    fn new_project_gets_a_color_nobody_shows() {
        let mut state = State::default();
        let mut custom = project("/a");
        custom.identity.set_color(0xf97316);
        assert!(state.add_project(custom));
        state.projects.push(project("/b")); // no color: shows the default for position 1
        assert!(state.add_project(project("/c")));
        let color = state.projects[2].identity.color();
        assert_eq!(color, Some(0x22c55e));
        assert_ne!(color, Some(identity::default_color(1)));
    }

    #[test]
    fn a_project_saved_before_setup_commands_loads_without_one_and_keeps_a_saved_one() {
        let saved = serde_json::json!({"path": "/a", "host": {"kind": "local"}});
        let mut loaded: ProjectRef = serde_json::from_value(saved).unwrap();
        assert_eq!(loaded, project("/a"));
        loaded.setup = "npm ci".into();
        let again: ProjectRef =
            serde_json::from_value(serde_json::to_value(&loaded).unwrap()).unwrap();
        assert_eq!(again.setup, "npm ci");
    }

    #[test]
    fn a_project_saved_with_install_on_save_loads_and_drops_the_removed_field() {
        let saved =
            serde_json::json!({"path": "/a", "host": {"kind": "local"}, "install_on_save": true});
        let loaded: ProjectRef = serde_json::from_value(saved).unwrap();
        assert_eq!(loaded, project("/a"));
        let written = serde_json::to_value(&loaded).unwrap();
        assert!(written.get("install_on_save").is_none());
    }

    #[test]
    fn same_folder_is_not_added_twice() {
        let mut state = State::default();
        assert!(state.add_project(project("/a")));
        assert!(!state.add_project(project("/a")));
        assert_eq!(state.projects.len(), 1);
    }

    #[test]
    fn moves_projects_in_both_directions_and_to_the_end() {
        let mut state = State {
            projects: vec![project("/a"), project("/b"), project("/c"), project("/d")],
            ..State::default()
        };
        for (source, before, expected) in [
            ("/d", Some("/a"), ["/d", "/a", "/b", "/c"]),
            ("/a", Some("/c"), ["/d", "/b", "/a", "/c"]),
            ("/d", None, ["/b", "/a", "/c", "/d"]),
        ] {
            assert!(state.move_project(&project(source), before.map(project).as_ref()));
            assert_eq!(
                state
                    .projects
                    .iter()
                    .map(|p| p.path.as_path())
                    .collect::<Vec<_>>(),
                expected.map(std::path::Path::new)
            );
        }
    }

    #[test]
    fn moving_projects_preserves_identity_filter_host_and_serialized_order() {
        let local = project("/a");
        let mut remote = ProjectRef::new(
            "/a".into(),
            Host::Ssh {
                target: "server".into(),
            },
        );
        remote.identity.set_name("Remote");
        remote.identity.set_color(0x123456);
        remote.identity.set_emoji("🐝");
        remote.worktrees = WorktreeFilter::All;
        let mut state = State {
            projects: vec![local.clone(), remote.clone(), project("/c")],
            ..State::default()
        };
        let colors: Vec<_> = state
            .projects
            .iter()
            .enumerate()
            .map(|(ix, p)| p.identity.color_or_default(ix))
            .collect();
        assert!(state.move_project(&remote, Some(&local)));
        assert_eq!(state.projects[0], remote);
        assert_eq!(state.projects[1].host, Host::Local);
        assert_eq!(state.projects[0].identity.color_or_default(0), colors[1]);
        assert_eq!(state.projects[1].identity.color_or_default(1), colors[0]);
        assert_eq!(state.projects[2].identity.color_or_default(2), colors[2]);
        let restored: State =
            serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
        assert_eq!(restored.projects, state.projects);
    }

    #[test]
    fn missing_projects_and_unchanged_drops_do_not_mutate_state() {
        let mut state = State {
            projects: vec![project("/a"), project("/b")],
            ..State::default()
        };
        let original = state.projects.clone();
        for (source, before) in [
            ("/a", Some("/a")),
            ("/a", Some("/b")),
            ("/b", None),
            ("/missing", Some("/a")),
            ("/a", Some("/missing")),
        ] {
            assert!(!state.move_project(&project(source), before.map(project).as_ref()));
            assert_eq!(state.projects, original);
        }
        assert!(!State::default().move_project(&project("/a"), None));
    }
}
