//! Delete exactly the server branch represented by a selected remote-tracking ref.
use super::{Synced, remote};
use crate::command::Cancellation;
use crate::git::{self, GitError, READ_LIMIT, branches};
use crate::host::Host;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

/// The server branch and fetched commit selected for deletion. URLs may contain credentials,
/// so only a fingerprint of the push endpoint is kept across confirmation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteBranchDeletion {
    remote: String,
    branch: String,
    expected: String,
    reference: String,
    endpoint: String,
}

/// Blocking: resolves the selected remote-tracking ref through the configured fetch refspecs.
pub fn remote_branch_for_deletion(
    host: &Host,
    cwd: &Path,
    reference: &str,
) -> Result<RemoteBranchDeletion, GitError> {
    let invalid = || GitError::Invalid("Select an existing remote-tracking branch.".into());
    if !reference.starts_with("refs/remotes/") || !branches::is_valid_name(reference) {
        return Err(invalid());
    }
    let listed = git::run(
        host,
        cwd,
        &[
            "for-each-ref",
            "--count=1",
            "--format=%(refname)%00%(symref)%00%(objecttype)%00%(objectname)",
            "--",
            reference,
        ],
    )?;
    let mut fields = listed.split('\0');
    let expected = match (fields.next(), fields.next(), fields.next(), fields.next()) {
        (Some(name), Some(""), Some("commit"), Some(oid))
            if name == reference && git::blame::is_oid(oid) =>
        {
            oid
        }
        _ => return Err(invalid()),
    };
    let config = git::bytes(
        host,
        cwd,
        &["config", "--null", "--get-regexp", r"^remote\..*\.fetch$"],
        None,
        READ_LIMIT,
        true,
    )?;
    let config = std::str::from_utf8(&config).map_err(|_| {
        GitError::Invalid("Cannot read the configured fetch refspecs as text.".into())
    })?;
    let (remote, branch) = source_branch(config, reference)?;
    let url = push_url(host, cwd, &remote)?;
    Ok(RemoteBranchDeletion {
        remote,
        branch,
        expected: expected.into(),
        reference: reference.into(),
        endpoint: git::sha256_hex(&Sha256::digest(url)),
    })
}

/// A fetch refspec has either two literal refs or one '*' on each side capturing the same text.
fn capture<'a>(pattern: &str, name: &'a str) -> Option<&'a str> {
    match pattern.split_once('*') {
        Some((prefix, suffix)) => name.strip_prefix(prefix)?.strip_suffix(suffix),
        None => (pattern == name).then_some(""),
    }
}

fn source_branch(config: &str, reference: &str) -> Result<(String, String), GitError> {
    let invalid = || {
        GitError::Invalid(format!(
            "The fetch configuration does not identify a unique remote branch for {reference}."
        ))
    };
    let mut specs = Vec::new();
    for entry in config.split_terminator('\0') {
        let (key, spec) = entry.split_once('\n').ok_or_else(invalid)?;
        let remote = key
            .strip_prefix("remote.")
            .and_then(|s| s.strip_suffix(".fetch"))
            .ok_or_else(invalid)?;
        specs.push((remote, spec.strip_prefix('+').unwrap_or(spec)));
    }
    let mut found = None;
    for &(remote, spec) in &specs {
        let Some((source, destination)) = spec.split_once(':') else {
            continue;
        };
        let Some(part) = capture(destination, reference) else {
            continue;
        };
        let source = source.replace('*', part);
        if specs.iter().any(|&(owner, spec)| {
            owner == remote
                && spec
                    .strip_prefix('^')
                    .is_some_and(|pattern| capture(pattern, &source).is_some())
        }) {
            continue;
        }
        let branch = source.strip_prefix("refs/heads/").ok_or_else(invalid)?;
        if !branches::is_valid_name(&source) || !branches::is_valid_name(remote) {
            return Err(invalid());
        }
        let candidate = (remote.to_owned(), branch.to_owned());
        if found
            .as_ref()
            .is_some_and(|previous| previous != &candidate)
        {
            return Err(invalid());
        }
        found = Some(candidate);
    }
    found.ok_or_else(invalid)
}

fn push_url(host: &Host, cwd: &Path, remote: &str) -> Result<String, GitError> {
    let raw = git::bytes(
        host,
        cwd,
        &["remote", "get-url", "--push", "--all", "--", remote],
        None,
        READ_LIMIT,
        false,
    )?;
    let url = raw.strip_suffix(b"\n").unwrap_or(&raw);
    if url.is_empty() || url.contains(&b'\n') {
        return Err(GitError::Invalid(format!(
            "{remote} must have a single push URL to delete a branch."
        )));
    }
    std::str::from_utf8(url)
        .map(str::to_owned)
        .map_err(|_| GitError::Invalid(format!("Cannot read the push URL for {remote} as text.")))
}

impl RemoteBranchDeletion {
    /// Name of the configured remote that receives the deletion.
    pub fn remote(&self) -> &str {
        &self.remote
    }

    /// Name of the selected branch on the server.
    pub fn branch(&self) -> &str {
        &self.branch
    }

    pub(super) fn execute(
        &self,
        host: &Host,
        cwd: &Path,
        stop: &Cancellation,
    ) -> Result<Synced, GitError> {
        if &remote_branch_for_deletion(host, cwd, &self.reference)? != self {
            return Err(GitError::Invalid(
                "The selected branch or its remote changed since you confirmed. Review the deletion again.".into()
            ));
        }
        let target = format!("refs/heads/{}", self.branch);
        let lease = format!("--force-with-lease={target}:{}", self.expected);
        let pushed = git::run_stoppable(
            host,
            cwd,
            &[
                "-c",
                "credential.interactive=false",
                "-c",
                &format!("remote.{}.mirror=false", self.remote),
                "push",
                "--no-follow-tags",
                "--recurse-submodules=no",
                &lease,
                "--",
                &self.remote,
                &format!(":{target}"),
            ],
            stop,
        );
        match pushed {
            Ok(_) => Ok(Synced::DeletedRemoteBranch {
                remote: self.remote.clone(),
                branch: self.branch.clone(),
            }),
            Err(GitError::Failed { stderr, .. })
                if stderr.lines().any(|line| {
                    line.trim_start().starts_with("! [rejected]") && line.ends_with("(stale info)")
                }) =>
            {
                Err(GitError::Invalid(format!(
                    "{}/{} changed since you confirmed. If it moved, fetch and review the deletion again. If it was already deleted, use git fetch --prune on that remote to remove stale tracking refs.",
                    self.remote, self.branch
                )))
            }
            Err(error) => Err(error),
        }
    }

    pub(in crate::git) fn inspect(&self, host: &Host, cwd: &Path) -> Result<String, GitError> {
        let url = push_url(host, cwd, &self.remote)?;
        if git::sha256_hex(&Sha256::digest(&url)) != self.endpoint {
            return Err(GitError::Invalid("The configured push URL changed.".into()));
        }
        let target = format!("refs/heads/{}", self.branch);
        // The fetch URL can name another repository. Keep the push URL out of errors and logs.
        let tip = remote::remote_tip(host, cwd, &url, &target).map_err(|_| {
            GitError::Invalid(
                "Could not read the branch from the confirmed push destination.".into(),
            )
        })?;
        Ok(match tip {
            Some(oid) => format!("branch exists at {oid}"),
            None => "branch does not exist".into(),
        })
    }
}
