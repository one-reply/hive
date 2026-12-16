//! Decoded image previews for the original and modified sides of a single-file Git diff.
use super::{DiffSource, FileDiff, validate_path};
use crate::files::{
    FileError,
    images::{self, Decoded, Format, MAX_IMAGE_BYTES},
};
use crate::git::{GitError, READ_LIMIT, branches, bytes};
use crate::host::Host;
use std::path::Path;

/// One decoded side of a changed image file, independent of GPUI.
pub struct ImageSide {
    format: Format,
    byte_len: usize,
    decoded: Decoded,
}

impl ImageSide {
    /// Detected image codec or SVG format.
    pub fn format(&self) -> Format {
        self.format
    }

    /// Compressed or SVG source size in bytes.
    pub fn byte_len(&self) -> usize {
        self.byte_len
    }

    /// Decoded frame dimensions in pixels.
    pub fn dimensions(&self) -> (u32, u32) {
        self.decoded.dimensions()
    }

    /// Whether external, nested, or oversized SVG resources were skipped.
    pub fn omitted_resources(&self) -> bool {
        self.decoded.omitted_resources()
    }

    /// Consume the side and return its decoded frame.
    pub fn into_decoded(self) -> Decoded {
        self.decoded
    }
}

/// Outcome of loading and decoding one present side of an image diff.
pub type ImageSideOutcome = Result<ImageSide, String>;

/// Visual preview of the original and modified versions of a changed image file.
pub struct ImageDiff {
    original: Option<ImageSideOutcome>,
    modified: Option<ImageSideOutcome>,
    identical: bool,
}

impl ImageDiff {
    /// The before-change image, when that side existed as a regular image file and content changed.
    pub fn original(&self) -> Option<&ImageSideOutcome> {
        self.original.as_ref()
    }

    /// The after-change image, when that side exists as a regular image file.
    pub fn modified(&self) -> Option<&ImageSideOutcome> {
        self.modified.as_ref()
    }

    /// Whether both sides exist with identical bytes, as in a pure rename, copy, or mode change.
    pub fn is_identical(&self) -> bool {
        self.identical
    }

    /// Consume the diff into `(original, modified)` sides.
    pub fn into_sides(self) -> (Option<ImageSideOutcome>, Option<ImageSideOutcome>) {
        (self.original, self.modified)
    }
}

/// Blocking: read and decode image sides for `diff`, returning `None` for non-image files,
/// symbolic links, submodules, empty diffs, and multi-file or combined patches.
pub fn read_images(
    host: &Host,
    cwd: &Path,
    path: &str,
    source: &DiffSource,
    old_path: Option<&str>,
    diff: &FileDiff,
    svg_viewport: (u32, u32),
) -> Option<ImageDiff> {
    validate_path(path).ok()?;
    if let Some(old) = old_path {
        validate_path(old).ok()?;
    }
    let header = parse_header(diff.patch())?;
    let header_old = header.renamed_from.as_deref();
    if let Some(old) = header_old {
        validate_path(old).ok()?;
    }
    let orig_path = (!header.added).then(|| old_path.or(header_old).unwrap_or(path));
    let mod_path = (!header.deleted).then_some(path);
    let orig_format = orig_path
        .filter(|_| header.old_mode.is_none_or(is_regular_mode))
        .and_then(|p| images::format(Path::new(p)));
    let mod_format = mod_path
        .filter(|_| header.new_mode.is_none_or(is_regular_mode))
        .and_then(|p| images::format(Path::new(p)));
    if orig_format.is_none() && mod_format.is_none() {
        return None;
    }

    if !header.added && !header.deleted && header.oids.is_none() {
        return read_identical(
            host,
            cwd,
            path,
            orig_path,
            source,
            header.new_mode,
            orig_format,
            mod_format,
            svg_viewport,
        );
    }

    let (old_oid, new_oid) = header.oids.unwrap_or((None, None));
    let original = orig_format.zip(orig_path).and_then(|(format, side_path)| {
        let oid = old_oid?;
        Some(
            read_git_blob(host, cwd, side_path, oid)
                .and_then(|raw| decode_side(side_path, format, raw, svg_viewport)),
        )
    });
    let modified = mod_format.zip(mod_path).and_then(|(format, side_path)| {
        let raw = match source {
            DiffSource::WorkingTree | DiffSource::Untracked => {
                read_working_blob(host, cwd, side_path).map_err(|e| format_file_error(side_path, e))
            }
            DiffSource::Staged | DiffSource::Commit(_) | DiffSource::Compare(_) => {
                read_git_blob(host, cwd, side_path, new_oid?)
            }
        };
        Some(raw.and_then(|bytes| decode_side(side_path, format, bytes, svg_viewport)))
    });
    if original.is_none() && modified.is_none() {
        return None;
    }
    Some(ImageDiff {
        original,
        modified,
        identical: false,
    })
}

#[allow(clippy::too_many_arguments)]
fn read_identical(
    host: &Host,
    cwd: &Path,
    path: &str,
    orig_path: Option<&str>,
    source: &DiffSource,
    new_mode: Option<&str>,
    orig_format: Option<Format>,
    mod_format: Option<Format>,
    svg_viewport: (u32, u32),
) -> Option<ImageDiff> {
    let format = mod_format.or(orig_format)?;
    let display_path = if mod_format.is_some() {
        path
    } else {
        orig_path.unwrap_or(path)
    };
    let raw = match source {
        DiffSource::WorkingTree | DiffSource::Untracked => {
            match read_working_blob(host, cwd, path) {
                Ok(raw) => Ok(raw),
                Err(error) if new_mode.is_none() && is_non_regular_file_error(&error) => {
                    return None;
                }
                Err(error) => Err(format_file_error(display_path, error)),
            }
        }
        DiffSource::Staged => match if new_mode.is_some() {
            Ok(Some(format!(":0:{path}")))
        } else {
            staged_regular_blob(host, cwd, path)
        } {
            Ok(Some(spec)) => read_git_blob(host, cwd, display_path, &spec),
            Ok(None) => return None,
            Err(error) => Err(error),
        },
        DiffSource::Commit(commit) => match tree_regular_blob(host, cwd, commit, path) {
            Ok(Some(oid)) => read_git_blob(host, cwd, display_path, &oid),
            Ok(None) => return None,
            Err(error) => Err(error),
        },
        DiffSource::Compare(_) => match tree_regular_blob(host, cwd, "HEAD", path) {
            Ok(Some(oid)) => read_git_blob(host, cwd, display_path, &oid),
            Ok(None) => return None,
            Err(error) => Err(error),
        },
    };
    let side = raw.and_then(|bytes| decode_side(display_path, format, bytes, svg_viewport));
    if orig_format == mod_format {
        Some(ImageDiff {
            original: None,
            modified: Some(side),
            identical: true,
        })
    } else if mod_format.is_some() {
        Some(ImageDiff {
            original: None,
            modified: Some(side),
            identical: false,
        })
    } else {
        Some(ImageDiff {
            original: Some(side),
            modified: None,
            identical: false,
        })
    }
}

struct PatchHeader<'a> {
    added: bool,
    deleted: bool,
    old_mode: Option<&'a str>,
    new_mode: Option<&'a str>,
    renamed_from: Option<String>,
    oids: Option<(Option<&'a str>, Option<&'a str>)>,
}

fn parse_header(patch: &str) -> Option<PatchHeader<'_>> {
    if patch.trim().is_empty()
        || patch.starts_with("diff --cc ")
        || patch.starts_with("diff --combined ")
    {
        return None;
    }
    let mut files = 0usize;
    let mut header = PatchHeader {
        added: false,
        deleted: false,
        old_mode: None,
        new_mode: None,
        renamed_from: None,
        oids: None,
    };
    for line in patch.lines() {
        if line.starts_with("diff --git ") {
            files += 1;
            if files > 1 {
                return None;
            }
            continue;
        }
        if line.starts_with("@@ ") {
            break;
        }
        if let Some(mode) = line.strip_prefix("new file mode ") {
            header.added = true;
            header.new_mode = Some(mode.trim());
        } else if let Some(mode) = line.strip_prefix("deleted file mode ") {
            header.deleted = true;
            header.old_mode = Some(mode.trim());
        } else if let Some(mode) = line.strip_prefix("old mode ") {
            header.old_mode = Some(mode.trim());
        } else if let Some(mode) = line.strip_prefix("new mode ") {
            header.new_mode = Some(mode.trim());
        } else if let Some(from) = line
            .strip_prefix("rename from ")
            .or_else(|| line.strip_prefix("copy from "))
        {
            header.renamed_from = unquote_git_path(from);
        } else if let Some(rest) = line.strip_prefix("index ") {
            let mut parts = rest.split_whitespace();
            let (old_raw, new_raw) = parts.next()?.split_once("..")?;
            if let Some(mode) = parts.next() {
                if !header.added && header.old_mode.is_none() {
                    header.old_mode = Some(mode);
                }
                if !header.deleted && header.new_mode.is_none() {
                    header.new_mode = Some(mode);
                }
            }
            header.oids = Some((non_zero_oid(old_raw), non_zero_oid(new_raw)));
        }
    }
    (files == 1).then_some(header)
}

fn is_regular_mode(mode: &str) -> bool {
    matches!(mode, "100644" | "100755")
}

fn non_zero_oid(value: &str) -> Option<&str> {
    (matches!(value.len(), 40 | 64)
        && value.bytes().all(|byte| byte.is_ascii_hexdigit())
        && value.bytes().any(|byte| byte != b'0'))
    .then_some(value)
}

fn decode_side(
    display_path: &str,
    format: Format,
    bytes: Vec<u8>,
    svg_viewport: (u32, u32),
) -> Result<ImageSide, String> {
    let byte_len = bytes.len();
    let decoded = images::decode(Path::new(display_path), format, &bytes, svg_viewport)
        .map_err(|error| error.to_string())?;
    Ok(ImageSide {
        format,
        byte_len,
        decoded,
    })
}

fn read_git_blob(
    host: &Host,
    cwd: &Path,
    display_path: &str,
    spec: &str,
) -> Result<Vec<u8>, String> {
    bytes(
        host,
        cwd,
        &["cat-file", "blob", spec],
        None,
        MAX_IMAGE_BYTES,
        false,
    )
    .map_err(|error| match error {
        GitError::TooLarge(_) => {
            format!("Cannot preview {display_path}: images larger than 20 MiB are not supported")
        }
        other => format!("Cannot preview {display_path}: {other}"),
    })
}

fn read_working_blob(host: &Host, cwd: &Path, path: &str) -> Result<Vec<u8>, FileError> {
    images::read(host, cwd, Path::new(path))
}

fn format_file_error(display_path: &str, error: FileError) -> String {
    match error {
        FileError::Unsupported { reason, .. } => format!("Cannot preview {display_path}: {reason}"),
        other => other.to_string(),
    }
}

fn is_non_regular_file_error(error: &FileError) -> bool {
    matches!(
        error,
        FileError::Unsupported {
            reason: "symbolic links are not editable" | "only regular files are supported",
            ..
        }
    )
}

fn staged_regular_blob(host: &Host, cwd: &Path, path: &str) -> Result<Option<String>, String> {
    let raw = bytes(
        host,
        cwd,
        &[
            "--literal-pathspecs",
            "ls-files",
            "--stage",
            "-z",
            "--",
            path,
        ],
        None,
        READ_LIMIT,
        false,
    )
    .map_err(|error| format!("Cannot preview {path}: {error}"))?;
    let record = raw.split(|byte| *byte == 0).next().unwrap_or_default();
    let header = std::str::from_utf8(record)
        .ok()
        .and_then(|text| text.split('\t').next())
        .unwrap_or_default();
    let mut fields = header.split_whitespace();
    let (Some(mode), Some(oid)) = (fields.next(), fields.next()) else {
        return Ok(None);
    };
    Ok(is_regular_mode(mode).then(|| oid.to_owned()))
}

fn tree_regular_blob(
    host: &Host,
    cwd: &Path,
    revision: &str,
    path: &str,
) -> Result<Option<String>, String> {
    let tree = branches::resolve(host, cwd, revision)
        .map_err(|error| format!("Cannot preview {path}: {error}"))?;
    let raw = bytes(
        host,
        cwd,
        &["--literal-pathspecs", "ls-tree", "-z", &tree, "--", path],
        None,
        READ_LIMIT,
        false,
    )
    .map_err(|error| format!("Cannot preview {path}: {error}"))?;
    let record = raw.split(|byte| *byte == 0).next().unwrap_or_default();
    let header = std::str::from_utf8(record)
        .ok()
        .and_then(|text| text.split('\t').next())
        .unwrap_or_default();
    let mut fields = header.split_whitespace();
    let (Some(mode), Some(_kind), Some(oid)) = (fields.next(), fields.next(), fields.next()) else {
        return Ok(None);
    };
    Ok(is_regular_mode(mode).then(|| oid.to_owned()))
}

fn unquote_git_path(value: &str) -> Option<String> {
    if !value.starts_with('"') {
        return Some(value.to_owned());
    }
    let inner = value.strip_prefix('"')?.strip_suffix('"')?.as_bytes();
    let mut out = Vec::with_capacity(inner.len());
    let mut ix = 0;
    while ix < inner.len() {
        if inner[ix] != b'\\' {
            out.push(inner[ix]);
            ix += 1;
            continue;
        }
        ix += 1;
        let escaped = *inner.get(ix)?;
        match escaped {
            b'0'..=b'7' => {
                let mut byte = 0u16;
                let mut digits = 0;
                while digits < 3 && inner.get(ix).is_some_and(|b| (b'0'..=b'7').contains(b)) {
                    byte = byte * 8 + u16::from(inner[ix] - b'0');
                    ix += 1;
                    digits += 1;
                }
                out.push(u8::try_from(byte).ok()?);
            }
            b'n' => {
                out.push(b'\n');
                ix += 1;
            }
            b't' => {
                out.push(b'\t');
                ix += 1;
            }
            b'r' => {
                out.push(b'\r');
                ix += 1;
            }
            b'a' | b'b' | b'f' | b'v' => {
                out.push(match escaped {
                    b'a' => 7,
                    b'b' => 8,
                    b'f' => 12,
                    _ => 11,
                });
                ix += 1;
            }
            b'"' | b'\\' => {
                out.push(escaped);
                ix += 1;
            }
            _ => return None,
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{diff, testing};
    use std::{fs, path::PathBuf};

    const VIEWPORT: (u32, u32) = (640, 480);

    struct Fixture(PathBuf);
    impl Fixture {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("hive-diff-img-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            testing::init(&dir);
            Self(dir)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        let image = ::image::RgbaImage::from_pixel(width, height, ::image::Rgba(rgba));
        let mut cursor = std::io::Cursor::new(Vec::new());
        ::image::DynamicImage::ImageRgba8(image)
            .write_to(&mut cursor, ::image::ImageFormat::Png)
            .unwrap();
        cursor.into_inner()
    }

    fn load(
        repo: &Path,
        path: &str,
        source: &DiffSource,
        old_path: Option<&str>,
    ) -> Option<ImageDiff> {
        let patch = diff::read(&Host::Local, repo, path, source, old_path).unwrap();
        read_images(&Host::Local, repo, path, source, old_path, &patch, VIEWPORT)
    }

    #[test]
    fn untracked_working_tree_and_staged_rasters_decode_their_present_sides() {
        let fixture = Fixture::new("lifecycle");
        let repo = &fixture.0;
        let small = png(12, 8, [20, 120, 220, 255]);
        let large = png(24, 16, [220, 80, 40, 180]);

        fs::write(repo.join("gift.png"), &small).unwrap();
        let untracked = load(repo, "gift.png", &DiffSource::Untracked, None).unwrap();
        assert!(untracked.original().is_none() && !untracked.is_identical());
        assert_eq!(
            untracked.modified().unwrap().as_ref().unwrap().dimensions(),
            (12, 8)
        );

        // Intent-to-add keeps an empty index entry; the diff still shows only the added image.
        testing::run(repo, &["add", "-N", "gift.png"]);
        let intent = load(repo, "gift.png", &DiffSource::WorkingTree, None).unwrap();
        assert!(intent.original().is_none());
        assert_eq!(
            intent.modified().unwrap().as_ref().unwrap().dimensions(),
            (12, 8)
        );

        testing::run(repo, &["add", "gift.png"]);
        let staged_add = load(repo, "gift.png", &DiffSource::Staged, None).unwrap();
        assert!(staged_add.original().is_none());
        assert_eq!(
            staged_add
                .modified()
                .unwrap()
                .as_ref()
                .unwrap()
                .dimensions(),
            (12, 8)
        );

        testing::run(repo, &["commit", "-qm", "add gift"]);
        fs::write(repo.join("gift.png"), &large).unwrap();
        let modified = load(repo, "gift.png", &DiffSource::WorkingTree, None).unwrap();
        assert_eq!(
            modified.original().unwrap().as_ref().unwrap().dimensions(),
            (12, 8)
        );
        assert_eq!(
            modified.modified().unwrap().as_ref().unwrap().dimensions(),
            (24, 16)
        );

        testing::run(repo, &["add", "gift.png"]);
        let staged_mod = load(repo, "gift.png", &DiffSource::Staged, None).unwrap();
        assert_eq!(
            staged_mod
                .original()
                .unwrap()
                .as_ref()
                .unwrap()
                .dimensions(),
            (12, 8)
        );
        assert_eq!(
            staged_mod
                .modified()
                .unwrap()
                .as_ref()
                .unwrap()
                .dimensions(),
            (24, 16)
        );

        fs::remove_file(repo.join("gift.png")).unwrap();
        let deleted = load(repo, "gift.png", &DiffSource::WorkingTree, None).unwrap();
        assert_eq!(
            deleted.original().unwrap().as_ref().unwrap().dimensions(),
            (24, 16)
        );
        assert!(deleted.modified().is_none());
    }

    #[test]
    fn commit_compare_and_pure_renames_read_historical_blobs() {
        let fixture = Fixture::new("history");
        let repo = &fixture.0;
        fs::write(repo.join("icon.png"), png(10, 10, [0, 0, 0, 255])).unwrap();
        testing::run(repo, &["add", "icon.png"]);
        testing::run(repo, &["commit", "-qm", "root"]);
        let root_oid = testing::run(repo, &["rev-parse", "HEAD"]);

        let root_diff = load(repo, "icon.png", &DiffSource::Commit(root_oid), None).unwrap();
        assert!(root_diff.original().is_none());
        assert_eq!(
            root_diff.modified().unwrap().as_ref().unwrap().dimensions(),
            (10, 10)
        );

        testing::run(repo, &["checkout", "-qb", "feature"]);
        fs::write(repo.join("icon.png"), png(20, 30, [255, 255, 255, 255])).unwrap();
        testing::run(repo, &["commit", "-qam", "resize"]);
        let resize_oid = testing::run(repo, &["rev-parse", "HEAD"]);

        for source in [
            DiffSource::Commit(resize_oid),
            DiffSource::Compare("main".into()),
        ] {
            let compared = load(repo, "icon.png", &source, None).unwrap();
            assert_eq!(
                compared.original().unwrap().as_ref().unwrap().dimensions(),
                (10, 10)
            );
            assert_eq!(
                compared.modified().unwrap().as_ref().unwrap().dimensions(),
                (20, 30)
            );
        }

        testing::run(repo, &["mv", "icon.png", "renamed.png"]);
        let staged_rename =
            load(repo, "renamed.png", &DiffSource::Staged, Some("icon.png")).unwrap();
        assert!(staged_rename.is_identical() && staged_rename.original().is_none());
        assert_eq!(
            staged_rename
                .modified()
                .unwrap()
                .as_ref()
                .unwrap()
                .dimensions(),
            (20, 30)
        );
    }

    #[test]
    fn svg_diffs_render_both_versions_while_keeping_textual_hunks() {
        let fixture = Fixture::new("svg");
        let repo = &fixture.0;
        fs::write(
            repo.join("badge.svg"),
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="red"/></svg>"#,
        )
        .unwrap();
        testing::run(repo, &["add", "badge.svg"]);
        testing::run(repo, &["commit", "-qm", "svg"]);
        fs::write(
            repo.join("badge.svg"),
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="16"><rect width="32" height="16" fill="green"/></svg>"#,
        )
        .unwrap();

        let patch = diff::read(
            &Host::Local,
            repo,
            "badge.svg",
            &DiffSource::WorkingTree,
            None,
        )
        .unwrap();
        assert!(!patch.hunks().is_empty());
        let rendered = read_images(
            &Host::Local,
            repo,
            "badge.svg",
            &DiffSource::WorkingTree,
            None,
            &patch,
            (320, 160),
        )
        .unwrap();
        assert_eq!(
            rendered.original().unwrap().as_ref().unwrap().format(),
            Format::Svg
        );
        assert_eq!(
            rendered.modified().unwrap().as_ref().unwrap().format(),
            Format::Svg
        );
    }

    #[test]
    fn symlinks_and_corrupted_images_degrade_safely() {
        let fixture = Fixture::new("degrade");
        let repo = &fixture.0;

        // A symbolic link with an image extension is not a regular image file.
        std::os::unix::fs::symlink("target.png", repo.join("link.png")).unwrap();
        testing::run(repo, &["add", "link.png"]);
        assert!(load(repo, "link.png", &DiffSource::Staged, None).is_none());
        testing::run(repo, &["commit", "-qm", "symlink"]);
        testing::run(repo, &["mv", "link.png", "moved-link.png"]);
        assert!(
            load(
                repo,
                "moved-link.png",
                &DiffSource::Staged,
                Some("link.png")
            )
            .is_none()
        );

        // A valid original paired with a broken replacement preserves the valid side and reports the broken one.
        fs::write(repo.join("broken.png"), png(8, 8, [1, 2, 3, 255])).unwrap();
        testing::run(repo, &["add", "broken.png"]);
        testing::run(repo, &["commit", "-qm", "valid"]);
        fs::write(repo.join("broken.png"), b"not\0a valid png").unwrap();
        let partial = load(repo, "broken.png", &DiffSource::WorkingTree, None).unwrap();
        assert_eq!(
            partial.original().unwrap().as_ref().unwrap().dimensions(),
            (8, 8)
        );
        let error = partial.modified().unwrap().as_ref().err().unwrap();
        assert!(error.contains("Cannot preview broken.png"), "{error}");
    }
}
