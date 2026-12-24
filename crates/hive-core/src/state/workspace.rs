//! Workspace snapshots contain paths and layout only, never running processes or terminal output.

use crate::{git::diff::DiffSource, host::Host};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

mod restore;
mod review_tabs;
mod titles;
mod window;

pub use titles::{TITLE_MAX_CHARS, clean_title};
pub use window::{Rect, Screen, WindowFrame};

/// Project and worktree selected in the sidebar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selection {
    /// Host owning the selected project; absent in older snapshots means Local.
    #[serde(default)]
    pub host: Host,
    /// Project's registered path.
    #[serde(with = "crate::path_encoding::persisted")]
    pub project: PathBuf,
    /// Selected worktree; absent for a plain folder.
    #[serde(default)]
    #[serde(with = "crate::path_encoding::persisted::optional")]
    pub worktree: Option<PathBuf>,
}

/// A localhost forward to restore when Hive starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForwardedPort {
    /// SSH alias or user@host from the selected project.
    pub target: String,
    /// Port on the remote host's loopback interface.
    pub remote: std::num::NonZeroU16,
    /// Last bound port on this Mac.
    pub local: std::num::NonZeroU16,
}

/// Work retained across application launches.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspace {
    /// User-enabled SSH port forwards.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "super::lenient::elements"
    )]
    pub forwarded_ports: Vec<ForwardedPort>,
    /// Last sidebar selection.
    pub selection: Option<Selection>,
    /// Where the main window was; absent until it has been moved or resized once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowFrame>,
    /// Layouts of projects that have been opened, including deliberately empty ones.
    /// One unreadable layout is dropped rather than costing every project its tabs.
    #[serde(deserialize_with = "super::lenient::elements")]
    pub projects: Vec<ProjectWorkspace>,
}

impl Workspace {
    /// The jobs under PTY owners on this Mac that restoring this snapshot would attach to.
    pub fn local_ptys(&self) -> HashSet<crate::remote::pty::Id> {
        self.ptys_of(|_| true)
    }

    /// The same, for the layout of one project only.
    pub fn local_ptys_of(&self, host: &Host, path: &Path) -> HashSet<crate::remote::pty::Id> {
        self.ptys_of(|project| &project.host == host && project.project == path)
    }

    fn ptys_of(
        &self,
        wanted: impl Fn(&ProjectWorkspace) -> bool,
    ) -> HashSet<crate::remote::pty::Id> {
        let mut ids = HashSet::new();
        let mut pane = |pane: &TerminalPane| {
            ids.extend(pane.local_pty.iter().chain(&pane.local_shell).cloned());
            None::<()>
        };
        let mut tab = |tab: &Tab| {
            if let Tab::Terminal { panes, .. } = tab {
                panes.filter_map(&mut pane);
            }
        };
        for project in self.projects.iter().filter(|project| wanted(project)) {
            project.unavailable.iter().for_each(&mut tab);
            if let Some(layout) = &project.layout {
                layout.filter_map(&mut |tabs: &Tabs| {
                    tabs.items.iter().for_each(&mut tab);
                    None::<()>
                });
            }
        }
        ids
    }

    /// Whether restoring this snapshot would reconnect the pane on this host.
    pub fn contains_remote_pty(&self, host: &Host, id: &crate::remote::pty::Id) -> bool {
        self.projects.iter().filter(|p| &p.host == host).any(|p| {
            p.layout.as_ref().is_some_and(|layout| {
                layout.any(&|tabs| {
                    tabs.items.iter().any(|tab| {
                        matches!(tab, Tab::Terminal { panes, .. }
                        if panes.any(&|pane| pane.remote_pty.as_ref() == Some(id)))
                    })
                })
            })
        })
    }
}

/// One project's tabs and the selection that last accompanied them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectWorkspace {
    /// Registered project path.
    #[serde(with = "crate::path_encoding::persisted")]
    pub project: PathBuf,
    /// Host identity prevents restoring a local layout for a different host.
    #[serde(default)]
    pub host: Host,
    /// Worktree shown when this layout was saved.
    #[serde(default)]
    #[serde(with = "crate::path_encoding::persisted::optional")]
    pub worktree: Option<PathBuf>,
    /// Focused tab's index in depth-first order across tab groups.
    #[serde(default)]
    pub focused: usize,
    /// Absent when the user closed every tab.
    #[serde(default)]
    pub layout: Option<Layout<Tabs>>,
    /// Tabs whose folders could not be reached at launch (an unmounted volume, a disconnected
    /// share), kept out of `layout` so a missing disk does not cost them. They rejoin the
    /// layout at the first launch that finds their folder, and go once it was deleted.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "super::lenient::elements"
    )]
    pub unavailable: Vec<Tab>,
}

/// Direction in which split children are arranged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitAxis {
    /// Children arranged top to bottom.
    Vertical,
    /// Children arranged left to right; also what an unknown axis means.
    #[serde(other)]
    Horizontal,
}

/// Serializable layout shared by dock groups and terminal panes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Layout<T> {
    /// A tab group or terminal working directory.
    Leaf {
        /// Leaf-specific state.
        value: T,
    },
    /// Resizable row or column.
    Split {
        /// Direction of the split.
        axis: SplitAxis,
        /// Children in display order.
        children: Vec<Self>,
        /// Last measured sizes; missing or invalid values use equal shares.
        #[serde(default)]
        sizes: Vec<f32>,
    },
    /// An unsupported future node, skipped when restoring.
    #[serde(other)]
    Unknown,
}

impl<T> Layout<T> {
    fn any(&self, predicate: &impl Fn(&T) -> bool) -> bool {
        match self {
            Self::Leaf { value } => predicate(value),
            Self::Split { children, .. } => children.iter().any(|node| node.any(predicate)),
            Self::Unknown => false,
        }
    }

    /// Maps surviving leaves and collapses empty or single-child splits.
    pub fn filter_map<U>(&self, map: &mut impl FnMut(&T) -> Option<U>) -> Option<Layout<U>> {
        match self {
            Self::Leaf { value } => map(value).map(|value| Layout::Leaf { value }),
            Self::Split {
                axis,
                children,
                sizes,
            } => {
                let mut kept = Vec::new();
                let mut kept_sizes = Vec::new();
                for (index, child) in children.iter().enumerate() {
                    if let Some(child) = child.filter_map(map) {
                        kept.push(child);
                        kept_sizes.push(
                            sizes
                                .get(index)
                                .copied()
                                .filter(|s| s.is_finite() && *s > 0.)
                                .unwrap_or(0.),
                        );
                    }
                }
                match kept.len() {
                    0 => None,
                    1 => kept.pop(),
                    _ => Some(Layout::Split {
                        axis: *axis,
                        children: kept,
                        sizes: kept_sizes,
                    }),
                }
            }
            Self::Unknown => None,
        }
    }
}

/// Ordered tabs in one dock group.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tabs {
    /// Tabs in display order.
    pub items: Vec<Tab>,
    /// Displayed tab, clamped during restoration.
    pub active: usize,
}

/// A shell's latest directory and the worktree to which its pane belongs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalPane {
    /// Directory in which the replacement shell starts.
    #[serde(with = "crate::path_encoding::persisted")]
    pub directory: PathBuf,
    /// Original worktree association, retained even after a shell changes directory.
    #[serde(default)]
    #[serde(with = "crate::path_encoding::persisted::optional")]
    pub worktree: Option<PathBuf>,
    /// The conversation the pane's agent ran at quit; restoration resumes it in this pane.
    #[serde(default, deserialize_with = "crate::agent::launch::deserialize_saved")]
    pub resume: Option<crate::agent::launch::ResumeSession>,
    /// The PTY that continues running across SSH disconnects.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "saved_remote_pty"
    )]
    pub remote_pty: Option<crate::remote::pty::Id>,
    /// The job on this Mac that runs on when Hive quits, under its own PTY owner.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "saved_remote_pty"
    )]
    pub local_pty: Option<crate::remote::pty::Id>,
    /// The shell an agent was launched over in this pane, under an owner of its own.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "saved_remote_pty"
    )]
    pub local_shell: Option<crate::remote::pty::Id>,
    /// The agent launched in a durable pane, remote or local, for status after reattaching.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "saved_remote_agent"
    )]
    pub remote_agent: Option<crate::agent::AgentKind>,
    /// The name `hive agent start` gave the pane; other agents keep addressing it by name.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::agent::api::deserialize_name"
    )]
    pub name: Option<String>,
    /// The name the user gave the pane, shown in place of its automatic title.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "titles::deserialize"
    )]
    pub label: Option<String>,
}

fn saved_remote_pty<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<crate::remote::pty::Id>, D::Error> {
    Ok(serde_json::Value::deserialize(d)?
        .as_str()
        .and_then(|id| id.parse().ok()))
}

fn saved_remote_agent<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<crate::agent::AgentKind>, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).ok())
}

/// The two kinds of workspace tab Hive can restore.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Tab {
    /// A pinned file buffer; unsaved contents are stored separately in editor recovery.
    File {
        /// Worktree containing this file.
        #[serde(with = "crate::path_encoding::persisted")]
        worktree: PathBuf,
        /// Worktree-relative path.
        #[serde(with = "crate::path_encoding::persisted")]
        path: PathBuf,
        /// Zero-based UTF-16 cursor position.
        #[serde(default)]
        cursor: [u32; 2],
        /// Editor scroll offset in logical pixels.
        #[serde(default)]
        scroll: [f32; 2],
    },
    /// Fresh shells in the saved pane layout.
    Terminal {
        /// Pane working directories and split sizes.
        panes: Layout<TerminalPane>,
        /// Focused pane in depth-first order.
        #[serde(default)]
        active: usize,
        /// The name the user gave the tab, shown in place of the focused pane's title.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "titles::deserialize"
        )]
        title: Option<String>,
    },
    /// A diff reloaded from Git rather than saved patch contents.
    Diff {
        /// Worktree containing the reviewed file.
        #[serde(with = "crate::path_encoding::persisted")]
        worktree: PathBuf,
        /// Repository-relative file path.
        path: String,
        /// Original path of a renamed file.
        #[serde(default)]
        old_path: Option<String>,
        /// Versions to compare.
        source: DiffSource,
        /// Whether partial staging was unavailable for this change.
        #[serde(default)]
        whole_file_only: bool,
    },
    /// Unsupported future tab, skipped on restoration.
    #[serde(other)]
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::restore::Restored;
    use super::*;
    use std::path::Path;

    #[test]
    fn durable_terminal_identity_roundtrips_and_legacy_panes_remain_readable() {
        let id = crate::remote::pty::Id::fresh();
        let pane: TerminalPane = serde_json::from_value(serde_json::json!({
            "directory": "/srv/app", "remote_pty": id, "remote_agent": "Codex", "future": true
        }))
        .unwrap();
        assert_eq!(pane.remote_pty.as_ref(), Some(&id));
        assert_eq!(pane.remote_agent, Some(crate::agent::AgentKind::Codex));
        assert_eq!(
            serde_json::from_value::<TerminalPane>(serde_json::to_value(&pane).unwrap()).unwrap(),
            pane
        );
        for value in [
            serde_json::json!({"directory": "/srv/app"}),
            serde_json::json!({"directory": "/srv/app", "remote_pty":"../other", "remote_agent": "Unknown"}),
        ] {
            let legacy: TerminalPane = serde_json::from_value(value).unwrap();
            assert!(legacy.remote_pty.is_none() && legacy.remote_agent.is_none());
            assert_eq!(legacy.directory, std::path::Path::new("/srv/app"));
        }
    }

    #[test]
    fn file_tabs_default_position_and_roundtrip() {
        let file: Tab =
            serde_json::from_str(r#"{"kind":"file","worktree":"/project","path":"src/a.rs"}"#)
                .unwrap();
        assert!(matches!(
            &file,
            Tab::File {
                cursor: [0, 0],
                scroll: [0.0, 0.0],
                ..
            }
        ));
        assert_eq!(
            serde_json::from_str::<Tab>(&serde_json::to_string(&file).unwrap()).unwrap(),
            file
        );
        assert!(matches!(file.restore(&|_| true), Restored::Ready(_)));
        let outside: Tab =
            serde_json::from_str(r#"{"kind":"file","worktree":"/project","path":"../secret"}"#)
                .unwrap();
        assert_eq!(outside.restore(&|_| true), Restored::Gone);
    }

    #[test]
    fn image_tabs_use_the_existing_file_snapshot_with_unknown_fields() {
        for path in ["images/photo.PNG", "icons/logo.svg"] {
            let tab: Tab = serde_json::from_value(serde_json::json!({
                "kind": "file", "worktree": "/project", "path": path, "future": true
            }))
            .unwrap();
            assert!(matches!(
                &tab,
                Tab::File {
                    cursor: [0, 0],
                    scroll: [0., 0.],
                    ..
                }
            ));
            assert_eq!(
                serde_json::from_str::<Tab>(&serde_json::to_string(&tab).unwrap()).unwrap(),
                tab
            );
        }
    }

    #[test]
    fn saved_sessions_are_optional_validated_and_round_trip() {
        let legacy: TerminalPane = serde_json::from_str(r#"{"directory":"/project"}"#).unwrap();
        assert!(legacy.resume.is_none());
        let valid: TerminalPane = serde_json::from_str(
            r#"{"directory":"/project","resume":{"agent":"ClaudeCode","id":"abc-123"}}"#,
        )
        .unwrap();
        assert_eq!(valid.resume.as_ref().unwrap().id(), "abc-123");
        assert_eq!(
            serde_json::from_str::<TerminalPane>(&serde_json::to_string(&valid).unwrap()).unwrap(),
            valid
        );
        let opencode: TerminalPane = serde_json::from_str(
            r#"{"directory":"/project","resume":{"agent":"OpenCode","id":"ses_hive1a2b"}}"#,
        )
        .unwrap();
        assert_eq!(opencode.resume.as_ref().unwrap().id(), "ses_hive1a2b");
        for value in [
            r#"{"agent":"Future","id":"abc"}"#,
            r#"{"agent":"ClaudeCode","id":"--flags"}"#,
            r#"{"agent":"OpenCode","id":"abc-123"}"#,
            r#"{}"#,
        ] {
            let pane: TerminalPane =
                serde_json::from_str(&format!(r#"{{"directory":"/project","resume":{value}}}"#))
                    .unwrap();
            assert!(pane.resume.is_none());
        }
    }

    #[test]
    fn layout_prunes_unknown_nodes_and_keeps_matching_sizes() {
        let layout = Layout::Split {
            axis: SplitAxis::Horizontal,
            children: vec![
                Layout::Leaf { value: 1 },
                Layout::Unknown,
                Layout::Leaf { value: 3 },
            ],
            sizes: vec![200., 300., f32::NAN],
        };
        assert_eq!(
            layout.filter_map(&mut |v| Some(*v)),
            Some(Layout::Split {
                axis: SplitAxis::Horizontal,
                children: vec![Layout::Leaf { value: 1 }, Layout::Leaf { value: 3 }],
                sizes: vec![200., 0.],
            })
        );
        assert_eq!(
            layout.filter_map(&mut |v| (*v == 3).then_some(*v)),
            Some(Layout::Leaf { value: 3 })
        );
        assert_eq!(layout.filter_map(&mut |_| None::<u32>), None);
    }

    #[test]
    fn old_state_and_future_tabs_are_compatible() {
        let state: super::super::State = serde_json::from_str(r#"{"projects":[]}"#).unwrap();
        assert_eq!(state.workspace, Workspace::default());
        let tabs: Tabs = serde_json::from_str(r#"{"items":[{"kind":"future"},{"kind":"terminal","panes":{"kind":"leaf","value":{"directory":"/tmp"}}}],"extra":true}"#).unwrap();
        assert!(matches!(tabs.items[0], Tab::Unknown));
        assert_eq!(
            serde_json::from_str::<Tabs>(&serde_json::to_string(&tabs).unwrap()).unwrap(),
            tabs
        );
    }

    #[test]
    fn pane_names_round_trip_and_invalid_saved_names_are_dropped() {
        let pane: TerminalPane =
            serde_json::from_str(r#"{"directory":"/tmp","name":"reviewer"}"#).unwrap();
        assert_eq!(pane.name.as_deref(), Some("reviewer"));
        assert_eq!(
            serde_json::from_str::<TerminalPane>(&serde_json::to_string(&pane).unwrap()).unwrap(),
            pane
        );
        for name in [r#""--resume""#, r#""Not Valid""#, "42", "null"] {
            let pane: TerminalPane =
                serde_json::from_str(&format!(r#"{{"directory":"/tmp","name":{name}}}"#)).unwrap();
            assert_eq!(pane.name, None, "{name}");
        }
        let unnamed: TerminalPane = serde_json::from_str(r#"{"directory":"/tmp"}"#).unwrap();
        assert!(!serde_json::to_string(&unnamed).unwrap().contains("name"));
    }

    #[test]
    fn names_and_the_window_place_are_optional_and_round_trip() {
        // A snapshot as 1.0.88 wrote it: no window, tab title or pane label.
        let old = r#"{"projects":[{"project":"/p","layout":{"kind":"leaf","value":{"active":0,
            "items":[{"kind":"terminal","active":0,"panes":{"kind":"leaf","value":{
            "directory":"/p"}}}]}}}]}"#;
        let workspace: Workspace = serde_json::from_str(old).unwrap();
        assert_eq!(workspace.window, None);
        let written = serde_json::to_string(&workspace).unwrap();
        for absent in ["window", "title", "label"] {
            assert!(!written.contains(absent), "{absent}: {written}");
        }

        let named = old
            .replace(
                r#""active":0,"panes""#,
                r#""active":0,"title":" api ","panes""#,
            )
            .replace(r#""directory":"/p""#, r#""directory":"/p","label":"logs""#)
            .replace(
                r#"{"projects""#,
                r#"{"window":{"x":10,"y":30,"width":900,"height":600,"future":1},"projects""#,
            );
        let workspace: Workspace = serde_json::from_str(&named).unwrap();
        assert_eq!(
            workspace.window,
            Some(WindowFrame {
                x: 10.,
                y: 30.,
                width: 900.,
                height: 600.,
                fullscreen: false,
                display: None,
            })
        );
        let written = serde_json::to_string(&workspace).unwrap();
        assert!(written.contains(r#""title":"api""#), "{written}");
        assert!(written.contains(r#""label":"logs""#), "{written}");
        assert_eq!(
            serde_json::from_str::<Workspace>(&written).unwrap(),
            workspace
        );

        let pane: TerminalPane = serde_json::from_str(r#"{"directory":"/p","label":7}"#).unwrap();
        assert_eq!(pane.label, None);
    }

    #[test]
    fn snapshot_round_trip_retains_empty_projects_and_diff_context() {
        let json = r#"{
            "selection":{"project":"/project","worktree":"/branch"},
            "projects":[
                {"project":"/empty","layout":null},
                {"project":"/project","worktree":"/branch","focused":1,"layout":{
                    "kind":"leaf","value":{"active":1,"items":[
                        {"kind":"terminal","active":0,"panes":{"kind":"leaf","value":{
                            "directory":"/branch/src","worktree":"/branch"}}},
                        {"kind":"diff","worktree":"/branch","path":"src/new.rs",
                            "old_path":"src/old.rs","source":"WorkingTree","whole_file_only":true}
                    ]}
                }}
            ]
        }"#;
        let mut workspace: Workspace = serde_json::from_str(json).unwrap();
        let projects: Vec<_> = ["/empty", "/project"]
            .into_iter()
            .map(|p| super::super::ProjectRef::new(p.into(), Host::Local))
            .collect();
        workspace.prepare_with(&projects, &|_| true);
        assert_eq!(workspace.projects.len(), 2);
        assert!(workspace.projects[0].layout.is_none());
        assert_eq!(workspace.projects[1].focused, 1);
        assert_eq!(
            serde_json::from_str::<Workspace>(&serde_json::to_string(&workspace).unwrap()).unwrap(),
            workspace
        );
    }

    #[test]
    fn hosted_panes_are_listed_and_layouts_without_or_with_broken_ids_still_load() {
        let (job, shell) = (
            crate::remote::pty::Id::fresh(),
            crate::remote::pty::Id::fresh(),
        );
        // As 1.0.88 wrote a pane, and as a hand edit might leave one.
        for saved in [
            r#"{"directory":"/d"}"#,
            r#"{"directory":"/d","local_pty":7,"local_shell":"nonsense"}"#,
        ] {
            let pane: TerminalPane = serde_json::from_str(saved).unwrap();
            assert_eq!((pane.local_pty, pane.local_shell), (None, None), "{saved}");
        }
        let tab = serde_json::json!({"kind": "terminal", "active": 0, "panes": {
            "kind": "leaf",
            "value": {"directory": "/d", "local_pty": job, "local_shell": shell},
        }});
        let workspace: Workspace = serde_json::from_value(serde_json::json!({"projects": [{
            "project": "/home/repo",
            "layout": {"kind": "leaf", "value": {"items": [tab], "active": 0}},
        }]}))
        .unwrap();
        assert_eq!(workspace.local_ptys(), HashSet::from([job, shell]));
        assert!(Workspace::default().local_ptys().is_empty());
    }

    #[test]
    fn removed_directories_are_pruned_without_losing_active_survivors() {
        let pane = |path: &str| Layout::Leaf {
            value: TerminalPane {
                remote_agent: None,
                remote_pty: None,
                local_pty: None,
                local_shell: None,
                directory: PathBuf::from(path),
                worktree: Some("/project".into()),
                resume: None,
                name: None,
                label: None,
            },
        };
        let tab = Tab::Terminal {
            panes: Layout::Split {
                axis: SplitAxis::Vertical,
                children: vec![pane("/gone"), pane("/kept")],
                sizes: vec![120., 240.],
            },
            active: 1,
            title: None,
        };
        let saved = ProjectWorkspace {
            project: "/project".into(),
            host: Host::Local,
            worktree: Some("/project".into()),
            focused: 1,
            layout: Some(Layout::Leaf {
                value: Tabs {
                    items: vec![Tab::Unknown, tab],
                    active: 1,
                },
            }),
            unavailable: Vec::new(),
        };
        let mut workspace = Workspace {
            forwarded_ports: vec![],
            selection: None,
            window: None,
            projects: vec![saved],
        };
        workspace.prepare_with(
            &[super::super::ProjectRef::new(
                "/project".into(),
                Host::Local,
            )],
            // `/gone` and `/project` were deleted from a disk that is still there.
            &|p| p == Path::new("/kept") || p == Path::new("/"),
        );
        assert_eq!(workspace.projects[0].focused, 0);
        assert_eq!(
            workspace.projects[0].layout,
            Some(Layout::Leaf {
                value: Tabs {
                    items: vec![Tab::Terminal {
                        panes: pane("/kept"),
                        active: 0,
                        title: None
                    }],
                    active: 0,
                }
            })
        );
        workspace.prepare_with(&[], &|_| true);
        assert!(workspace.projects.is_empty());
    }
    fn file(worktree: &str, path: &str) -> Tab {
        Tab::File {
            worktree: worktree.into(),
            path: path.into(),
            cursor: [0, 0],
            scroll: [0., 0.],
        }
    }

    fn terminal(directory: &str, worktree: &str) -> Tab {
        Tab::Terminal {
            panes: Layout::Leaf {
                value: TerminalPane {
                    remote_agent: None,
                    remote_pty: None,
                    local_pty: None,
                    local_shell: None,
                    directory: directory.into(),
                    worktree: Some(worktree.into()),
                    resume: None,
                    name: None,
                    label: None,
                },
            },
            active: 0,
            title: None,
        }
    }

    fn one_project(
        layout: Layout<Tabs>,
        focused: usize,
    ) -> (Workspace, Vec<super::super::ProjectRef>) {
        let workspace = Workspace {
            forwarded_ports: vec![],
            selection: None,
            window: None,
            projects: vec![ProjectWorkspace {
                project: "/home/repo".into(),
                host: Host::Local,
                worktree: None,
                focused,
                layout: Some(layout),
                unavailable: Vec::new(),
            }],
        };
        let projects = vec![super::super::ProjectRef::new(
            "/home/repo".into(),
            Host::Local,
        )];
        (workspace, projects)
    }

    /// Folders on this machine: `/home/repo` always, the external volume only when mounted.
    fn disk(mounted: bool) -> impl Fn(&Path) -> bool {
        move |path: &Path| {
            let internal = ["/", "/Volumes", "/home", "/home/repo"];
            let external = [
                "/Volumes/Disk",
                "/Volumes/Disk/repo",
                "/Volumes/Disk/repo/src",
            ];
            internal.iter().any(|p| path == Path::new(p))
                || (mounted && external.iter().any(|p| path == Path::new(p)))
        }
    }

    #[test]
    fn tabs_on_an_unmounted_volume_wait_and_return_once_it_is_mounted() {
        let layout = Layout::Split {
            axis: SplitAxis::Horizontal,
            children: vec![
                Layout::Leaf {
                    value: Tabs {
                        items: vec![
                            file("/Volumes/Disk/repo", "src/lib.rs"),
                            file("/home/repo", "README.md"),
                        ],
                        active: 1,
                    },
                },
                Layout::Leaf {
                    value: Tabs {
                        items: vec![terminal("/Volumes/Disk/repo/src", "/Volumes/Disk/repo")],
                        active: 0,
                    },
                },
            ],
            sizes: vec![300., 300.],
        };
        let (mut workspace, projects) = one_project(layout, 1);

        workspace.prepare_with(&projects, &disk(false));
        let saved = &workspace.projects[0];
        assert_eq!(
            saved.layout,
            Some(Layout::Leaf {
                value: Tabs {
                    items: vec![file("/home/repo", "README.md")],
                    active: 0,
                }
            })
        );
        assert_eq!(saved.focused, 0);
        assert_eq!(
            saved.unavailable,
            [
                file("/Volumes/Disk/repo", "src/lib.rs"),
                terminal("/Volumes/Disk/repo/src", "/Volumes/Disk/repo"),
            ]
        );
        // What the next save writes still holds every tab.
        let written: Workspace =
            serde_json::from_str(&serde_json::to_string(&workspace).unwrap()).unwrap();
        assert_eq!(written, workspace);

        // Another launch while the disk is still away keeps them waiting.
        let mut again = written.clone();
        again.prepare_with(&projects, &disk(false));
        assert_eq!(again, written);

        let mut mounted = written;
        mounted.prepare_with(&projects, &disk(true));
        let saved = &mounted.projects[0];
        assert!(saved.unavailable.is_empty());
        assert_eq!(saved.focused, 0, "the focused tab keeps its place");
        assert_eq!(
            saved.layout,
            Some(Layout::Leaf {
                value: Tabs {
                    items: vec![
                        file("/home/repo", "README.md"),
                        file("/Volumes/Disk/repo", "src/lib.rs"),
                        terminal("/Volumes/Disk/repo/src", "/Volumes/Disk/repo"),
                    ],
                    active: 0,
                }
            })
        );
    }

    #[test]
    fn a_terminal_whose_directory_was_deleted_starts_in_its_worktree() {
        let (mut workspace, projects) = one_project(
            Layout::Leaf {
                value: Tabs {
                    items: vec![terminal("/home/repo/target/tmp", "/home/repo")],
                    active: 0,
                },
            },
            0,
        );
        workspace.prepare_with(&projects, &disk(false));
        assert_eq!(
            workspace.projects[0].layout,
            Some(Layout::Leaf {
                value: Tabs {
                    items: vec![terminal("/home/repo", "/home/repo")],
                    active: 0,
                }
            })
        );
        assert!(workspace.projects[0].unavailable.is_empty());
    }

    #[test]
    fn tabs_of_a_deleted_worktree_are_dropped_even_after_waiting() {
        let (mut workspace, projects) = one_project(
            Layout::Leaf {
                value: Tabs {
                    items: vec![
                        file("/home/repo", "a.rs"),
                        file("/home/repo-gone", "b.rs"),
                        terminal("/home/repo-gone/src", "/home/repo-gone"),
                    ],
                    active: 0,
                },
            },
            0,
        );
        workspace.projects[0].unavailable = vec![file("/home/old-worktree", "c.rs"), Tab::Unknown];
        workspace.prepare_with(&projects, &disk(false));
        assert!(workspace.projects[0].unavailable.is_empty());
        assert_eq!(
            workspace.projects[0].layout,
            Some(Layout::Leaf {
                value: Tabs {
                    items: vec![file("/home/repo", "a.rs")],
                    active: 0,
                }
            })
        );
    }

    #[test]
    fn a_layout_without_waiting_tabs_reads_and_writes_as_before() {
        let saved: ProjectWorkspace =
            serde_json::from_str(r#"{"project":"/home/repo","layout":null}"#).unwrap();
        assert!(saved.unavailable.is_empty());
        assert!(
            !serde_json::to_string(&saved)
                .unwrap()
                .contains("unavailable")
        );
        let damaged: ProjectWorkspace = serde_json::from_str(
            r#"{"project":"/home/repo","unavailable":[{"kind":"file","worktree":"/v","path":"a"},{"kind":"file"}]}"#,
        )
        .unwrap();
        assert_eq!(damaged.unavailable, [file("/v", "a")]);
    }
}
