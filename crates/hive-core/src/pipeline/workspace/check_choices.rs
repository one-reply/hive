//! Offer local QA commands from tracked manifests at the approved base commit, each with the
//! command that installs what it needs in a new worktree.
use super::SuggestedCheck;
use crate::{
    git::{self, GitError},
    host::Host,
    package_manager::{LOCKS, detect_manager},
};
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path};

const MANIFEST_LIMIT: usize = 256 * 1024;
const MANIFESTS: [&str; 3] = ["Cargo.toml", "go.mod", "package.json"];
/// Folders of the repository's root that are searched for manifests.
const FOLDER_LIMIT: usize = 64;
/// Folders whose manifests are read: each `package.json` costs one Git process.
const NESTED_LIMIT: usize = 8;

/// Reads the manifests at the root. Without any there, reads the ones a folder below it, where
/// a repository that keeps its sources in one folder has them.
pub(super) fn discover(
    host: &Host,
    project: &Path,
    commit: &str,
) -> Result<Vec<SuggestedCheck>, GitError> {
    let listing = git::run(host, project, &["ls-tree", commit])?;
    let files: Vec<_> = named(&listing, is_file).collect();
    if has_manifest(&files) {
        return folder_checks(host, project, commit, "", &files);
    }
    // shortcut: a folder whose name a shell would not take as it stands is skipped; quote it
    // in the command if sources ever live in one.
    let wanted: Vec<_> = named(&listing, |object| object.starts_with("040000 tree "))
        .filter(|name| is_plain(name))
        .take(FOLDER_LIMIT)
        .flat_map(|folder| {
            MANIFESTS
                .into_iter()
                .chain(LOCKS.iter().map(|(file, _)| *file))
                .map(move |file| format!("{folder}/{file}"))
        })
        .collect();
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec!["ls-tree", commit, "--"];
    args.extend(wanted.iter().map(String::as_str));
    let listing = git::run(host, project, &args)?;
    let mut nested: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (folder, file) in named(&listing, is_file).filter_map(|path| path.split_once('/')) {
        nested.entry(folder).or_default().push(file);
    }
    let mut checks = Vec::new();
    for (folder, files) in nested
        .iter()
        .filter(|(_, files)| has_manifest(files))
        .take(NESTED_LIMIT)
    {
        checks.extend(folder_checks(host, project, commit, folder, files)?);
    }
    Ok(checks)
}

/// Names in an `ls-tree` listing whose mode and type `matches` accepts.
fn named<'a>(
    listing: &'a str,
    matches: impl Fn(&str) -> bool + 'a,
) -> impl Iterator<Item = &'a str> {
    listing
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(move |(object, _)| matches(object))
        .map(|(_, name)| name)
}

/// A regular file: a link could lead out of the repository.
fn is_file(object: &str) -> bool {
    object.starts_with("100644 blob ") || object.starts_with("100755 blob ")
}

fn has_manifest(files: &[&str]) -> bool {
    MANIFESTS.iter().any(|manifest| files.contains(manifest))
}

/// Whether `name` means itself in a shell command and is not a hidden folder.
fn is_plain(name: &str) -> bool {
    !name.starts_with(['.', '-'])
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Checks for the manifests among `files` of `folder`; an empty `folder` is the root.
fn folder_checks(
    host: &Host,
    project: &Path,
    commit: &str,
    folder: &str,
    files: &[&str],
) -> Result<Vec<SuggestedCheck>, GitError> {
    let mut checks = Vec::new();
    let plain = |command: &str| SuggestedCheck {
        command: command.into(),
        setup: String::new(),
    };
    if files.contains(&"Cargo.toml") {
        checks.extend(["cargo test", "cargo clippy --all-targets"].map(plain));
    }
    if files.contains(&"go.mod") {
        // Only the verbose run names the tests that passed, which criteria are matched with.
        checks.extend(["go test -v ./...", "go test ./..."].map(plain));
    }
    if files.contains(&"package.json") {
        let path = match folder {
            "" => format!("{commit}:package.json"),
            folder => format!("{commit}:{folder}/package.json"),
        };
        let blob = git::bytes(
            host,
            project,
            &["cat-file", "blob", &path],
            None,
            MANIFEST_LIMIT,
            false,
        )?;
        checks.extend(package_scripts(files, &blob));
    }
    if !folder.is_empty() {
        for check in &mut checks {
            check.command.insert_str(0, &format!("cd {folder} && "));
            if !check.setup.is_empty() {
                check.setup.insert_str(0, &format!("cd {folder} && "));
            }
        }
    }
    Ok(checks)
}

fn package_scripts(files: &[&str], manifest: &[u8]) -> Vec<SuggestedCheck> {
    #[derive(Deserialize)]
    struct Package {
        #[serde(default)]
        scripts: BTreeMap<String, String>,
        #[serde(rename = "packageManager")]
        manager: Option<String>,
    }
    let Ok(package) = serde_json::from_slice::<Package>(manifest) else {
        return Vec::new();
    };
    let declared = package.manager.as_deref();
    let manager = detect_manager(declared, files);
    let setup = locked_install(manager, declared, files);
    ["test", "lint", "typecheck", "type-check"]
        .into_iter()
        .filter_map(|name| Some((name, package.scripts.get(name)?)))
        .filter(|(_, script)| !script.trim().is_empty() && !script.contains("no test specified"))
        .map(|(name, script)| SuggestedCheck {
            command: format!("{manager} run {name}{}", named_results(manager, script)),
            setup: setup.to_owned(),
        })
        .collect()
}

/// What to add to a script that is a single Jest call so it names the tests that passed: its
/// usual report then moves to stderr and a JSON one is printed.
fn named_results(manager: &str, script: &str) -> &'static str {
    let single_jest = script.split_whitespace().next() == Some("jest")
        && !script.contains(['&', '|', ';', '>'])
        && !script.contains("--json");
    match (single_jest, manager) {
        (false, _) => "",
        // npm keeps options for itself unless they follow `--`; the others pass them on.
        (true, "npm") => " -- --json",
        (true, _) => " --json",
    }
}

/// Installs exactly what `manager`'s lockfile holds, or nothing without one: an install that
/// writes a lockfile would add a change the user never asked for.
fn locked_install(manager: &str, declared: Option<&str>, files: &[&str]) -> &'static str {
    let locked = LOCKS
        .iter()
        .any(|(file, owner)| *owner == manager && files.contains(file));
    match manager {
        _ if !locked => "",
        "pnpm" => "pnpm install --frozen-lockfile",
        "bun" => "bun install --frozen-lockfile",
        // Yarn renamed the option after version 1.
        "yarn" if declared.is_some_and(|d| !d.starts_with("yarn@1")) => "yarn install --immutable",
        "yarn" => "yarn install --frozen-lockfile",
        _ => "npm ci",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(checks: &[SuggestedCheck]) -> Vec<(&str, &str)> {
        checks
            .iter()
            .map(|check| (check.command.as_str(), check.setup.as_str()))
            .collect()
    }

    #[test]
    fn suggests_existing_named_scripts_and_uses_declared_manager_before_lockfile() {
        let manifest = br#"{"scripts":{"test":"vitest","lint":"eslint .","anything":"foo"},"packageManager":"yarn@4.3.0"}"#;
        assert_eq!(
            pairs(&package_scripts(&["pnpm-lock.yaml"], manifest)),
            [("yarn run test", ""), ("yarn run lint", "")]
        );
        assert_eq!(
            pairs(&package_scripts(
                &["bun.lock"],
                br#"{"scripts":{"test":"echo no test specified","typecheck":"tsc"}}"#
            )),
            [("bun run typecheck", "bun install --frozen-lockfile")]
        );
        assert!(package_scripts(&[], b"{").is_empty());
    }

    #[test]
    fn dependencies_are_installed_from_the_managers_own_lockfile_or_not_at_all() {
        for (manager, declared, lock, setup) in [
            ("npm", None, "package-lock.json", "npm ci"),
            ("npm", None, "npm-shrinkwrap.json", "npm ci"),
            ("npm", None, "yarn.lock", ""),
            (
                "pnpm",
                None,
                "pnpm-lock.yaml",
                "pnpm install --frozen-lockfile",
            ),
            ("yarn", None, "yarn.lock", "yarn install --frozen-lockfile"),
            (
                "yarn",
                Some("yarn@1.22.22"),
                "yarn.lock",
                "yarn install --frozen-lockfile",
            ),
            (
                "yarn",
                Some("yarn@4.3.0"),
                "yarn.lock",
                "yarn install --immutable",
            ),
            ("bun", None, "bun.lockb", "bun install --frozen-lockfile"),
        ] {
            assert_eq!(locked_install(manager, declared, &[lock]), setup, "{lock}");
        }
        assert_eq!(locked_install("npm", None, &["package.json"]), "");
    }

    #[test]
    fn a_single_jest_call_is_asked_to_name_its_tests() {
        for (manager, script, extra) in [
            ("npm", "jest --passWithNoTests", " -- --json"),
            ("yarn", "jest", " --json"),
            ("npm", "jest --json", ""),
            ("npm", "jest && eslint .", ""),
            ("npm", "node --test", ""),
            ("npm", "jest-runner", ""),
        ] {
            assert_eq!(named_results(manager, script), extra, "{script}");
        }
    }
}
