//! Git commands for the command palette. They have no default keys, so they take none from
//! the editor or the terminal; Settings → Shortcuts can give them some.
use super::*;
use availability::push_entry;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::{Notification, NotificationType};
use std::rc::Rc;

actions!(
    source_control,
    [
        SwitchBranch,
        Fetch,
        Pull,
        Push,
        StageAll,
        StashChanges,
        PopStash,
        CreatePullRequest,
        WriteCommitMessage
    ]
);

/// What one palette command asks of the Git panel.
#[derive(Clone, Copy)]
pub(crate) struct Command(Kind);

#[derive(Clone, Copy)]
enum Kind {
    /// The menu entry of that name, with the same rules.
    Run(Entry),
    /// Push or Publish, whichever the branch needs, as the footer decides.
    Push,
    /// Create PR, or Push before PR when the branch has commits the remote lacks.
    PullRequest,
    SwitchBranch,
    WriteMessage,
}

/// Where every command goes: the workspace, which shows the panel first.
type Run = Rc<dyn Fn(&Command, &mut Window, &mut App)>;

fn handler<A: gpui_kit::Action>(
    kind: Kind,
    run: Run,
) -> impl Fn(&A, &mut Window, &mut App) + 'static {
    move |_, window, cx| run(&Command(kind), window, cx)
}

/// Hands every Git command dispatched under `element` to `run`, which shows the panel and
/// passes the command on to [`GitPanel::run_command`].
pub(crate) fn bind<E: InteractiveElement>(
    element: E,
    run: impl Fn(&Command, &mut Window, &mut App) + 'static,
) -> E {
    let run: Run = Rc::new(run);
    element
        .on_action(handler::<SwitchBranch>(Kind::SwitchBranch, run.clone()))
        .on_action(handler::<Fetch>(Kind::Run(Entry::Fetch), run.clone()))
        .on_action(handler::<Pull>(Kind::Run(Entry::Pull), run.clone()))
        .on_action(handler::<Push>(Kind::Push, run.clone()))
        .on_action(handler::<StageAll>(Kind::Run(Entry::StageAll), run.clone()))
        .on_action(handler::<StashChanges>(
            Kind::Run(Entry::Stash),
            run.clone(),
        ))
        .on_action(handler::<PopStash>(Kind::Run(Entry::PopStash), run.clone()))
        .on_action(handler::<CreatePullRequest>(Kind::PullRequest, run.clone()))
        .on_action(handler::<WriteCommitMessage>(Kind::WriteMessage, run))
}

impl GitPanel {
    /// Runs a palette command, or says why it cannot run now: unlike a disabled button,
    /// a command picked from the palette would otherwise do nothing without a word.
    pub(crate) fn run_command(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entry = match command.0 {
            Kind::SwitchBranch => {
                return git_controls::branches(self.git.clone(), false, window, cx);
            }
            Kind::WriteMessage => {
                return self
                    .message
                    .update(cx, |message, cx| message.focus(window, cx));
            }
            Kind::Run(entry) => entry,
            Kind::Push => self.with_facts(cx, push_entry),
            Kind::PullRequest => [Entry::CreatePullRequest, Entry::PushBeforePullRequest]
                .into_iter()
                .find(|entry| self.blocker(*entry, cx).is_none())
                .unwrap_or(Entry::CreatePullRequest),
        };
        let reason = if self.git.read(cx).is_busy() {
            Some("Wait for the current Git operation to finish")
        } else {
            self.blocker(entry, cx).map(Blocker::explanation)
        };
        match reason {
            Some(reason) => window.push_notification(
                Notification::new()
                    .with_type(NotificationType::Warning)
                    .title(entry.label())
                    .message(reason),
                cx,
            ),
            None => self.perform(entry, window, cx),
        }
    }
}
