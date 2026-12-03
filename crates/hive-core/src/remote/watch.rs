//! Coalesced file and Git invalidations for one active SSH worktree.
use super::{install, protocol};
use crate::{
    command,
    host::{Host, preamble},
};
use std::{
    io::{self, BufReader, Write},
    path::PathBuf,
    time::Duration,
};

#[derive(serde::Serialize, serde::Deserialize)]
struct Watch(#[serde(with = "crate::path_encoding")] PathBuf);

/// Files to reconcile after one burst of writes. A full snapshot also covers changes
/// missed while the window was disconnected or the kernel event queue overflowed.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Changes {
    all: bool,
    #[serde(with = "crate::path_encoding::many")]
    paths: Vec<PathBuf>,
}

impl Changes {
    /// Whether a file or one of its parent directories changed.
    pub fn affects(&self, path: &std::path::Path) -> bool {
        self.all || self.paths.iter().any(|p| path.starts_with(p))
    }

    #[cfg(feature = "remote-helper")]
    fn full() -> Self {
        Self {
            all: true,
            paths: vec![],
        }
    }

    #[cfg(feature = "remote-helper")]
    fn add(&mut self, root: &std::path::Path, path: &std::path::Path) {
        if self.all {
            return;
        }
        let Ok(relative) = path.strip_prefix(root) else {
            *self = Self::full();
            return;
        };
        if relative.as_os_str().is_empty()
            || relative.starts_with(".git")
            || self.paths.len() >= 128
        {
            *self = Self::full();
        } else if !self.paths.iter().any(|p| p == relative) {
            self.paths.push(relative.into());
        }
    }
}

/// Observe the host's worktree until cancellation or a lost connection. The first
/// invalidation requests a full read after all watches are installed.
pub fn subscribe(
    host: &Host,
    root: &std::path::Path,
    cancel: &command::Cancellation,
    mut changed: impl FnMut(Changes) + Send,
) -> io::Result<()> {
    install::ensure(host, cancel).map_err(io::Error::other)?;
    let cmd = host.command(
        "sh",
        &[
            "-c",
            concat!(
                "exec \"$HOME/.hive/bin/hive-remote-",
                env!("CARGO_PKG_VERSION"),
                "\" --watch"
            ),
        ],
        None,
    );
    let request = protocol::encode(&Watch(root.into())).map_err(io::Error::other)?;
    command::exchange(cmd, cancel, Duration::from_secs(60 * 60), |mut stream| {
        stream.write_all(&request)?;
        let mut reader = BufReader::new(stream);
        if !preamble::skip(&mut reader)? {
            return Err(io::Error::other("watch process did not start"));
        }
        loop {
            let delta: Changes = protocol::read(&mut reader).map_err(io::Error::other)?;
            if delta.paths.len() > 128 || delta.paths.iter().any(|p| !protocol::relative(p)) {
                return Err(io::Error::other("invalid file notification"));
            }
            changed(delta);
        }
    })
}

/// Watch the worktree and linked Git metadata on the host. A single queued invalidation
/// covers any number of changes, including kernel watch queue overflow.
#[cfg(feature = "remote-helper")]
pub fn serve() -> io::Result<()> {
    use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
    use std::io::Read;
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path, sync::mpsc};
    let Watch(root) = protocol::read(&mut io::stdin().lock()).map_err(io::Error::other)?;
    if !root.is_absolute() || !root.is_dir() {
        return Err(io::Error::other("invalid worktree directory"));
    }
    let (wake, queue) = mpsc::sync_channel(1);
    let pending = std::sync::Arc::new(std::sync::Mutex::new(Changes::default()));
    let accumulated = pending.clone();
    let reinstall = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let invalidated = reinstall.clone();
    let watched_root = root.clone();
    let changed = wake.clone();
    let mut watcher = RecommendedWatcher::new(
        move |event: notify::Result<Event>| {
            if event.as_ref().map_or(true, |e| {
                e.need_rescan()
                    || (matches!(
                        e.kind,
                        EventKind::Remove(_)
                            | EventKind::Modify(notify::event::ModifyKind::Name(_))
                    ) && e.paths.contains(&watched_root))
            }) {
                invalidated.store(true, std::sync::atomic::Ordering::Release);
            }
            match event {
                Ok(e)
                    if !e.need_rescan()
                        && (matches!(e.kind, EventKind::Access(_))
                            || (!e.paths.is_empty()
                                && e.paths.iter().all(|p| uninteresting(p)))) =>
                {
                    return;
                }
                Ok(event) if !event.need_rescan() && !event.paths.is_empty() => {
                    let mut pending = accumulated.lock().unwrap_or_else(|e| e.into_inner());
                    for path in event.paths.iter().filter(|p| !uninteresting(p)) {
                        pending.add(&watched_root, path);
                    }
                }
                _ => *accumulated.lock().unwrap_or_else(|e| e.into_inner()) = Changes::full(),
            }
            let _ = changed.try_send(());
        },
        Config::default().with_follow_symlinks(false),
    )
    .map_err(io::Error::other)?;
    watcher
        .watch(&root, RecursiveMode::Recursive)
        .map_err(io::Error::other)?;
    for arg in ["--absolute-git-dir", "--git-common-dir"] {
        let out = command::run(
            Host::Local.command(
                "git",
                &["rev-parse", "--path-format=absolute", arg],
                Some(&root),
            ),
            &[],
            &Default::default(),
            Duration::from_secs(10),
            65536,
        )
        .map_err(io::Error::other)?;
        if out.code == Some(0) {
            let path = Path::new(OsStr::from_bytes(
                out.stdout.strip_suffix(b"\n").unwrap_or(&out.stdout),
            ));
            if path.is_absolute() && !path.starts_with(&root) {
                watcher
                    .watch(path, RecursiveMode::Recursive)
                    .map_err(io::Error::other)?;
            }
        }
    }
    // notify can report incomplete recursive coverage through its callback before watch returns.
    if reinstall.load(std::sync::atomic::Ordering::Acquire) {
        return Err(io::Error::other("could not watch the entire worktree"));
    }
    let mut out = io::stdout().lock();
    out.write_all(preamble::MARKER.as_bytes())?;
    out.write_all(&protocol::encode(&Changes::full()).map_err(io::Error::other)?)?;
    out.flush()?;
    // The client keeps request stdin open until the worktree closes or SSH disconnects.
    let ended = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let closed = ended.clone();
    std::thread::spawn(move || {
        let _ = io::stdin().read(&mut [0]);
        closed.store(true, std::sync::atomic::Ordering::Release);
        let _ = wake.try_send(());
    });
    while queue.recv().is_ok() {
        if ended.load(std::sync::atomic::Ordering::Acquire) {
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
        let _ = queue.try_recv();
        if ended.load(std::sync::atomic::Ordering::Acquire) {
            break;
        }
        let changes = std::mem::take(&mut *pending.lock().unwrap_or_else(|e| e.into_inner()));
        if !changes.all && changes.paths.is_empty() {
            continue;
        }
        out.write_all(&protocol::encode(&changes).map_err(io::Error::other)?)?;
        out.flush()?;
        if reinstall.load(std::sync::atomic::Ordering::Acquire) {
            return Err(io::Error::other(
                "file notification source needs to be reopened",
            ));
        }
    }
    Ok(())
}

#[cfg(feature = "remote-helper")]
fn uninteresting(path: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    path.file_name()
        .is_some_and(|n| n.as_bytes().starts_with(b".hive-write-"))
        || path.components().any(|c| c.as_os_str() == ".git")
            && (path
                .file_name()
                .is_some_and(|n| n.as_bytes().ends_with(b".lock"))
                || path.components().any(|c| c.as_os_str() == "objects"))
}

#[cfg(all(test, feature = "remote-helper"))]
mod tests {
    use super::{Changes, uninteresting};
    use std::path::Path;

    #[test]
    fn a_folder_invalidation_is_selective_and_overflow_reconciles_every_document() {
        let root = Path::new("/worktree");
        let mut delta = Changes::default();
        delta.add(root, &root.join("src"));
        assert!(delta.affects(Path::new("src/file")));
        assert!(!delta.affects(Path::new("src-other/file")));
        for i in 0..129 {
            delta.add(root, &root.join(i.to_string()));
        }
        assert!(delta.affects(Path::new("anywhere")));
        assert!(delta.paths.is_empty());
        let mut linked_git = Changes::default();
        linked_git.add(root, Path::new("/repository/.git/HEAD"));
        assert!(linked_git.affects(Path::new("README.md")));
    }

    #[test]
    fn intermediate_writes_are_quiet_but_git_refs_and_source_locks_refresh() {
        for p in [
            "/repo/.git/index.lock",
            "/repo/.git/objects/ff/123",
            "/repo/.hive-write-1",
        ] {
            assert!(uninteresting(Path::new(p)));
        }
        for p in [
            "/repo/.git/index",
            "/repo/.git/refs/heads/main",
            "/repo/Cargo.lock",
        ] {
            assert!(!uninteresting(Path::new(p)));
        }
    }
}
