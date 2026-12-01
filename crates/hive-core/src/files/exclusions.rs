//! What name and content search read. Exclusions are written like `.gitignore` lines:
//! a pattern without a slash (`node_modules`, `*.min.js`) matches a file or folder name at any
//! depth; one with a slash (`vendor/**`, `docs/generated`) starts at the worktree root.
//! A matched folder excludes everything under it, Git-ignored files included.
use super::{Access, FileError, FileIndex};
#[cfg(feature = "desktop")]
use crate::settings::FilesSettings;
use globset::{Glob, GlobBuilder, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Compiled search exclusions over worktree-relative paths.
#[derive(Clone, Debug, Default)]
pub struct Exclusions {
    set: GlobSet,
    patterns: Vec<String>,
}

impl Serialize for Exclusions {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.patterns.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Exclusions {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let patterns = Vec::<String>::deserialize(deserializer)?;
        Ok(Self::new(&patterns).0)
    }
}

/// A pattern that does not compile, kept out of the set so the others still apply.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{pattern}: {reason}")]
pub struct InvalidPattern {
    /// The pattern as the person wrote it.
    pub pattern: String,
    /// Why it does not compile.
    pub reason: String,
}

impl Exclusions {
    /// Compiles every valid pattern; the invalid ones come back so the caller can name them.
    /// Blank patterns are ignored.
    pub fn new(patterns: &[String]) -> (Self, Vec<InvalidPattern>) {
        let mut builder = GlobSetBuilder::new();
        let mut invalid = Vec::new();
        for pattern in patterns {
            let Some(rooted) = rooted(pattern) else {
                continue;
            };
            match globs(&rooted) {
                Ok(globs) => {
                    for glob in globs {
                        builder.add(glob);
                    }
                }
                Err(error) => invalid.push(InvalidPattern {
                    pattern: pattern.trim().to_owned(),
                    reason: error.kind().to_string(),
                }),
            }
        }
        let set = builder.build().unwrap_or_else(|error| {
            // Only a set too large for the regex engine fails here; searching everything
            // beats searching nothing.
            tracing::warn!(%error, "search exclusions do not compile together");
            GlobSet::empty()
        });
        (
            Self {
                set,
                patterns: patterns.to_owned(),
            },
            invalid,
        )
    }

    /// Whether search leaves out this worktree-relative path.
    pub fn excludes(&self, path: &Path) -> bool {
        self.set.is_match(path)
    }
}

/// What one search reads: Git's usual files and, when asked, the ignored ones too, minus the
/// exclusions.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Scope {
    exclusions: Exclusions,
    include_ignored: bool,
}

#[cfg(feature = "desktop")]
impl From<&FilesSettings> for Scope {
    /// Invalid patterns are left out; the Settings page names them.
    fn from(settings: &FilesSettings) -> Self {
        Self::new(
            Exclusions::new(&settings.search_exclude).0,
            settings.search_ignored,
        )
    }
}

impl Scope {
    /// Search `exclusions` away, reading Git-ignored files only with `include_ignored`.
    pub fn new(exclusions: Exclusions, include_ignored: bool) -> Self {
        Self {
            exclusions,
            include_ignored,
        }
    }

    /// Whether search leaves out this worktree-relative path.
    pub fn excludes(&self, path: &Path) -> bool {
        self.exclusions.excludes(path)
    }

    /// The files a search reads under `root`, in path order. Ignored folders that an exclusion
    /// matches are never entered.
    pub fn list(&self, access: &Access, root: &Path) -> Result<FileIndex, FileError> {
        access.scoped_index(root, self)
    }

    pub(super) fn list_local(&self, access: &Access, root: &Path) -> Result<FileIndex, FileError> {
        let mut index = access.list_files(root)?;
        if self.include_ignored {
            access.add_ignored_files(root, &mut index, |path| self.excludes(path))?;
        }
        index.paths.retain(|path| !self.excludes(path));
        Ok(index)
    }
}

/// One pattern per line of `text`, trimmed, without blank lines.
pub fn parse_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The pattern as a glob from the worktree root, or `None` when it names nothing.
fn rooted(pattern: &str) -> Option<String> {
    let pattern = pattern.trim().trim_end_matches('/');
    if pattern.contains('/') {
        let pattern = pattern.trim_start_matches('/');
        (!pattern.is_empty()).then(|| pattern.to_owned())
    } else {
        (!pattern.is_empty()).then(|| format!("**/{pattern}"))
    }
}

/// The path itself and, when it is a folder, everything under it.
fn globs(rooted: &str) -> Result<[Glob; 2], globset::Error> {
    Ok([glob(rooted)?, glob(&format!("{rooted}/**"))?])
}

fn glob(text: &str) -> Result<Glob, globset::Error> {
    // `*` stays inside one path component, as in `.gitignore`; `**` crosses folders.
    GlobBuilder::new(text).literal_separator(true).build()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exclusions(patterns: &[&str]) -> Exclusions {
        let patterns: Vec<String> = patterns.iter().map(|p| (*p).to_owned()).collect();
        let (exclusions, invalid) = Exclusions::new(&patterns);
        assert_eq!(invalid, []);
        exclusions
    }

    fn excluded(exclusions: &Exclusions, path: &str) -> bool {
        exclusions.excludes(Path::new(path))
    }

    #[test]
    fn a_bare_name_excludes_that_folder_at_any_depth() {
        let set = exclusions(&["node_modules"]);
        assert!(excluded(&set, "node_modules/react/index.js"));
        assert!(excluded(&set, "web/app/node_modules/left-pad/index.js"));
        assert!(!excluded(&set, "src/node_modules_list.rs"));
        assert!(!excluded(&set, "src/main.rs"));
    }

    #[test]
    fn a_bare_glob_matches_file_names_without_crossing_folders() {
        let set = exclusions(&["*.min.js"]);
        assert!(excluded(&set, "app.min.js"));
        assert!(excluded(&set, "public/js/app.min.js"));
        assert!(!excluded(&set, "public/js/app.js"));
    }

    #[test]
    fn a_pattern_with_a_slash_starts_at_the_worktree_root() {
        let set = exclusions(&["vendor/**", "/docs/generated", "dist/"]);
        assert!(excluded(&set, "vendor/gpui/src/lib.rs"));
        assert!(!excluded(&set, "crates/vendor/lib.rs"));
        assert!(excluded(&set, "docs/generated/api.md"));
        assert!(!excluded(&set, "docs/guide.md"));
        assert!(
            excluded(&set, "dist/app.js"),
            "a trailing slash is a folder"
        );
        assert!(excluded(&set, "web/dist/app.js"), "and does not root it");
    }

    #[test]
    fn a_double_star_prefix_reads_like_vs_code() {
        let set = exclusions(&["**/target"]);
        assert!(excluded(&set, "target/debug/hive"));
        assert!(excluded(&set, "crates/hive/target/x"));
        assert!(!excluded(&set, "src/targets.rs"));
    }

    #[test]
    fn invalid_and_blank_patterns_leave_the_valid_ones_working() {
        let patterns = [
            "[abc".to_owned(),
            "  ".to_owned(),
            "/".to_owned(),
            " lib ".to_owned(),
        ];
        let (set, invalid) = Exclusions::new(&patterns);
        assert_eq!(invalid.len(), 1);
        assert_eq!(invalid[0].pattern, "[abc");
        assert!(!invalid[0].reason.is_empty());
        assert!(excluded(&set, "lib/a.rs"));
        assert!(!excluded(&set, "src/a.rs"));
    }

    #[test]
    fn no_patterns_exclude_nothing() {
        let (set, invalid) = Exclusions::new(&[]);
        assert!(invalid.is_empty());
        assert!(!excluded(&set, "node_modules/a.js"));
        assert!(!excluded(&Exclusions::default(), "a.js"));
    }

    #[test]
    fn lines_become_trimmed_patterns_without_blanks() {
        assert_eq!(
            parse_lines("node_modules\n\n  *.{js,ts}  \r\nvendor/**\n"),
            ["node_modules", "*.{js,ts}", "vendor/**"]
        );
        assert!(parse_lines(" \n\t\n").is_empty());
    }
}
