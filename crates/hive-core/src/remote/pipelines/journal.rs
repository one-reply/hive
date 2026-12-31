//! One checkpoint writer and one scheduler per run, even across simultaneous SSH calls.
use super::{Snapshot, Submission};
use crate::{
    git::pull_request::PublishedBranch,
    pipeline::{Run, Ticket},
    remote::pty::Id,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const RECORD_VERSION: u8 = 2;
const MAX_RECORD: u64 = 32 * 1024 * 1024;

/// Authorization is stored only as a digest. The grant itself lives in the agent process.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Attempt {
    pub ticket: Ticket,
    pub pane: Id,
    pub grant_digest: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Record {
    pub version: u8,
    pub submission: String,
    pub revision: u64,
    pub run: Run,
    pub error: Option<String>,
    /// An interrupted action cannot be replayed automatically.
    pub intent: Option<String>,
    /// An unresolved creation per delivery lane. Version 1 recorded only the lane, without its source.
    #[serde(default)]
    pub publications: BTreeMap<usize, Option<PublishedBranch>>,
    pub attempts: Vec<Attempt>,
    pub accepted_grants: Vec<(Ticket, String)>,
    /// Retired PTYs to stop before the next stage reads or changes a checkout.
    pub closing: Vec<Id>,
}

impl Record {
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            revision: self.revision,
            run: self.run.clone(),
            error: self.error.clone(),
            sessions: self
                .attempts
                .iter()
                .map(|a| (a.ticket, a.pane.clone()))
                .collect(),
        }
    }

    pub fn retire_finished(&mut self) {
        let pending = self.run.pending();
        self.attempts.retain(|a| {
            let live = pending.contains(&a.ticket);
            if !live {
                self.closing.push(a.pane.clone());
            }
            live
        });
    }
}

pub(super) fn digest(value: &impl Serialize) -> Result<String, String> {
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    Ok(crate::git::sha256_hex(&Sha256::digest(bytes)))
}

pub(super) struct Journal {
    pub dir: PathBuf,
}

impl Journal {
    pub fn at(id: u64) -> Result<Self, String> {
        if id == 0 || id >= 1u64 << 53 {
            return Err("Invalid pipeline identity.".into());
        }
        let home = crate::state::home_dir().ok_or("Remote home directory unavailable.")?;
        Ok(Self {
            dir: home.join(".hive/pipelines").join(id.to_string()),
        })
    }

    pub fn init(&self, sub: Submission) -> Result<Snapshot, String> {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        private_dir(&self.dir)?;
        let _lock = self.lock()?;
        let submission = digest(&sub)?;
        if self.dir.join("run.json").try_exists().map_err(io_message)? {
            let record = self.read()?;
            if record.submission != submission {
                return Err("This run ID already belongs to another submission.".into());
            }
            return Ok(record.snapshot());
        }
        if sub.host.is_local()
            || sub.lanes.iter().any(|l| {
                !l.worktree.as_os_str().is_empty()
                    || !crate::git::branches::is_valid_name(&l.branch)
                    || !matches!(l.base.len(), 40 | 64)
                    || !l.base.bytes().all(|b| b.is_ascii_hexdigit())
            })
        {
            return Err(
                "Choose an SSH host, a branch and a pinned start commit for every lane.".into(),
            );
        }
        sub.host.validate().map_err(|e| e.to_string())?;
        let mut run = Run::new(sub.id, sub.owner, sub.task, sub.template, sub.lanes)
            .map_err(|e| e.to_string())?
            .on_host(sub.host);
        if sub.regression {
            run.enable_regression()?;
        }
        if let Some(criteria) = sub.direct_criteria {
            run.start_direct(&criteria)?;
        }
        let names: std::collections::BTreeSet<_> = crate::pipeline::images::references(run.task())
            .into_iter()
            .map(|(_, n)| n)
            .collect();
        if names.len() != sub.images.len() {
            return Err("Task attachments differ from the approved task.".into());
        }
        for (name, data) in sub.images {
            if !names.contains(name.as_str()) {
                return Err("Unexpected task attachment.".into());
            }
            let bytes = STANDARD.decode(data).map_err(|e| e.to_string())?;
            if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                return Err("The task attachment is not a PNG.".into());
            }
            let images = self.dir.join("task-images");
            private_dir(&images)?;
            atomic(&images, &name, &bytes)?;
        }
        run.record_stage(None, crate::pipeline::now_ms());
        let record = Record {
            version: RECORD_VERSION,
            submission,
            revision: 1,
            run,
            error: None,
            intent: None,
            publications: BTreeMap::new(),
            attempts: Vec::new(),
            accepted_grants: Vec::new(),
            closing: Vec::new(),
        };
        self.write(&record)?;
        Ok(record.snapshot())
    }

    pub fn lock_file(&self, name: &str) -> Result<File, String> {
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(self.dir.join(name))
            .map_err(io_message)
    }

    fn lock(&self) -> Result<File, String> {
        let file = self.lock_file("state.lock")?;
        file.lock().map_err(io_message)?;
        Ok(file)
    }

    pub fn read(&self) -> Result<Record, String> {
        let mut bytes = Vec::new();
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(self.dir.join("run.json"))
            .map_err(io_message)?
            .take(MAX_RECORD + 1)
            .read_to_end(&mut bytes)
            .map_err(io_message)?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err("Pipeline checkpoint exceeds its limit.".into());
        }
        let mut record: Record = serde_json::from_slice(&bytes)
            .map_err(|e| format!("Reading remote pipeline checkpoint: {e}"))?;
        if !record.run.valid_snapshot()
            || record.run.host().is_local()
            || self
                .dir
                .file_name()
                .and_then(|v| v.to_str())
                .and_then(|s| s.parse().ok())
                != Some(record.run.id())
        {
            return Err("Invalid pipeline checkpoint identity or state.".into());
        }
        if record.version == 1 {
            if let Some(lane) = record
                .intent
                .as_deref()
                .and_then(|s| s.strip_prefix("publish:"))
            {
                let lane = lane
                    .parse()
                    .map_err(|_| "Invalid saved publication lane.")?;
                record.publications.entry(lane).or_insert(None);
                record.intent = None;
            }
            record.version = RECORD_VERSION;
        }
        if record.version != RECORD_VERSION {
            return Err(
                "This remote pipeline checkpoint requires a different Hive version.".into(),
            );
        }
        Ok(record)
    }

    /// Keep publication, execution and checkpoint writes out until the private refs
    /// and journal are gone. Never remove a checkout or an unresolved publication.
    pub fn delete(&self, revision: u64) -> Result<(), String> {
        use crate::pipeline::{Phase, workspace};
        let root = crate::state::hive_dir();
        for dir in [&root, &root.join("pipelines"), &self.dir] {
            if !fs::symlink_metadata(dir).map_err(io_message)?.is_dir() {
                return Err("The pipeline folder is not a real directory.".into());
            }
        }
        let worker = self.lock_file("worker.lock")?;
        let publication = self.lock_file("publication.lock")?;
        for file in [&worker, &publication] {
            file.try_lock()
                .map_err(|e| format!("The SSH run is busy. Retry when it stops. {e}"))?;
        }
        let _lock = self.lock()?;
        let record = self.read()?;
        if record.revision != revision {
            return Err("The remote run changed. Refresh before deleting it.".into());
        }
        if !matches!(record.run.phase(), Phase::Accepted | Phase::Cancelled)
            || !record.attempts.is_empty()
            || !record.closing.is_empty()
            || !record.publications.is_empty()
            || record.intent.is_some()
        {
            return Err(
                "Stop the run and resolve any pending publication before deleting it.".into(),
            );
        }
        let id = record.run.id();
        let relative = Path::new("pipelines").join(id.to_string());
        if self.dir != root.join(&relative) {
            return Err("Unexpected SSH run directory.".into());
        }
        workspace::release_trees(id, record.run.lanes()).map_err(|e| e.to_string())?;
        crate::files::delete_directory(&root, &relative).map_err(|e| e.to_string())
    }

    pub fn edit<T>(
        &self,
        edit: impl FnOnce(&mut Record) -> Result<T, String>,
    ) -> Result<T, String> {
        let _lock = self.lock()?;
        let mut record = self.read()?;
        let result = edit(&mut record)?;
        record.revision = record
            .revision
            .checked_add(1)
            .ok_or("Pipeline revision exhausted.")?;
        self.write(&record)?;
        Ok(result)
    }

    fn write(&self, record: &Record) -> Result<(), String> {
        let bytes = serde_json::to_vec(record).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err("Pipeline checkpoint exceeds its limit.".into());
        }
        atomic(&self.dir, "run.json", &bytes)
    }
}

fn private_dir(path: &Path) -> Result<(), String> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(io_message)
}

fn atomic(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    let tmp = dir.join(format!(".new-{}", Id::fresh()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&tmp, dir.join(name))?;
        File::open(dir)?.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result.map_err(io_message)
}

pub(super) fn io_message(error: io::Error) -> String {
    format!("Remote pipeline: {error}")
}
