//! Safe terminal paste text and file references; clipboard images become private temporary PNGs.

use super::TermMode;
use crate::host::quote;
use image::ImageFormat;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_IMAGE: AtomicU64 = AtomicU64::new(0);

/// A clipboard image could not be decoded, saved, or safely referenced in a terminal.
#[derive(Debug, thiserror::Error)]
pub enum PasteError {
    /// A file drop contains no paths to insert.
    #[error("no files selected for insertion")]
    EmptySelection,
    /// The clipboard bytes are not a valid supported image.
    #[error("could not decode clipboard image: {0}")]
    Decode(#[from] image::ImageError),
    /// Only screenshot and common photo formats are accepted.
    #[error("unsupported clipboard image format; use PNG, JPEG, or TIFF")]
    UnsupportedFormat,
    /// A path is not valid for the requested reference, UTF-8, or free of control characters.
    #[error("cannot paste this file path: {0}")]
    InvalidPath(PathBuf),
    /// An image could not be encoded to the destination file.
    #[error("could not encode clipboard image at {path}: {source}")]
    Encode {
        /// Destination PNG path.
        path: PathBuf,
        /// Encoder failure.
        #[source]
        source: image::ImageError,
    },
    /// A filesystem operation failed.
    #[error("could not {operation} clipboard image at {path}: {source}")]
    Io {
        /// Failed filesystem operation.
        operation: &'static str,
        /// Affected PNG path.
        path: PathBuf,
        /// Underlying filesystem failure.
        #[source]
        source: io::Error,
    },
}

/// Decode PNG/JPEG/TIFF within the image preview limits and save a unique temporary PNG.
///
/// This blocks and must run off the UI thread. Files survive the terminal session;
/// the operating system may remove them when it cleans its temporary directory.
pub fn save_image(bytes: &[u8]) -> Result<PathBuf, PasteError> {
    save_image_in(bytes, &std::env::temp_dir())
}

/// [`save_image`] into a folder of the caller's choosing, which must exist.
pub(crate) fn save_image_in(bytes: &[u8], directory: &Path) -> Result<PathBuf, PasteError> {
    let format = image::guess_format(bytes)?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Tiff
    ) {
        return Err(PasteError::UnsupportedFormat);
    }
    let image = crate::files::images::raster(bytes, format)?;
    let (path, file) = create_image_file(directory)?;
    let result = (|| {
        let mut writer = BufWriter::new(file);
        image
            .write_to(&mut writer, ImageFormat::Png)
            .map_err(|source| PasteError::Encode {
                path: path.clone(),
                source,
            })?;
        writer.flush().map_err(|source| PasteError::Io {
            operation: "flush",
            path: path.clone(),
            source,
        })
    })();
    if let Err(error) = result {
        if let Err(cleanup) = fs::remove_file(&path) {
            tracing::warn!(?path, %cleanup, "could not remove incomplete clipboard image");
        }
        return Err(error);
    }
    Ok(path)
}

fn create_image_file(directory: &Path) -> Result<(PathBuf, File), PasteError> {
    loop {
        let sequence = NEXT_IMAGE.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!(
            "hive-clipboard-{}-{sequence}.png",
            std::process::id()
        ));
        quoted_path(&path)?;
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(source) => {
                return Err(PasteError::Io {
                    operation: "create",
                    path,
                    source,
                });
            }
        }
    }
}

/// Quote one absolute path for shell input without allowing terminal control characters.
pub fn quoted_path(path: &Path) -> Result<String, PasteError> {
    if !path.is_absolute() {
        return Err(PasteError::InvalidPath(path.to_path_buf()));
    }
    Ok(quote(path_text(path)?))
}

/// Quote a worktree-relative file for a terminal's current directory, without a submit key.
///
/// `root` and `directory` must be absolute without parent components; `path` must contain
/// only normal relative components. This is lexical and performs no filesystem access.
pub fn file_reference(root: &Path, path: &Path, directory: &Path) -> Result<String, PasteError> {
    let relative = relative_path(root, path, directory)?;
    let text = path_text(&relative)?;
    Ok(quote(&if text.starts_with('-') {
        format!("./{text}")
    } else {
        text.to_owned()
    }))
}

/// The worktree-relative `path` as seen from `directory`, under the rules of
/// [`file_reference`], unquoted.
pub(crate) fn relative_path(
    root: &Path,
    path: &Path,
    directory: &Path,
) -> Result<PathBuf, PasteError> {
    for absolute in [root, directory] {
        path_text(absolute)?;
        if !absolute.is_absolute()
            || absolute
                .components()
                .any(|part| part == Component::ParentDir)
        {
            return Err(PasteError::InvalidPath(absolute.to_path_buf()));
        }
    }
    path_text(path)?;
    if path.as_os_str().is_empty()
        || !path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(PasteError::InvalidPath(path.to_path_buf()));
    }
    let absolute = root.join(path);
    let source: Vec<_> = absolute.components().collect();
    let destination: Vec<_> = directory.components().collect();
    let common = source
        .iter()
        .zip(&destination)
        .take_while(|(a, b)| a == b)
        .count();
    let mut relative = PathBuf::new();
    for _ in common..destination.len() {
        relative.push("..");
    }
    for part in &source[common..] {
        relative.push(part.as_os_str());
    }
    if relative.as_os_str().is_empty() {
        relative.push(".");
    }
    Ok(relative)
}

/// Build one paste block in input order, quoting every path and adding a trailing space.
///
/// An empty selection or any invalid path rejects the entire block before any input is sent.
pub fn file_references(
    root: &Path,
    paths: &[PathBuf],
    directory: &Path,
) -> Result<String, PasteError> {
    paste_block(paths, |path| file_reference(root, path, directory))
}

/// Quote absolute paths copied in another app (Finder) as one paste block with a trailing
/// space, so an agent CLI attaches the files instead of receiving bare file names.
///
/// An empty selection or any invalid path rejects the entire block before any input is sent.
pub fn quoted_paths(paths: &[PathBuf]) -> Result<String, PasteError> {
    paste_block(paths, quoted_path)
}

/// Quote worktree-relative files as absolute paths, for a terminal outside that worktree.
///
/// `root` must be absolute; every path must contain only normal relative components. An empty
/// selection or any invalid path rejects the entire block before any input is sent.
pub fn absolute_references(root: &Path, paths: &[PathBuf]) -> Result<String, PasteError> {
    paste_block(paths, |path| {
        if !path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        {
            return Err(PasteError::InvalidPath(path.to_path_buf()));
        }
        quoted_path(&root.join(path))
    })
}

fn paste_block(
    paths: &[PathBuf],
    quote: impl Fn(&Path) -> Result<String, PasteError>,
) -> Result<String, PasteError> {
    if paths.is_empty() {
        return Err(PasteError::EmptySelection);
    }
    let quoted = paths
        .iter()
        .map(|path| quote(path))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(format!("{} ", quoted.join(" ")))
}

pub(crate) fn path_text(path: &Path) -> Result<&str, PasteError> {
    path.to_str()
        .filter(|text| !text.chars().any(char::is_control))
        .ok_or_else(|| PasteError::InvalidPath(path.to_path_buf()))
}

/// Encode text using the terminal's paste mode, without adding a submit key.
///
/// Bracketed text loses ESC and ETX: an ESC could spell the end-of-paste marker and turn the
/// rest of the clipboard into keystrokes, and some shells end a paste on ETX.
pub fn text_bytes(text: &str, mode: TermMode) -> Vec<u8> {
    if mode.contains(TermMode::BRACKETED_PASTE) {
        let text = text.replace(['\x1b', '\x03'], "");
        let mut bytes = Vec::with_capacity(text.len() + 12);
        bytes.extend_from_slice(b"\x1b[200~");
        bytes.extend_from_slice(text.as_bytes());
        bytes.extend_from_slice(b"\x1b[201~");
        bytes
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

#[cfg(test)]
mod tests;
