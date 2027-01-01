//! Detached per-run execution and the narrow commands used inside an attempt's PTY.
use super::{
    Decision, Operation, Reply,
    journal::{self, Attempt, Journal, Record},
};
use crate::{
    agent::api::ReportGrant,
    command::Cancellation,
    git::pull_request,
    host::Host,
    pipeline::{
        Phase, Report, Ticket,
        execution::{self, Work},
        now_ms, workspace,
    },
    remote::pty::Id,
};
use std::{
    env,
    ffi::OsString,
    fs::{self, TryLockError},
    io,
    os::unix::{fs::symlink, process::CommandExt},
    process::{Command, Stdio},
};

mod actions;
mod sessions;

fn work_due(record: &Record) -> bool {
    !record.closing.is_empty()
        || record.error.is_none()
            && (record.run.has_command_work()
                || record
                    .run
                    .pending()
                    .iter()
                    .any(|ticket| !record.attempts.iter().any(|a| a.ticket == *ticket)))
}

fn executable() -> Result<std::path::PathBuf, String> {
    env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(journal::io_message)
}

fn kick(id: u64) -> Result<(), String> {
    let exe = executable()?;
    // A worker has no terminal or inherited SSH pipes. Losing the SSH client cannot kill the job.
    let mut worker = Command::new(exe);
    worker
        .args(["pipeline", "drive", &id.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // setsid only invokes the async-signal-safe syscall between fork and exec.
    unsafe {
        worker.pre_exec(|| {
            rustix::process::setsid()?;
            Ok(())
        });
    }
    worker.spawn().map_err(journal::io_message)?;
    Ok(())
}

pub(in crate::remote) fn handle(operation: Operation) -> Result<Reply, String> {
    match operation {
        Operation::Delete { id, revision } => {
            Journal::at(id)?.delete(revision)?;
            Ok(Reply::Deleted(id))
        }
        Operation::Models(agent) => {
            let _ = crate::host::environment::load();
            crate::agent::launch::pipeline_models(agent)
                .map(Reply::Models)
                .map_err(|e| e.to_string())
        }
        Operation::Start(sub) => {
            let id = sub.id;
            let journal = Journal::at(id)?;
            journal.init(*sub)?;
            if work_due(&journal.read()?) {
                kick(id)?;
            }
            snapshot(&journal)
        }
        Operation::Inspect(id) => {
            let journal = Journal::at(id)?;
            let lease = journal.lock_file("worker.lock")?;
            match lease.try_lock() {
                Ok(()) => {
                    let record = journal.read()?;
                    if work_due(&record)
                        || record.error.is_none() && record.intent.as_deref() == Some("advance")
                    {
                        kick(id)?;
                    } else if record.error.is_none() {
                        for attempt in &record.attempts {
                            if !sessions::running(&attempt.pane)? {
                                journal.edit(|r| {
                                    if r.attempts.iter().any(|a| a.ticket == attempt.ticket) {
                                        r.error = Some("The host no longer has the agent's terminal. Retry to start a new attempt.".into());
                                    }
                                    Ok(())
                                })?;
                                break;
                            }
                        }
                    }
                }
                Err(TryLockError::WouldBlock) => {}
                Err(TryLockError::Error(e)) => return Err(journal::io_message(e)),
            }
            snapshot(&journal)
        }
        Operation::Decide {
            id,
            revision,
            decision,
        } => {
            let journal = Journal::at(id)?;
            let metadata_only = matches!(decision, Decision::SetReviewMinutes(..));
            actions::decide(&journal, revision, decision)?;
            if !metadata_only {
                kick(id)?;
            }
            snapshot(&journal)
        }
        Operation::Publication { id, lane } => {
            let run = Journal::at(id)?.read()?.run;
            workspace::publication(&run, lane)
                .map(Reply::Published)
                .map_err(|e| e.to_string())
        }
        Operation::Review { id, since_feedback } => {
            let run = Journal::at(id)?.read()?.run;
            workspace::review_round(&run, since_feedback)
                .map(Reply::Files)
                .map_err(|e| e.to_string())
        }
        Operation::Patch {
            id,
            since_feedback,
            lane,
            path,
        } => {
            let run = Journal::at(id)?.read()?.run;
            let repo = workspace::review_round(&run, since_feedback)
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|r| r.lane == lane)
                .ok_or("Repository is no longer in this review.")?;
            let file = repo
                .files
                .into_iter()
                .find(|f| f.path == path)
                .ok_or("File is no longer in this review.")?;
            let lane = run.lanes().get(lane).ok_or("Lane no longer exists.")?;
            workspace::patch(id, lane, &file)
                .map(Reply::Patch)
                .map_err(|e| e.to_string())
        }
    }
}

fn snapshot(journal: &Journal) -> Result<Reply, String> {
    Ok(Reply::State(Box::new(journal.read()?.snapshot())))
}

/// CLI entry point for the detached scheduler, its PTY launcher, and the scoped report command.
pub fn dispatch(mut args: impl Iterator<Item = OsString>) -> Result<u8, String> {
    let subcommand = args
        .next()
        .and_then(|v| v.into_string().ok())
        .ok_or("Expected a pipeline command.")?;
    if subcommand == "report" {
        return sessions::report(args).map(|()| 0);
    }
    let id = args
        .next()
        .and_then(|v| v.to_str()?.parse().ok())
        .ok_or("Invalid pipeline identity.")?;
    let journal = Journal::at(id)?;
    match subcommand.as_str() {
        "drive" if args.next().is_none() => drive(&journal).map(|()| 0),
        "agent" => {
            let attempt = args
                .next()
                .and_then(|v| v.to_str()?.parse().ok())
                .ok_or("Invalid attempt identity.")?;
            if args.next().is_some() {
                return Err("Unexpected pipeline argument.".into());
            }
            sessions::agent(&journal, attempt)
        }
        _ => Err("Unknown pipeline command.".into()),
    }
}

fn drive(journal: &Journal) -> Result<(), String> {
    // Events queued while a worker finishes its last step must still be observed.
    let lease = journal.lock_file("worker.lock")?;
    lease.lock().map_err(journal::io_message)?;
    let result = drive_locked(journal);
    if let Err(error) = &result {
        journal.edit(|r| {
            if !matches!(r.run.phase(), Phase::Cancelled | Phase::Accepted) {
                r.error = Some(error.clone());
            }
            Ok(())
        })?;
    }
    result
}

fn drive_locked(journal: &Journal) -> Result<(), String> {
    loop {
        let mut record = journal.read()?;
        if !record.closing.is_empty() {
            for id in &record.closing {
                sessions::stop(id)?;
            }
            journal.edit(|r| {
                r.closing.retain(|pane| !record.closing.contains(pane));
                Ok(())
            })?;
            continue;
        }
        if record.error.is_some() {
            return Ok(());
        }
        if record.intent.as_deref() == Some("advance") {
            return Err("A host worker stopped during its recorded operation. Inspect the worktree and retry explicitly.".into());
        }
        if !work_due(&record) {
            return Ok(());
        }
        let revision = record.revision;
        let claimed = journal.edit(|r| {
            if r.revision != revision {
                return Ok(false);
            }
            r.intent = Some("advance".into());
            Ok(true)
        })?;
        if !claimed {
            continue;
        }
        let result = advance(journal, &record);
        let dispatch = journal.edit(|r| {
            // Editing past review effort while a check runs leaves its result valid.
            record
                .run
                .review_decisions
                .clone_from(&r.run.review_decisions);
            let current = r.run == record.run && r.intent.as_deref() == Some("advance");
            // Worktree registration survives a cancellation that arrives while Git is returning.
            if let Ok(Work::Prepared(members, path)) = &result {
                for &index in members {
                    r.run.record_worktree(index, path.clone());
                }
            }
            if r.intent.as_deref() == Some("advance") {
                r.intent = None;
            }
            if !current {
                return Ok(false);
            }
            match result? {
                Work::Prepared(..) => {}
                Work::Dispatch => return Ok(true),
                Work::RetireReview(ticket) => {
                    r.run.retire_review(ticket)?;
                    r.retire_finished();
                }
                Work::Checked(checks, revision) => r.run.checked_at(checks, revision)?,
                Work::Regression(result) => r.run.record_regression(result)?,
                Work::ReviewRevision(hash, trees, paths) => {
                    r.run.record_review_trees(hash, trees, paths.as_deref())?
                }
            }
            r.run.record_stage(Some(record.run.phase()), now_ms());
            Ok(false)
        })?;
        if dispatch {
            for ticket in record.run.pending() {
                sessions::launch(journal, ticket)?;
            }
        }
    }
}

/// User cancellation comes from another SSH request, so the command supervisor's token
/// must follow the journal while a long Git hook, check or setup command is running.
fn advance(journal: &Journal, record: &Record) -> Result<Work, String> {
    use std::{sync::mpsc, thread, time::Duration};
    let cancel = Cancellation::default();
    let (done, finished) = mpsc::channel::<()>();
    thread::scope(|scope| {
        let token = &cancel;
        let watcher = thread::Builder::new()
            .name("pipeline-cancel".into())
            .spawn_scoped(scope, move || {
                while let Err(mpsc::RecvTimeoutError::Timeout) =
                    finished.recv_timeout(Duration::from_millis(500))
                {
                    if !journal
                        .read()
                        .is_ok_and(|r| r.intent.as_deref() == Some("advance"))
                    {
                        token.cancel();
                        break;
                    }
                }
            })
            .map_err(journal::io_message)?;
        let result = execution::advance(&record.run, &cancel, &Default::default());
        drop(done);
        watcher
            .join()
            .map_err(|_| "Pipeline cancellation monitor stopped.".to_owned())?;
        result.map_err(|error| error.to_string())
    })
}
