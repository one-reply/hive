//! Streaming binary file and folder copies between the Mac and an SSH worktree.
use super::{install, protocol};
use crate::{
    command,
    files::{FileError, transfer},
    host::{Host, preamble},
};
use serde::{Deserialize, Serialize};
use std::{
    ffi::{OsStr, OsString},
    io::{self, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Serialize, Deserialize)]
enum Request {
    Upload {
        #[serde(with = "crate::path_encoding")]
        root: PathBuf,
        #[serde(with = "crate::path_encoding")]
        directory: PathBuf,
        #[serde(with = "crate::path_encoding")]
        name: PathBuf,
    },
    Download {
        #[serde(with = "crate::path_encoding")]
        root: PathBuf,
        #[serde(with = "crate::path_encoding")]
        path: PathBuf,
    },
}

/// Serve one streamed transfer over stdio in the versioned Linux helper.
pub fn serve(input: &mut impl Read, output: &mut impl Write) -> io::Result<()> {
    let request = protocol::read(input).map_err(io::Error::other)?;
    output.write_all(preamble::MARKER.as_bytes())?;
    output.flush()?;
    match request {
        Request::Upload {
            root,
            directory,
            name,
        } => {
            let item = transfer::receive(&root, &directory, name.as_os_str(), input, &mut |_| {})?;
            transfer::write_name(
                output,
                item.file_name()
                    .ok_or_else(|| io::Error::other("missing destination name"))?,
            )?;
        }
        Request::Download { root, path } => transfer::send(&root, &path, output, &mut |_| {})?,
    }
    output.flush()
}

fn entry_name(path: &Path) -> io::Result<&OsStr> {
    path.file_name()
        .ok_or_else(|| io::Error::other("select a file or folder to transfer"))
}

fn exchange<T: Send>(
    host: &Host,
    request: &Request,
    cancel: &command::Cancellation,
    work: impl FnOnce(
        &mut BufReader<std::os::unix::net::UnixStream>,
        &mut BufWriter<std::os::unix::net::UnixStream>,
    ) -> io::Result<T>
    + Send,
) -> io::Result<T> {
    install::ensure(host, cancel).map_err(io::Error::other)?;
    let cmd = host.command(
        "sh",
        &[
            "-c",
            concat!(
                "exec \"$HOME/.hive/bin/hive-remote-",
                env!("CARGO_PKG_VERSION"),
                "\" --transfer"
            ),
        ],
        None,
    );
    let request = protocol::encode(request).map_err(io::Error::other)?;
    command::exchange(cmd, cancel, Duration::from_secs(60 * 60), |stream| {
        let mut output = BufWriter::new(stream.try_clone()?);
        let mut input = BufReader::new(stream);
        output.write_all(&request)?;
        output.flush()?;
        if !preamble::skip(&mut input)? {
            return Err(io::Error::other("file transfer helper did not start"));
        }
        work(&mut input, &mut output)
    })
}

fn upload_entry(
    host: &Host,
    root: &Path,
    directory: &Path,
    source: &Path,
    cancel: &command::Cancellation,
    progress: &mut (impl FnMut(usize) + Send),
) -> io::Result<PathBuf> {
    if !source.is_absolute() {
        return Err(io::Error::other("Finder source must be an absolute path"));
    }
    let name = entry_name(source)?;
    let source_root = source
        .parent()
        .ok_or_else(|| io::Error::other("cannot transfer a volume"))?
        .canonicalize()?;
    let request = Request::Upload {
        root: root.into(),
        directory: directory.into(),
        name: name.into(),
    };
    let mut sent = false;
    let mut receipt = None;
    let result = exchange(host, &request, cancel, |input, output| {
        transfer::send(&source_root, Path::new(name), output, progress)?;
        sent = true;
        let actual = transfer::read_name(input)?;
        if !valid_receipt(name, &actual) {
            return Err(io::Error::other(
                "unexpected upload receipt; inspect the destination before retrying",
            ));
        }
        receipt = Some(directory.join(actual));
        Ok(())
    });
    if let Some(path) = receipt {
        return Ok(path);
    }
    let error = result
        .err()
        .unwrap_or_else(|| io::Error::other("missing upload receipt"));
    Err(if sent {
        io::Error::other(format!(
            "Upload outcome unknown. Refresh the destination before retrying. {error}"
        ))
    } else {
        error
    })
}

fn valid_receipt(name: &OsStr, actual: &OsString) -> bool {
    (0..1000).any(|attempt| {
        [false, true]
            .into_iter()
            .any(|folder| transfer::copy_name(name, folder, attempt) == *actual)
    })
}

/// Upload Finder paths, preserving prior successful entries when a later copy fails.
pub fn upload(
    host: &Host,
    root: &Path,
    directory: &Path,
    sources: &[PathBuf],
    cancel: &command::Cancellation,
    mut progress: impl FnMut(usize) + Send,
) -> Result<Vec<PathBuf>, FileError> {
    let mut created = Vec::new();
    for path in sources {
        match upload_entry(host, root, directory, path, cancel, &mut progress) {
            Ok(path) => created.push(path),
            Err(error) => {
                let error = crate::files::io_error("upload", path, error);
                return Err(if created.is_empty() {
                    error
                } else {
                    FileError::PartialPaste {
                        path: root.join(directory),
                        pasted: created.len(),
                        total: sources.len(),
                        source: Box::new(error),
                    }
                });
            }
        }
    }
    Ok(created)
}

/// Download the selected remote entry into a user-selected local destination without overwriting.
pub fn download(
    host: &Host,
    root: &Path,
    path: &Path,
    destination: &Path,
    cancel: &command::Cancellation,
    mut progress: impl FnMut(usize) + Send,
) -> Result<PathBuf, FileError> {
    let request = Request::Download {
        root: root.into(),
        path: path.into(),
    };
    let mut received = None;
    let result = exchange(host, &request, cancel, |input, _| {
        received = Some(transfer::receive(
            destination,
            Path::new(""),
            entry_name(path)?,
            input,
            &mut progress,
        )?);
        Ok(())
    });
    received.ok_or_else(|| {
        crate::files::io_error(
            "download",
            path,
            result
                .err()
                .unwrap_or_else(|| io::Error::other("missing download completion")),
        )
    })
}
