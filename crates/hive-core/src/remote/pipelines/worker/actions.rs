use super::*;

pub(super) fn decide(journal: &Journal, revision: u64, decision: Decision) -> Result<(), String> {
    if let Decision::Publish(lane, draft) = decision {
        return publish(journal, revision, lane, draft);
    }
    let record = journal.read()?;
    if record.revision != revision {
        return Err("The remote run changed. Refresh before deciding.".into());
    }
    let mut lost = Vec::new();
    if matches!(decision, Decision::Retry) {
        for attempt in &record.attempts {
            if !sessions::running(&attempt.pane)? {
                lost.push(attempt.ticket);
            }
        }
    }
    let checks_revision = matches!(decision, Decision::Accept | Decision::SendComments(..));
    let actual = if checks_revision {
        Some(
            workspace::revision(
                record.run.id(),
                record.run.lanes(),
                &Cancellation::default(),
            )
            .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    journal.edit(|r| {
        if r.revision != revision {
            return Err("The remote run changed. Refresh before deciding.".into());
        }
        let before = r.run.phase();
        if checks_revision && actual.as_deref() != r.run.review_revision() {
            r.run.recheck()?;
        } else {
            match decision {
                Decision::Retry => {
                    if r.error.is_none() {
                        return Err("There is no interrupted operation to retry.".into());
                    }
                    for ticket in lost {
                        r.run.restart_attempt(&ticket)?;
                        r.run.finish_attempt_at(ticket, true, now_ms());
                    }
                }
                other => other.apply_edit(&mut r.run)?,
            }
        }
        r.run.record_stage(Some(before), now_ms());
        r.retire_finished();
        r.error = None;
        r.intent = None;
        Ok(())
    })
}

fn publish(
    journal: &Journal,
    revision: u64,
    lane: usize,
    draft: pull_request::Draft,
) -> Result<(), String> {
    // The publication lock spans the lookup and creation even if the SSH response is lost.
    let lease = journal.lock_file("publication.lock")?;
    lease.lock().map_err(journal::io_message)?;
    let record = journal.read()?;
    if record.run.request_url(lane).is_some() {
        return Ok(());
    }
    if record.revision != revision {
        return Err("The remote run changed. Refresh before publishing.".into());
    }
    let source = workspace::publication(&record.run, lane).map_err(|e| e.to_string())?;
    let cwd = &record
        .run
        .lanes()
        .get(lane)
        .ok_or("Unknown publication lane.")?
        .worktree;
    let snapshot = pull_request::read_published(
        &Host::Local,
        cwd,
        &source.repository,
        &source.branch,
        &source.commit,
    )
    .map_err(|e| e.to_string())?;
    let url = if let Some(url) = snapshot.request().and_then(|pr| pr.web_url()) {
        url.to_owned()
    } else {
        let marker = format!("publish:{lane}");
        if record.intent.as_deref() == Some(marker.as_str()) {
            return Err("A publication was already sent. Verify it on the hosting service before taking further action.".into());
        }
        if workspace::publication(&record.run, lane).map_err(|e| e.to_string())? != source {
            return Err("The published branch changed. Refresh the delivery.".into());
        }
        journal.edit(|r| {
            if r.revision != revision {
                return Err("The remote run changed. Refresh before publishing.".into());
            }
            r.intent = Some(marker);
            Ok(())
        })?;
        pull_request::create(
            snapshot.provider(),
            &Host::Local,
            cwd,
            &source.repository,
            &source.branch,
            &draft,
        )
        .map_err(|e| e.to_string())?
    };
    journal.edit(|r| {
        r.run.record_request(lane, &url);
        r.intent = None;
        r.error = None;
        Ok(())
    })
}
