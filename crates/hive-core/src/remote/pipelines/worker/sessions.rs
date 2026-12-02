use super::*;
use crate::agent::launch::{Launch, PipelineLaunch, PipelineRole};

pub(super) fn launch(journal: &Journal, ticket: Ticket) -> Result<(), String> {
    let record = journal.read()?;
    if record.attempts.iter().any(|a| a.ticket == ticket) || !record.run.pending().contains(&ticket)
    {
        return Ok(());
    }
    let pane = Id::fresh();
    let exe = executable()?;
    let cwd = record
        .run
        .lanes()
        .get(ticket.lane.unwrap_or(0))
        .ok_or("No checkout for this attempt.")?
        .worktree
        .clone();
    journal.edit(|r| {
        if !r.run.pending().contains(&ticket) {
            return Err("Attempt changed before launch.".into());
        }
        r.attempts.push(Attempt {
            ticket,
            pane: pane.clone(),
            grant_digest: None,
        });
        r.run.start_attempt_at(ticket, now_ms());
        Ok(())
    })?;
    let result = Command::new(&exe)
        .args(["pty", "start", &pane.to_string()])
        .arg(&exe)
        .args([
            "pipeline",
            "agent",
            &ticket.run.to_string(),
            &ticket.attempt.to_string(),
        ])
        .current_dir(cwd)
        .output()
        .map_err(journal::io_message)?;
    if !result.status.success() {
        return Err(format!(
            "Starting remote attempt: {}",
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    Ok(())
}

pub(super) fn running(id: &Id) -> Result<bool, String> {
    let out = Command::new(executable()?)
        .args(["pty", "status", &id.to_string()])
        .output()
        .map_err(journal::io_message)?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(3) => Ok(false),
        _ => Err(format!(
            "Inspecting remote attempt: {}",
            String::from_utf8_lossy(&out.stderr)
        )),
    }
}

pub(super) fn stop(id: &Id) -> Result<(), String> {
    let result = Command::new(executable()?)
        .args(["pty", "stop", &id.to_string()])
        .output()
        .map_err(journal::io_message)?;
    if result.status.code() == Some(3) {
        return Ok(());
    }
    if result.status.success() {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while running(id)? {
            if std::time::Instant::now() >= deadline {
                return Err(
                    "A previous attempt is still stopping. Inspect its terminal before retrying."
                        .into(),
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        return Ok(());
    }
    Err(format!(
        "Stopping remote attempt: {}",
        String::from_utf8_lossy(&result.stderr)
    ))
}

/// The private launcher uses the current release helper. PATH restoration leaves every CLI's
/// own normal login environment in place, while the scoped report command is found first.
fn launcher(journal: &Journal) -> Result<std::ffi::OsString, String> {
    let bin = journal.dir.join("bin").join(env!("CARGO_PKG_VERSION"));
    fs::create_dir_all(&bin).map_err(journal::io_message)?;
    let link = bin.join("hive");
    let exe = executable()?;
    match symlink(&exe, &link) {
        Ok(()) => {}
        Err(e)
            if e.kind() == io::ErrorKind::AlreadyExists
                && fs::read_link(&link).ok().as_ref() == Some(&exe) => {}
        Err(e) => return Err(journal::io_message(e)),
    }
    let mut path = vec![bin];
    if let Some(value) = crate::host::environment::path() {
        path.extend(env::split_paths(&value));
    }
    env::join_paths(path).map_err(|e| e.to_string())
}

pub(super) fn agent(journal: &Journal, attempt: u64) -> Result<u8, String> {
    let _ = crate::host::environment::load();
    let record = journal.read()?;
    let ticket = record
        .run
        .pending()
        .into_iter()
        .find(|t| t.attempt == attempt)
        .ok_or("Attempt no longer active.")?;
    let profile = record
        .run
        .profile(&ticket)
        .ok_or("No agent for this attempt.")?
        .clone();
    let role = match record.run.ticket_phase(&ticket) {
        Phase::Planning => PipelineRole::Plan,
        Phase::Development | Phase::Regression(crate::pipeline::RegressionStep::Author) => {
            PipelineRole::Develop
        }
        Phase::Review(_) => PipelineRole::Review,
        _ => return Err("This stage has no agent.".into()),
    };
    let cwd = &record
        .run
        .lanes()
        .get(ticket.lane.unwrap_or(0))
        .ok_or("No checkout for this attempt.")?
        .worktree;
    let mut directories = Vec::new();
    if ticket.lane.is_none() {
        for lane in record.run.lanes() {
            if &lane.worktree != cwd && !directories.contains(&lane.worktree) {
                directories.push(lane.worktree.clone());
            }
        }
    }
    let images = journal.dir.join("task-images");
    let (resume, prompt) = match record.run.continuation(&ticket) {
        Some((resume, message)) => (Some(resume.clone()), message),
        None => (None, record.run.prompt_with_images(&ticket, &images)?),
    };
    let launch = Launch::Pipeline(PipelineLaunch {
        profile,
        role,
        directories,
        prompt,
        ticket,
        resume,
        image_directory: (!crate::pipeline::images::references(record.run.task()).is_empty())
            .then_some(images),
    })
    .with_known_session();
    let grant = ReportGrant::generate().map_err(journal::io_message)?;
    let hash = journal::digest(&grant)?;
    journal.edit(|r| {
        let entry = r
            .attempts
            .iter_mut()
            .find(|a| a.ticket == ticket && a.grant_digest.is_none())
            .ok_or("This attempt is no longer available for launch.")?;
        entry.grant_digest = Some(hash);
        if let Some(id) = launch.session() {
            r.run.record_session(ticket, id.clone());
        }
        Ok(())
    })?;
    let mut cmd = launch.command(cwd, None).map_err(|e| e.to_string())?;
    if launch.agent() == crate::agent::AgentKind::ClaudeCode {
        let pane = &record
            .attempts
            .iter()
            .find(|attempt| attempt.ticket == ticket)
            .ok_or("Missing terminal for this attempt.")?
            .pane;
        cmd.arg("--settings")
            .arg(crate::remote::pty::claude_settings(pane).map_err(journal::io_message)?);
    }
    crate::agent::api::clear_environment(&mut cmd);
    grant.attach(&mut cmd);
    cmd.env("PATH", launcher(journal)?);
    let status = cmd.status().map_err(journal::io_message);
    if journal.read()?.run.pending().contains(&ticket) {
        journal.edit(|r| {
            if r.run.pending().contains(&ticket) {
                r.error = Some(match &status {
                    Ok(s) => format!("The agent exited before reporting ({s})."),
                    Err(e) => e.clone(),
                });
                r.run.finish_attempt_at(ticket, true, now_ms());
            }
            Ok(())
        })?;
    }
    Ok(status?
        .code()
        .and_then(|code| u8::try_from(code).ok())
        .unwrap_or(1))
}

pub(super) fn report(mut args: impl Iterator<Item = OsString>) -> Result<(), String> {
    let ticket: Ticket = argument(&mut args)?;
    let result: Report = argument(&mut args)?;
    if args.next().is_some() {
        return Err("Unexpected report argument.".into());
    }
    let grant =
        ReportGrant::inherited().ok_or("A report must originate from its own pipeline process.")?;
    let hash = journal::digest(&grant)?;
    let journal = Journal::at(ticket.run)?;
    journal.edit(|r| {
        if let Some((_, _, prior)) = r.run.reports().iter().find(|(t, _, _)| *t == ticket) {
            if &result == prior
                && r.accepted_grants
                    .iter()
                    .any(|(t, v)| *t == ticket && v == &hash)
            {
                return Ok(());
            }
            return Err("This attempt has already reported.".into());
        }
        let entry = r
            .attempts
            .iter()
            .find(|a| a.ticket == ticket)
            .ok_or("Unknown or expired attempt.")?;
        if entry.grant_digest.as_ref() != Some(&hash) {
            return Err("This report belongs to a different attempt.".into());
        }
        let before = r.run.phase();
        let failed = r.run.report_fails(&result);
        r.run.report(&ticket, result)?;
        r.run.finish_attempt_at(ticket, failed, now_ms());
        r.run.record_stage(Some(before), now_ms());
        r.accepted_grants.push((ticket, hash));
        r.retire_finished();
        Ok(())
    })?;
    kick(ticket.run)
}

fn argument<T: serde::de::DeserializeOwned>(
    args: &mut impl Iterator<Item = OsString>,
) -> Result<T, String> {
    let value = args.next().ok_or("Missing report argument.")?;
    serde_json::from_slice(value.as_encoded_bytes()).map_err(|e| format!("Invalid report: {e}"))
}
