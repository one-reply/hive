//! Every managed PTY holds a shared lock on its owning worktree. Removal needs the exclusive
//! lock through the end of Git's mutation, including after the requesting SSH link drops.
use super::{private_directory, usage};
use base64::Engine as _;
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::{
    ffi::{OsStrExt, OsStringExt},
    fs::OpenOptionsExt,
};
use std::path::{Path, PathBuf};

fn lockfile(path: &Path) -> io::Result<File> {
    let path = match path.canonicalize() {
        Ok(path) => path,
        Err(e) if e.kind() == io::ErrorKind::NotFound && path.is_absolute() => path.to_owned(),
        Err(e) => return Err(e),
    };
    let digest = Sha256::digest(path.as_os_str().as_bytes());
    let name = format!("worktree-{}", crate::git::sha256_hex(&digest));
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(private_directory()?.join(name))
}

pub(super) fn for_session(args: &[OsString]) -> io::Result<(File, &[OsString])> {
    let (path, args) = if let [option, encoded, args @ ..] = args
        && option == "--worktree64"
    {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded.as_bytes())
            .map_err(|_| usage())?;
        let root = PathBuf::from(OsString::from_vec(bytes));
        if !root.is_absolute() {
            return Err(usage());
        }
        (root, args)
    } else {
        (std::env::current_dir()?, args)
    };
    let file = lockfile(&path)?;
    file.try_lock_shared().map_err(|error| match error {
        TryLockError::WouldBlock => io::Error::other("This worktree is being removed"),
        TryLockError::Error(error) => error,
    })?;
    if !path.try_exists()? {
        return Err(io::Error::other("The terminal's worktree no longer exists"));
    }
    Ok((file, args))
}

pub(super) fn remove(args: Vec<OsString>) -> io::Result<u8> {
    let (path, force) = match args.as_slice() {
        [path] => (Path::new(path), false),
        [flag, path] if flag == "--force" => (Path::new(path), true),
        _ => return Err(usage()),
    };
    if !path.is_absolute() {
        return Err(usage());
    }
    let file = lockfile(path)?;
    file.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => io::Error::other("This worktree has a running remote terminal or agent, or another removal is in progress. Stop its sessions before removing it."),
        TryLockError::Error(error) => error,
    })?;
    let mut git = crate::host::Host::Local.command("git", &["worktree", "remove"], None);
    if force {
        git.arg("--force");
    }
    // Git itself holds the lock if the SSH client disappears during removal.
    use std::os::unix::process::CommandExt as _;
    let flags = rustix::io::fcntl_getfd(&file)?;
    rustix::io::fcntl_setfd(&file, flags - rustix::io::FdFlags::CLOEXEC)?;
    Err(git.arg("--").arg(path).exec())
}
