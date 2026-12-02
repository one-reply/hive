//! Where a link or an image in a Markdown file of a worktree points.
//!
//! The editor's Markdown preview hands every clicked link and every image to [`destination`]
//! instead of letting the renderer open it: a document from the repository is untrusted, and
//! the renderer would pass any scheme (`file:`, `javascript:`, an app's own) to the system.

use std::path::{Component, Path, PathBuf};

/// What a Markdown target refers to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    /// An `http://` or `https://` address, to open in the browser.
    Web,
    /// A file of the same worktree, relative to its root.
    Worktree(PathBuf),
    /// Anything else: another scheme, a bare `#heading`, a path leaving the worktree.
    Unsupported,
}

/// Whether the editor previews `path` as Markdown: `.md` or `.markdown`, in any case.
pub fn is_markdown(path: &Path) -> bool {
    matches!(
        super::lowercase_extension(path).as_deref(),
        Some("md" | "markdown")
    )
}

/// Classifies `target`, a link or image address written in the Markdown file `document`
/// (relative to the worktree root). A relative address resolves against the file's folder,
/// one starting with `/` against the worktree root; `#fragment` and `?query` are dropped.
pub fn destination(target: &str, document: &Path) -> Destination {
    let target = target.trim();
    let lower = target.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Destination::Web;
    }
    let path = target
        .split(['#', '?'])
        .next()
        .expect("split yields at least one part");
    if path.is_empty() || has_scheme(path) {
        return Destination::Unsupported;
    }
    let decoded = percent_decode(path);
    let (base, relative) = match decoded.strip_prefix('/') {
        Some(rooted) => (Path::new(""), rooted),
        None => (document.parent().unwrap_or(Path::new("")), decoded.as_str()),
    };
    normalize(&base.join(relative)).map_or(Destination::Unsupported, Destination::Worktree)
}

/// `mailto:x`, `file:///x`, `vscode://x`: a scheme is letters, digits, `+`, `-` or `.` after a
/// letter, then `:`, all before the first `/`.
fn has_scheme(path: &str) -> bool {
    let Some((scheme, _)) = path.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// `%20` and friends decoded; text whose decoded bytes are not UTF-8 stays as written.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let escaped = (bytes[index] == b'%')
            .then(|| text.get(index + 1..index + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match escaped {
            Some(byte) => {
                decoded.push(byte);
                index += 3;
            }
            None => {
                decoded.push(bytes[index]);
                index += 1;
            }
        }
    }
    String::from_utf8(decoded).unwrap_or_else(|_| text.to_owned())
}

/// `path` with `.` and `..` folded away; `None` when `..` climbs above the worktree root or
/// nothing is left.
fn normalize(path: &Path) -> Option<PathBuf> {
    let mut parts: Vec<&std::ffi::OsStr> = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => parts.push(part),
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    (!parts.is_empty()).then(|| parts.iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worktree(path: &str) -> Destination {
        Destination::Worktree(PathBuf::from(path))
    }

    #[test]
    fn markdown_files_are_recognized_by_extension_in_any_case() {
        assert!(is_markdown(Path::new("README.md")));
        assert!(is_markdown(Path::new("docs/Guide.MARKDOWN")));
        assert!(!is_markdown(Path::new("notes.mdx")));
        assert!(!is_markdown(Path::new("md")));
    }

    #[test]
    fn web_addresses_open_in_the_browser_whatever_their_case() {
        let doc = Path::new("docs/guide.md");
        assert_eq!(destination("https://example.com/a", doc), Destination::Web);
        assert_eq!(destination(" HTTP://example.com ", doc), Destination::Web);
    }

    #[test]
    fn relative_paths_resolve_against_the_document_folder() {
        let doc = Path::new("docs/guide.md");
        assert_eq!(destination("setup.md", doc), worktree("docs/setup.md"));
        assert_eq!(destination("./img/a.png", doc), worktree("docs/img/a.png"));
        assert_eq!(destination("../README.md", doc), worktree("README.md"));
        assert_eq!(
            destination("README.md", Path::new("README.md")),
            worktree("README.md")
        );
    }

    #[test]
    fn rooted_paths_resolve_against_the_worktree_root() {
        assert_eq!(
            destination("/crates/hive/README.md", Path::new("docs/guide.md")),
            worktree("crates/hive/README.md")
        );
    }

    #[test]
    fn fragments_and_queries_are_dropped_and_escapes_decoded() {
        let doc = Path::new("guide.md");
        assert_eq!(destination("setup.md#install", doc), worktree("setup.md"));
        assert_eq!(destination("a.png?raw=true", doc), worktree("a.png"));
        assert_eq!(
            destination(
                "my%20notes/%D0%BD%D0%BE%D1%82%D0%B0%D1%82%D0%BA%D0%B8.md",
                doc
            ),
            worktree("my notes/нотатки.md")
        );
        assert_eq!(destination("100%.md", doc), worktree("100%.md"));
        assert_eq!(destination("%FF.md", doc), worktree("%FF.md"));
    }

    #[test]
    fn other_schemes_anchors_and_escapes_from_the_worktree_are_unsupported() {
        let doc = Path::new("docs/guide.md");
        for target in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "mailto:a@b.co",
            "vscode://file/x",
            "#usage",
            "",
            "   ",
            "../../outside.md",
            "/../outside.md",
            "..",
        ] {
            assert_eq!(
                destination(target, doc),
                Destination::Unsupported,
                "{target}"
            );
        }
    }

    #[test]
    fn a_colon_after_a_slash_is_part_of_the_path() {
        assert_eq!(
            destination("notes/10:30.md", Path::new("a.md")),
            worktree("notes/10:30.md")
        );
    }
}
