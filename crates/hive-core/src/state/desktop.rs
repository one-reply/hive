//! The desktop state document and its project list.
use super::*;
use crate::{identity, settings::Settings};
use std::path::Path;

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct State {
    pub settings: Settings,
    pub projects: Vec<ProjectRef>,
    /// Workspace layout and selection, restored without replaying commands.
    pub workspace: workspace::Workspace,
    /// Shared pipeline templates and task checkpoints.
    pub pipelines: crate::pipeline::Library,
    /// Installed version whose release highlights were last presented.
    pub last_seen_release: Option<String>,
    /// Exact acknowledged diff revisions; never stores source text.
    #[serde(deserialize_with = "lenient::elements")]
    pub reviewed: Vec<crate::git::reviewed::Revision>,
    /// Top-level sections a newer Hive wrote without bumping [`SCHEMA_VERSION`]. Saving writes
    /// them back as they were read, so running this version does not erase them.
    #[serde(skip)]
    pub(super) unknown_sections: serde_json::Map<String, serde_json::Value>,
}

impl State {
    /// Marks release highlights as presented; returns false on repeated launches.
    pub fn mark_release_seen(&mut self, version: &str) -> bool {
        if self.last_seen_release.as_deref() == Some(version) {
            return false;
        }
        self.last_seen_release = Some(version.to_owned());
        true
    }

    /// Adds `project` unless its folder is already listed; returns whether it was added.
    /// A project without a custom color gets one no other project shows yet.
    pub fn add_project(&mut self, mut project: ProjectRef) -> bool {
        if self.projects.iter().any(|p| p.is_same_folder(&project)) {
            return false;
        }
        if project.identity.color().is_none() {
            let used: Vec<u32> = self
                .projects
                .iter()
                .enumerate()
                .map(|(ix, p)| p.identity.color_or_default(ix))
                .collect();
            project.identity.set_color(identity::unused_color(&used));
        }
        self.projects.push(project);
        true
    }

    /// Remove only this host's project and its workspace, leaving other hosts untouched.
    pub fn remove_project(&mut self, host: &Host, path: &Path) -> bool {
        let before = self.projects.len();
        self.projects.retain(|p| p.host != *host || p.path != path);
        if self.projects.len() == before {
            return false;
        }
        if let Host::Ssh { target } = host
            && !self.projects.iter().any(|p| &p.host == host)
        {
            self.workspace
                .forwarded_ports
                .retain(|p| &p.target != target);
        }
        self.workspace
            .projects
            .retain(|p| p.host != *host || p.project != path);
        if self
            .workspace
            .selection
            .as_ref()
            .is_some_and(|s| s.host == *host && s.project == path)
        {
            self.workspace.selection = None;
        }
        true
    }

    /// Moves `project` before another project, or to the end when `before` is `None`.
    /// Matches folders by path and host, preserves their colors, and returns whether order changed.
    /// Missing folders and drops that leave the order unchanged are ignored.
    pub fn move_project(&mut self, project: &ProjectRef, before: Option<&ProjectRef>) -> bool {
        let Some(source) = self.projects.iter().position(|p| p.is_same_folder(project)) else {
            return false;
        };
        let target = match before {
            Some(before) => {
                let Some(target) = self.projects.iter().position(|p| p.is_same_folder(before))
                else {
                    return false;
                };
                target
            }
            None => self.projects.len(),
        };
        let destination = if source < target { target - 1 } else { target };
        if source == destination {
            return false;
        }
        // Pin position-based colors before moving the affected folders.
        let start = source.min(destination);
        for (offset, project) in self.projects[start..=source.max(destination)]
            .iter_mut()
            .enumerate()
        {
            let color = project.identity.color_or_default(start + offset);
            project.identity.set_color(color);
        }
        let project = self.projects.remove(source);
        self.projects.insert(destination, project);
        true
    }
}
