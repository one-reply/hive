//! The files a worktree's agents changed in their current or last turn, marked in the tree and,
//! while Follow is on, opened as preview tabs that leave the keyboard where it is.
//!
//! Claude's hook names each file it edits. Any other agent cannot, so the files whose Git
//! change differs between the start of its turn and Git's first answer after the turn stand in
//! for it (`wiki/decisions/agent-touched-files.md` has the trade-offs).
use super::*;
use crate::state::agents::{AgentSession, Agents, AgentsEvent};
use hive_core::agent::{AgentKind, AgentStatus};
use hive_core::files::decorations::Decoration;
use std::collections::{HashMap, hash_map::Entry};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TouchSource {
    AgentHook,
    Git,
}

#[derive(Default)]
pub(super) struct AgentActivity {
    touched: HashMap<PathBuf, TouchSource>,
    follow: bool,
    working: bool,
    /// An agent without file paths is working. Its baseline may still be loading.
    unnamed: bool,
    /// Kept through Git's first answer after the turn ends.
    baseline: Option<BTreeMap<PathBuf, Decoration>>,
}

impl AgentActivity {
    pub(super) fn for_sessions(
        sessions: &[AgentSession],
        known: Option<&BTreeMap<PathBuf, Decoration>>,
    ) -> Self {
        let (working, unnamed) = activity(sessions);
        Self {
            working,
            unnamed,
            baseline: known.filter(|_| unnamed).cloned(),
            ..Self::default()
        }
    }

    /// Notes where the worktree's agents stand. A new turn starts a new set of marks.
    fn agents(
        &mut self,
        working: bool,
        unnamed: bool,
        decorations: &BTreeMap<PathBuf, Decoration>,
    ) -> Transition {
        let started = working && !self.working;
        self.working = working;
        if started {
            self.touched.clear();
        }
        let was_unnamed = std::mem::replace(&mut self.unnamed, unnamed);
        if unnamed && !was_unnamed {
            self.baseline = Some(decorations.clone());
        }
        if was_unnamed && !unnamed {
            Transition::Ended
        } else if started {
            Transition::Started
        } else {
            Transition::None
        }
    }

    /// Git answered with `decorations`: the files changed since the turn began, new to the
    /// marks. The first answer after the turn closes it.
    fn git_answered(&mut self, decorations: &BTreeMap<PathBuf, Decoration>) -> Vec<PathBuf> {
        let Some(baseline) = &self.baseline else {
            // A navigator opened mid-turn must not attribute earlier edits to this agent.
            if self.unnamed {
                self.baseline = Some(decorations.clone());
            }
            return Vec::new();
        };
        let new: Vec<_> = changed_files(baseline, decorations)
            .into_iter()
            .filter(|path| {
                if let Entry::Vacant(entry) = self.touched.entry(path.clone()) {
                    entry.insert(TouchSource::Git);
                    true
                } else {
                    false
                }
            })
            .collect();
        if !self.unnamed {
            self.baseline = None;
        }
        new
    }

    /// The previous source distinguishes a new file from a newly confirmed mark.
    fn reported(&mut self, path: PathBuf) -> Option<TouchSource> {
        self.touched.insert(path, TouchSource::AgentHook)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Transition {
    None,
    Started,
    /// A turn of an agent without hook paths ended; Git should look again.
    Ended,
}

/// Whether any of `sessions` works, and whether one that works cannot name the files it
/// changes: anything but Claude reporting through its hooks.
fn activity(sessions: &[AgentSession]) -> (bool, bool) {
    let working = sessions.iter().filter(|s| s.status == AgentStatus::Working);
    let unnamed = working
        .clone()
        .any(|s| s.kind != AgentKind::ClaudeCode || !s.reported);
    (working.count() > 0, unnamed)
}

/// Files, not folders, whose own Git change is new or different in `after`.
fn changed_files(
    before: &BTreeMap<PathBuf, Decoration>,
    after: &BTreeMap<PathBuf, Decoration>,
) -> Vec<PathBuf> {
    let own = |d: &Decoration| (d.staged, d.unstaged);
    after
        .iter()
        .filter(|(_, d)| d.staged.is_some() || d.unstaged.is_some())
        .filter(|(path, d)| before.get(*path).map(own) != Some(own(d)))
        .map(|(path, _)| path.clone())
        .collect()
}

impl Files {
    pub(crate) fn touch_source(&self, path: &Path) -> Option<TouchSource> {
        self.agent.touched.get(path).copied()
    }

    pub(crate) fn follows_agent(&self) -> bool {
        self.agent.follow
    }

    pub(crate) fn toggle_follow_agent(&mut self, cx: &mut Context<Self>) {
        self.agent.follow = !self.agent.follow;
        cx.notify();
    }

    pub(super) fn agents_event(&mut self, event: &AgentsEvent, cx: &mut Context<Self>) {
        let AgentsEvent::Touched {
            host,
            worktree,
            path,
        } = event
        else {
            return;
        };
        let ours = self
            .target
            .as_ref()
            .is_some_and(|t| t.host == *host && t.path == *worktree);
        if ours && self.destination_for.is_none() {
            match self.agent.reported(path.clone()) {
                None => self.touched(vec![path.clone()], cx),
                Some(TouchSource::Git) => cx.notify(),
                Some(TouchSource::AgentHook) => {}
            }
        }
    }

    pub(super) fn agents_changed(&mut self, agents: &Entity<Agents>, cx: &mut Context<Self>) {
        let Some(target) = self
            .target
            .as_ref()
            .filter(|_| self.destination_for.is_none())
        else {
            return;
        };
        let (working, unnamed) = activity(agents.read(cx).sessions(&target.host, &target.path));
        match self.agent.agents(working, unnamed, &self.decorations) {
            Transition::None => {}
            Transition::Started => cx.notify(),
            Transition::Ended => {
                let git = AppState::get(cx).git.clone();
                cx.defer(move |cx| git.update(cx, |git, cx| git.refresh(false, cx)));
                cx.notify();
            }
        }
    }

    pub(super) fn git_answered(
        &mut self,
        decorations: &BTreeMap<PathBuf, Decoration>,
        cx: &mut Context<Self>,
    ) {
        let new = self.agent.git_answered(decorations);
        if !new.is_empty() {
            self.touched(new, cx);
        }
    }

    /// The user looked at the file in its editor, so it no longer needs the mark.
    pub(super) fn seen(&mut self, path: &Path) {
        self.agent.touched.remove(path);
    }

    fn touched(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if let Some(target) = self.target.clone().filter(|_| self.agent.follow) {
            let documents = AppState::get(cx).documents.clone();
            for path in paths {
                let request = OpenFile {
                    target: target.clone(),
                    path,
                    position: None,
                    preview: true,
                    placement: Default::default(),
                };
                documents.update(cx, |_, cx| cx.emit(DocumentEvent::Follow(request)));
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
