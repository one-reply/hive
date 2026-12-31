use super::{socket_path, telemetry, usage};
use crate::agent::{AgentKind, conversation};
use crate::remote::pty::{Foreground, Id};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::path::Path;

pub(super) fn run(args: impl Iterator<Item = OsString>) -> io::Result<u8> {
    let mut sessions = Vec::new();
    for arg in args {
        if sessions.len() >= 256 {
            return Err(usage());
        }
        let id: Id = arg.to_str().ok_or_else(usage)?.parse()?;
        let path = socket_path(&id)?;
        if let Some((pid, snapshot)) = telemetry::read(&path)? {
            sessions.push((id, pid, snapshot));
        }
    }
    let proc = Path::new("/proc");
    let groups: Vec<_> = sessions
        .into_iter()
        .filter_map(|(id, pid, snapshot)| {
            let stat = fs::read_to_string(proc.join(format!("{pid}/stat"))).ok()?;
            let group = groups(&stat)?.1;
            Some((id, group, snapshot.filter(|s| s.group == Some(group))))
        })
        .collect();
    let wanted: HashSet<_> = groups.iter().map(|(_, group, _)| *group).collect();
    let mut jobs: HashMap<_, (Vec<_>, Option<_>)> = HashMap::new();
    if !wanted.is_empty() {
        for entry in fs::read_dir(proc)?.filter_map(Result::ok) {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|s| s.parse::<u32>().ok())
            else {
                continue;
            };
            let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else {
                continue;
            };
            let Some((group, _)) = self::groups(&stat) else {
                continue;
            };
            if !wanted.contains(&group) {
                continue;
            }
            let job = jobs.entry(group).or_default();
            if job.0.len() >= 256 {
                continue;
            }
            job.0.push(pid);
            if job.1.is_none()
                && let Ok(file) = fs::File::open(entry.path().join("cmdline"))
            {
                let mut argv = Vec::new();
                if file.take(8192).read_to_end(&mut argv).is_ok() {
                    let argv = String::from_utf8_lossy(&argv).replace('\0', " ");
                    job.1 = AgentKind::from_command(&argv).map(|kind| (kind, pid));
                }
            }
        }
    }
    let rows: Vec<_> = groups
        .into_iter()
        .map(|(id, group, snapshot)| {
            let mut state = Foreground::default();
            if let Some((pids, Some((kind, pid)))) = jobs.get(&group) {
                state.agent = Some(*kind);
                state.agent_pid = Some(*pid);
                if let Some(snapshot) = snapshot {
                    state.signals = Some(snapshot.signals);
                    state.conversation = snapshot.conversation.filter(|s| s.agent() == *kind);
                }
                if state.conversation.is_none() {
                    state.conversation = conversation::discover(*kind, pids);
                }
            }
            (id, state)
        })
        .collect();
    serde_json::to_writer(io::stdout().lock(), &rows)?;
    Ok(0)
}

// comm in parentheses may itself contain spaces and closing parentheses.
fn groups(stat: &str) -> Option<(u32, u32)> {
    let rest = stat.rsplit_once(") ")?.1;
    let mut columns = rest.split_ascii_whitespace();
    let pgid = columns.nth(2)?.parse().ok()?;
    let tpgid = columns.nth(2)?.parse().ok()?;
    Some((pgid, tpgid))
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_linux_pgrp_and_tpgid_after_the_complete_comm_field() {
        assert_eq!(
            super::groups("101 (weird) shell) S 99 101 101 34816 202 0"),
            Some((101, 202))
        );
        assert_eq!(super::groups("101 (sh) S 99 101"), None);
    }
}
