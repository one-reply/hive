//! Local panes whose job runs under a PTY owner, so that it outlives Hive: the pane's terminal
//! runs a bridge to it.

use std::path::Path;
use std::process::Command;

use gpui_kit::*;
use hive_core::agent::launch::{Launch, ResumeSession};
use hive_core::host::Host;
use hive_core::local_pty::{Hosts, Id, Job};
use hive_core::terminal::{Terminal, TerminalSize};

use super::{Existing, PtyLaunch, SessionEvent, SessionStatus, Start, TerminalSession};
use crate::app::AppState;

/// What a pane's PTY was found or made to run.
pub(super) struct Started {
    pub(super) terminal: Terminal,
    /// The job's process, where the terminal runs a bridge to it.
    pub(super) job: Option<u32>,
    /// Why the job runs in the pane itself although an owner was asked for.
    pub(super) unhosted: Option<String>,
}

impl Started {
    /// A terminal that runs the job itself.
    pub(super) fn direct(
        command: Command,
        cwd: Option<&Path>,
        size: TerminalSize,
    ) -> Result<Self, String> {
        let terminal =
            Terminal::spawn_command(command, cwd, size).map_err(|error| error.to_string())?;
        Ok(Self {
            terminal,
            job: None,
            unhosted: None,
        })
    }
}

/// Shows the job `id` already runs, if it does. An owner that cannot answer is an error: a new
/// job would run beside the old one.
pub(super) fn attach(
    hosts: &Hosts,
    id: &Id,
    cwd: Option<&Path>,
) -> Result<Option<Started>, String> {
    let job = hosts
        .job(id)
        .map_err(|error| format!("{error}. Its job may still run; reconnect to check."))?;
    job.map(|job| show(hosts, id, cwd, Some(job))).transpose()
}

/// Starts `command` under an owner for `id` and shows it; without one the job runs in the pane.
pub(super) fn start(
    hosts: &Hosts,
    id: &Id,
    command: Command,
    cwd: Option<&Path>,
) -> Result<Started, String> {
    if let Err(error) = hosts.start(id, &command) {
        tracing::warn!(%error, "terminal runs without an owner");
        return Ok(Started {
            unhosted: Some(error.to_string()),
            ..Started::direct(command, cwd, TerminalSize::new(80, 24))?
        });
    }
    // A job that already ended has nothing to tell; the bridge then just ends.
    show(hosts, id, cwd, hosts.job(id).ok().flatten())
}

fn show(hosts: &Hosts, id: &Id, cwd: Option<&Path>, job: Option<Job>) -> Result<Started, String> {
    let command = hosts
        .attach_command(id)
        .map_err(|error| error.to_string())?;
    // At the job's size, so that what it shows is not reflowed before the pane is laid out.
    let size = job.map_or(TerminalSize::new(80, 24), |job| {
        TerminalSize::new(job.cols, job.rows)
    });
    let started = Started::direct(command, cwd, size)?;
    Ok(Started {
        job: job.map(|job| job.pid),
        ..started
    })
}

impl TerminalSession {
    /// Restores a pane whose job may have outlived Hive: shows it if it runs, or else starts
    /// what `resume` says under the same id.
    pub(crate) fn attach_local(
        cwd: std::path::PathBuf,
        worktree: Option<std::path::PathBuf>,
        id: Id,
        resume: Option<ResumeSession>,
        cx: &mut Context<Self>,
    ) -> Self {
        let start = resume.map_or(Start::Shell, |resume| Start::Agent(Launch::Resume(resume)));
        let existing = Some(Existing::Local(id));
        Self::open(Host::Local, Some(cwd), worktree, start, true, existing, cx)
    }

    /// The process the pane's foreground job descends from, once it has a terminal.
    pub(crate) fn shell_pid(&self) -> Option<u32> {
        let terminal = self.terminal()?;
        Some(self.job.unwrap_or_else(|| terminal.shell_pid()))
    }

    fn owner(&self, cx: &App) -> Option<(Hosts, Id)> {
        let id = self.local_pty.clone()?;
        let hosts = cx.try_global::<AppState>()?.local_hosts.as_ref()?;
        Some((hosts.read(cx).hosts().clone(), id))
    }

    /// Ends the job under this pane's owner, if it has one: closing a pane stops what runs in
    /// it, while quitting Hive leaves it running.
    pub(crate) fn stop_hosted(&self, cx: &App) {
        let Some((hosts, id)) = self.owner(cx) else {
            return;
        };
        let gate = self.pty_launch.clone();
        cx.background_executor()
            .spawn(async move {
                let mut launch: std::sync::MutexGuard<'_, PtyLaunch> =
                    gate.lock().unwrap_or_else(|e| e.into_inner());
                launch.stop(|| hosts.stop(&id).map_err(|error| error.to_string()))
            })
            // A job that did not stop is listed in Settings → Terminal at the next start.
            .detach_and_log_err(cx);
    }

    /// The pane's terminal ended. While its job runs on, only the bridge to it was lost: the
    /// pane keeps the job and offers to reconnect.
    pub(super) async fn lost_bridge(this: &WeakEntity<Self>, cx: &mut AsyncApp) -> bool {
        let Ok(Some((hosts, id))) = this.update(cx, |this, cx| this.owner(cx)) else {
            return false;
        };
        let running = cx
            .background_executor()
            .spawn(async move { !matches!(hosts.job(&id), Ok(None)) })
            .await;
        let updated = this.update(cx, |this, cx| {
            if !running {
                this.local_pty = None;
                return;
            }
            this.exited = true;
            this.pending_input.clear();
            this.paste_task = None;
            this.draft_task = None;
            this.fail_inbox(cx);
            this.status = SessionStatus::Failed(
                "Lost the connection to this terminal. Its process still runs.".into(),
            );
            cx.emit(SessionEvent::DirectoryChanged);
            cx.notify();
        });
        running && updated.is_ok()
    }
}

#[cfg(test)]
mod tests {
    // Not a glob import: it would bring in GPUI's `test` attribute in place of std's.
    use super::{Command, Hosts, Id, attach, start};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;

    /// A data folder of this test's own.
    struct Data(PathBuf);

    impl Data {
        fn new() -> Self {
            let name = format!("hh-{}", &Id::fresh().to_string()[..8]);
            let data = std::env::temp_dir().join(name);
            std::fs::create_dir_all(&data).unwrap();
            Self(data)
        }

        /// The socket the owner of `id` would listen on.
        fn socket(&self, id: &Id) -> PathBuf {
            let sockets = Hosts::of(&self.0).run_directory().join("pty/v1");
            std::fs::create_dir_all(&sockets).unwrap();
            sockets.join(id.to_string())
        }
    }

    impl Drop for Data {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(Hosts::of(&self.0).run_directory());
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_job_whose_owner_is_gone_is_not_attached() {
        let (data, id) = (Data::new(), Id::fresh());
        let hosts = Hosts::of(&data.0);
        assert!(matches!(attach(&hosts, &id, None), Ok(None)));
        // The socket of a killed owner, which nothing listens on.
        let socket = data.socket(&id);
        drop(UnixListener::bind(&socket).unwrap());
        // A process another test is forking may hold the listener until it execs.
        while std::os::unix::net::UnixStream::connect(&socket).is_ok() {
            std::thread::yield_now();
        }
        assert!(matches!(attach(&hosts, &id, None), Ok(None)));
    }

    #[test]
    fn an_owner_that_does_not_answer_is_not_replaced() {
        let (data, id) = (Data::new(), Id::fresh());
        let listener = UnixListener::bind(data.socket(&id)).unwrap();
        std::thread::spawn(move || drop(listener.accept()));
        let Err(error) = attach(&Hosts::of(&data.0), &id, None) else {
            panic!("a second job would run beside the first");
        };
        assert!(error.contains("may still run"), "{error}");
    }

    #[test]
    fn a_job_runs_in_the_pane_when_no_owner_can_start() {
        let data = Data::new();
        // A file where the sockets' folder goes.
        std::fs::write(Hosts::of(&data.0).run_directory(), "").unwrap();
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "exit 0"]);
        let started = start(&Hosts::of(&data.0), &Id::fresh(), command, None).unwrap();
        assert!(started.unhosted.is_some());
        assert_eq!(started.job, None);
        let _ = std::fs::remove_file(Hosts::of(&data.0).run_directory());
    }
}
