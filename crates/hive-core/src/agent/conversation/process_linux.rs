//! Linux procfs supplies the same per-process conversation evidence used by the desktop reader.
use std::{
    fs,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(super) fn directory(pid: u32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

pub(super) fn open_files(pid: u32) -> Vec<PathBuf> {
    fs::read_dir(format!("/proc/{pid}/fd"))
        .into_iter()
        .flatten()
        .take(4096)
        .filter_map(|entry| fs::read_link(entry.ok()?.path()).ok())
        .collect()
}

pub(super) fn start_time(pid: u32) -> Option<SystemTime> {
    let uptime = fs::read_to_string("/proc/stat").ok()?;
    let boot: u64 = uptime
        .lines()
        .find_map(|line| line.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()?;
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let ticks: u64 = stat
        .rsplit_once(") ")?
        .1
        .split_ascii_whitespace()
        .nth(19)?
        .parse()
        .ok()?;
    // sysconf reports -1 on failure. Process stat field 22 is measured in clock ticks.
    let rate = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) })
        .ok()?
        .max(1);
    UNIX_EPOCH.checked_add(Duration::from_secs(boot.checked_add(ticks / rate)?))
}
