//! A single entry streamed from or into an already selected directory. Each name is one
//! component; nesting comes from the stream grammar, so a link is always a leaf.
use super::*;
use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStringExt;
use std::sync::atomic::{AtomicU64, Ordering};

const CHUNK: usize = 64 * 1024;
const NAME_LIMIT: usize = 4096;
static SERIAL: AtomicU64 = AtomicU64::new(0);

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn component(name: &OsStr) -> io::Result<()> {
    if name.as_bytes().len() > NAME_LIMIT || !crate::files::mutations::mutable_name(name) {
        return Err(invalid("invalid entry name in file transfer"));
    }
    Ok(())
}

pub(crate) fn write_name(output: &mut impl Write, name: &OsStr) -> io::Result<()> {
    write_bytes(output, name.as_bytes())
}

fn write_bytes(output: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    output.write_all(
        &u32::try_from(bytes.len())
            .map_err(|_| invalid("field too long"))?
            .to_be_bytes(),
    )?;
    output.write_all(bytes)
}

fn number(input: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    input.read_exact(&mut bytes)?;
    Ok(u32::from_be_bytes(bytes))
}

pub(crate) fn read_name(input: &mut impl Read) -> io::Result<OsString> {
    let size = number(input)? as usize;
    if size > NAME_LIMIT {
        return Err(invalid("transfer name or link is too long"));
    }
    let mut bytes = vec![0; size];
    input.read_exact(&mut bytes)?;
    Ok(OsString::from_vec(bytes))
}

fn tag(input: &mut impl Read) -> io::Result<u8> {
    let mut byte = [0];
    input.read_exact(&mut byte)?;
    Ok(byte[0])
}

fn check_depth(depth: usize) -> io::Result<()> {
    if depth + 2 >= MAX_DEPTH {
        return Err(invalid("folder nesting exceeds the transfer limit"));
    }
    Ok(())
}

pub(crate) fn send(
    root: &Path,
    path: &Path,
    output: &mut impl Write,
    progress: &mut impl FnMut(usize),
) -> io::Result<()> {
    let (parent, name) = parent(&Host::Local, root, path).map_err(io::Error::other)?;
    component(&name)?;
    send_entry(&parent, &name, &root.join(path), output, 0, progress)?;
    output.write_all(b"!")?;
    output.flush()
}

fn send_entry(
    parent: &OwnedFd,
    name: &OsStr,
    path: &Path,
    output: &mut impl Write,
    depth: usize,
    progress: &mut impl FnMut(usize),
) -> io::Result<()> {
    check_depth(depth)?;
    match Source::open(parent, name, path).map_err(io::Error::other)? {
        Source::File { handle, mode } => {
            output.write_all(b"F")?;
            write_mode(output, mode)?;
            let mut reader = std::fs::File::from(handle);
            let mut bytes = vec![0; CHUNK];
            loop {
                let read = reader.read(&mut bytes)?;
                write_bytes(output, &bytes[..read])?;
                if read == 0 {
                    break;
                }
                progress(read);
            }
        }
        Source::Link(target) => {
            output.write_all(b"L")?;
            write_bytes(output, target.as_bytes())?;
        }
        Source::Directory { handle, mode } => {
            output.write_all(b"D")?;
            write_mode(output, mode)?;
            for entry in fs::Dir::read_from(&handle)? {
                let entry = entry?;
                let child = OsStr::from_bytes(entry.file_name().to_bytes());
                if matches!(child.as_bytes(), b"." | b"..") {
                    continue;
                }
                component(child)?;
                output.write_all(b"+")?;
                write_name(output, child)?;
                send_entry(
                    &handle,
                    child,
                    &path.join(child),
                    output,
                    depth + 1,
                    progress,
                )?;
            }
            output.write_all(b"-")?;
        }
    }
    Ok(())
}

fn write_mode(output: &mut impl Write, mode: Mode) -> io::Result<()> {
    let bits = u64::from(mode.bits()) & 0o777;
    output.write_all(&(bits as u32).to_be_bytes())
}

fn read_mode(input: &mut impl Read) -> io::Result<Mode> {
    Ok(Mode::from_raw_mode(
        (u64::from(number(input)?) & 0o777) as _,
    ))
}

fn receive_entry(
    parent: &OwnedFd,
    name: &OsStr,
    input: &mut impl Read,
    depth: usize,
    restricted: &mut Vec<OwnedFd>,
    progress: &mut impl FnMut(usize),
) -> io::Result<bool> {
    check_depth(depth)?;
    match tag(input)? {
        b'F' => {
            let mode = read_mode(input)?;
            let fd = fs::openat(
                parent,
                name,
                OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::WRONLY,
                Mode::RUSR | Mode::WUSR,
            )?;
            let mut file = std::fs::File::from(fd);
            let mut bytes = vec![0; CHUNK];
            loop {
                let count = number(input)? as usize;
                if count == 0 {
                    break;
                }
                let chunk = bytes
                    .get_mut(..count)
                    .ok_or_else(|| invalid("oversized file transfer chunk"))?;
                input.read_exact(chunk)?;
                file.write_all(chunk)?;
                progress(count);
            }
            fs::fchmod(&file, mode)?;
            Ok(false)
        }
        b'L' => {
            let target = read_name(input)?;
            fs::symlinkat(target.as_os_str(), parent, name)?;
            Ok(false)
        }
        b'D' => {
            let mode = read_mode(input)?;
            fs::mkdirat(parent, name, Mode::RWXU)?;
            let dir = fs::openat(parent, name, DIRECTORY_FLAGS, Mode::empty())?;
            loop {
                match tag(input)? {
                    b'-' => break,
                    b'+' => {
                        let child = read_name(input)?;
                        component(&child)?;
                        receive_entry(&dir, &child, input, depth + 1, restricted, progress)?;
                    }
                    _ => return Err(invalid("invalid directory record")),
                }
            }
            fs::fchmod(&dir, mode)?;
            if !mode.contains(Mode::RWXU) {
                restricted.push(dir);
            }
            Ok(true)
        }
        _ => Err(invalid("invalid entry type")),
    }
}

pub(crate) fn receive(
    root: &Path,
    directory: &Path,
    name: &OsStr,
    input: &mut impl Read,
    progress: &mut impl FnMut(usize),
) -> io::Result<PathBuf> {
    component(name)?;
    let parent = open_destination(&Host::Local, root, directory).map_err(io::Error::other)?;
    let copied = staged(
        &parent,
        &root.join(directory),
        name,
        std::convert::identity,
        || invalid("too many copies with the same name"),
        |stage, restricted| {
            let is_folder =
                receive_entry(stage, OsStr::new("entry"), input, 0, restricted, progress)?;
            if tag(input)? != b'!' {
                return Err(invalid("incomplete transfer"));
            }
            Ok(is_folder)
        },
    )?;
    Ok(directory.join(copied))
}

/// Fill one private entry, then publish it under the first free Finder name.
pub(super) fn staged<E>(
    parent: &OwnedFd,
    destination: &Path,
    name: &OsStr,
    io_error: impl Fn(io::Error) -> E,
    names_taken: impl FnOnce() -> E,
    fill: impl FnOnce(&OwnedFd, &mut Vec<OwnedFd>) -> Result<bool, E>,
) -> Result<OsString, E> {
    let staging = loop {
        let seq = SERIAL.fetch_add(1, Ordering::Relaxed);
        let staging = format!(".hive-write-transfer-{}-{seq}", std::process::id());
        match fs::mkdirat(parent, staging.as_str(), Mode::RWXU) {
            Ok(()) => break staging,
            Err(Errno::EXIST) => continue,
            Err(error) => return Err(io_error(error.into())),
        }
    };
    let mut restricted = Vec::new();
    let outcome = (|| {
        let stage = fs::openat(parent, staging.as_str(), DIRECTORY_FLAGS, Mode::empty())
            .map_err(|error| io_error(error.into()))?;
        let is_folder = fill(&stage, &mut restricted)?;
        for attempt in 0..MAX_ATTEMPTS {
            let candidate = copy_name(name, is_folder, attempt);
            match fs::renameat_with(
                &stage,
                "entry",
                parent,
                &candidate,
                fs::RenameFlags::NOREPLACE,
            ) {
                Ok(()) => return Ok(candidate),
                Err(Errno::EXIST | Errno::NOTEMPTY) => continue,
                Err(error) => return Err(io_error(error.into())),
            }
        }
        Err(names_taken())
    })();
    // On failure these directories are still ours, even if the source gave them mode 000.
    if outcome.is_err() {
        for dir in restricted {
            if let Err(error) = fs::fchmod(dir, Mode::RWXU) {
                tracing::warn!(%error, "could not restore staging permissions for cleanup");
            }
        }
    }
    if let Err(error) = remove(
        parent,
        OsStr::new(&staging),
        &destination.join(&staging),
        MAX_DEPTH + 1, // The private staging folder wraps the copied entry.
    ) {
        tracing::warn!(%error, "could not remove transfer staging directory");
    }
    outcome
}

pub(crate) fn copy_name(name: &OsStr, directory: bool, attempt: usize) -> OsString {
    if let Some(name) = name.to_str() {
        return paste_name(name, directory, attempt).into();
    }
    if attempt == 0 {
        return name.to_owned();
    }
    let bytes = name.as_bytes();
    let split = bytes
        .iter()
        .rposition(|b| *b == b'.')
        .filter(|&i| !directory && i > 0 && i + 1 < bytes.len())
        .unwrap_or(bytes.len());
    let mut result = bytes[..split].to_vec();
    result.extend_from_slice(paste_name("", true, attempt).as_bytes());
    result.extend_from_slice(&bytes[split..]);
    OsString::from_vec(result)
}
