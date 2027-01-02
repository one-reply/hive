//! An issue or a pull / merge request named by its web address, read with the host's own
//! `gh` or `glab` to seed a new task. Reading changes nothing. What the service returns is
//! written by strangers: it is bounded, stripped of invisible characters and only ever text.

use super::{
    Error, Provider, hosted_repository, repository_argument, response_error, run_cli, web_url,
};
use crate::git::{self, GitError, branches, hosting::Server};
use crate::host::Host;
use serde::Deserialize;
use std::path::Path;

/// Longest title and description, in characters, taken into a task.
const TITLE_LIMIT: usize = 300;
const BODY_LIMIT: usize = 20_000;
const CUT_NOTE: &str = "\n\n[Cut by Hive]";
/// Longest worktree name suggested from an issue's title, in characters.
const NAME_LIMIT: usize = 40;

/// The address of an issue, a pull request or a merge request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    provider: Provider,
    /// `server/owner/name`, as [`hosted_repository`] spells a remote.
    repository: String,
    request: bool,
    number: u64,
}

impl Link {
    /// Read an HTTPS issue, pull request or merge request address; `None` for any other text.
    /// Whatever follows the number (a tab, a comment anchor) still names the same one.
    pub fn parse(url: &str) -> Option<Self> {
        let url = url.trim().split(['?', '#']).next()?;
        let (server, path) = web_url(url)?.strip_prefix("https://")?.split_once('/')?;
        let server = Server::parse(server).ok()?;
        let parts: Vec<&str> = path.split('/').collect();
        // GitLab nests groups and marks where the project path ends with `-`.
        let (provider, names, rest) = match parts.iter().position(|part| *part == "-") {
            Some(end) => (Provider::GitLab, &parts[..end], &parts[end + 1..]),
            None => (Provider::GitHub, parts.get(..2)?, parts.get(2..)?),
        };
        let &[kind, number, ..] = rest else {
            return None;
        };
        let request = match (provider, kind) {
            (Provider::GitHub, "issues") | (Provider::GitLab, "issues" | "work_items") => false,
            (Provider::GitHub, "pull") | (Provider::GitLab, "merge_requests") => true,
            _ => return None,
        };
        let is_name = |part: &&str| {
            !matches!(*part, "" | "." | "..")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        };
        if names.len() < 2 || !names.iter().all(is_name) {
            return None;
        }
        if !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some(Self {
            provider,
            repository: format!("{}/{}", server.as_str(), names.join("/")),
            request,
            number: number.parse().ok().filter(|&number| number > 0)?,
        })
    }

    /// Whether it names a pull or merge request rather than an issue.
    pub fn is_request(&self) -> bool {
        self.request
    }

    /// What it is, as its service names it: `GitHub issue #12`.
    pub fn label(&self) -> String {
        let (service, kind, mark) = match (self.provider, self.request) {
            (Provider::GitHub, false) => ("GitHub", "issue", '#'),
            (Provider::GitHub, true) => ("GitHub", "pull request", '#'),
            (Provider::GitLab, false) => ("GitLab", "issue", '#'),
            (Provider::GitLab, true) => ("GitLab", "merge request", '!'),
        };
        format!("{service} {kind} {mark}{}", self.number)
    }

    /// Its web address, without the tab or anchor it was copied with.
    pub fn url(&self) -> String {
        let page = match (self.provider, self.request) {
            (Provider::GitHub, false) => "issues",
            (Provider::GitHub, true) => "pull",
            (Provider::GitLab, false) => "-/issues",
            (Provider::GitLab, true) => "-/merge_requests",
        };
        format!("https://{}/{page}/{}", self.repository, self.number)
    }
}

/// The branch a pull or merge request asks to merge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestHead {
    link: Link,
    branch: String,
    commit: String,
    fork: bool,
}

impl RequestHead {
    /// `server/owner/name` of the repository the request is opened against.
    pub fn repository(&self) -> &str {
        &self.link.repository
    }
    /// The branch's name in the repository that holds it.
    pub fn branch(&self) -> &str {
        &self.branch
    }
    /// The commit the request pointed at when it was read.
    pub fn commit(&self) -> &str {
        &self.commit
    }
    /// Whether the branch lives in another repository.
    pub fn is_fork(&self) -> bool {
        self.fork
    }
    /// The local branch a worktree for it is on. A fork's branch is prefixed with the request
    /// number, so a contributor's `main` cannot stand in for this repository's.
    pub fn local_branch(&self) -> String {
        if !self.fork {
            return self.branch.clone();
        }
        let prefix = match self.link.provider {
            Provider::GitHub => "pr",
            Provider::GitLab => "mr",
        };
        format!("{prefix}-{}-{}", self.link.number, self.branch)
    }
    /// The ref the service keeps for the request in the repository it is opened against,
    /// which outlives a deleted branch and also serves a fork's.
    pub(crate) fn request_ref(&self) -> String {
        let namespace = match self.link.provider {
            Provider::GitHub => "pull",
            Provider::GitLab => "merge-requests",
        };
        format!("refs/{namespace}/{}/head", self.link.number)
    }
}

/// An issue or request as its service describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    link: Link,
    title: String,
    body: String,
    head: Option<RequestHead>,
}

impl Source {
    /// The address it was read from.
    pub fn link(&self) -> &Link {
        &self.link
    }
    /// The branch to work on, for a pull or merge request.
    pub fn head(&self) -> Option<&RequestHead> {
        self.head.as_ref()
    }
    /// The task text offered to the user. It opens with Hive's own words, so a title can
    /// never read as a CLI's slash or shell command.
    pub fn task(&self) -> String {
        let mut task = format!("{}: {}\n{}", self.link.label(), self.title, self.link.url());
        if !self.body.is_empty() {
            task.push_str("\n\n");
            task.push_str(&self.body);
        }
        task
    }
    /// A worktree name for an issue, such as `issue-12-fix-login`. A request's worktree is
    /// named after its branch instead.
    pub fn issue_name(&self) -> Option<String> {
        if self.link.request {
            return None;
        }
        let mut name = format!("issue-{}", self.link.number);
        let words = self.title.split(|c: char| !c.is_alphanumeric());
        for word in words.filter(|word| !word.is_empty()) {
            let word = word.to_lowercase();
            if name.chars().count() + 1 + word.chars().count() > NAME_LIMIT {
                break;
            }
            name.push('-');
            name.push_str(&word);
        }
        Some(name)
    }
}

/// Blocking: read `link` with `gh` or `glab` on `host`, for the project at `cwd`.
pub fn fetch(host: &Host, cwd: &Path, link: &Link) -> Result<Source, Error> {
    check_server(host, cwd, link)?;
    let number = link.number.to_string();
    let repository = repository_argument(link.provider, &link.repository);
    let args: [&str; 7] = match link.provider {
        Provider::GitHub => {
            let (kind, fields) = if link.request {
                (
                    "pr",
                    "number,title,body,headRefName,headRefOid,isCrossRepository",
                )
            } else {
                ("issue", "number,title,body")
            };
            [
                kind,
                "view",
                &number,
                "--repo",
                &repository,
                "--json",
                fields,
            ]
        }
        Provider::GitLab => {
            let kind = if link.request { "mr" } else { "issue" };
            [
                kind,
                "view",
                &number,
                "--repo",
                &repository,
                "--output",
                "json",
            ]
        }
    };
    let output = run_cli(host, cwd, link.provider, &args).map_err(|error| match error {
        Error::Command(error) => {
            Error::Response(format!("Could not read {}: {error}", link.label()))
        }
        error => error,
    })?;
    if output.code != Some(0) {
        return Err(response_error(link.provider.cli(), &output.stderr));
    }
    parse(link, &output.stdout)
}

/// The CLIs send a token from the environment to whatever server they are pointed at, so a
/// pasted address may only name a public service or one this project already uses.
fn check_server(host: &Host, cwd: &Path, link: &Link) -> Result<(), Error> {
    let server = server(&link.repository);
    if server == link.provider.default_host() {
        return Ok(());
    }
    let remotes = repositories(host, cwd).map_err(|error| Error::Response(error.to_string()))?;
    if remotes
        .iter()
        .any(|(_, repository)| self::server(repository).eq_ignore_ascii_case(server))
    {
        return Ok(());
    }
    Err(Error::Response(format!(
        "No remote of this project is on {server}. Add one to read its issues and requests."
    )))
}

pub(super) fn server(repository: &str) -> &str {
    repository.split('/').next().unwrap_or_default()
}

/// Each remote that names a repository on a hosting service, with that repository.
pub(crate) fn repositories(host: &Host, cwd: &Path) -> Result<Vec<(String, String)>, GitError> {
    let mut found = Vec::new();
    for remote in git::changes::remotes(host, cwd)? {
        let url = git::run(host, cwd, &["remote", "get-url", "--", &remote])?;
        // A local path or an unusual address is a remote too; it just names no service. The
        // address itself may carry credentials, so it is not logged.
        match hosted_repository(host, &url) {
            Ok(repository) => found.push((remote, repository)),
            Err(error) => tracing::debug!(%remote, %error, "not a hosting remote"),
        }
    }
    Ok(found)
}

/// The fields either service is asked for, under GitHub's or GitLab's names.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Reply {
    #[serde(alias = "iid")]
    number: u64,
    title: String,
    #[serde(alias = "description")]
    body: Option<String>,
    #[serde(alias = "headRefName", alias = "source_branch")]
    branch: Option<String>,
    #[serde(alias = "headRefOid", alias = "sha")]
    commit: Option<String>,
    #[serde(rename = "isCrossRepository")]
    cross_repository: Option<bool>,
    source_project_id: Option<u64>,
    target_project_id: Option<u64>,
}

/// What `gh` or `glab` printed for `link`, checked and cleaned.
pub fn parse(link: &Link, bytes: &[u8]) -> Result<Source, Error> {
    let invalid = || {
        Error::Response(format!(
            "{} returned an unusable {}.",
            link.provider.cli(),
            link.label()
        ))
    };
    let reply: Reply = serde_json::from_slice(bytes).map_err(|error| {
        Error::Response(format!("Invalid {} response: {error}", link.provider.cli()))
    })?;
    let title = plain(&reply.title, TITLE_LIMIT).replace('\n', " ");
    if reply.number != link.number || title.trim().is_empty() {
        return Err(invalid());
    }
    let head = if link.request {
        let branch = reply.branch.filter(|name| branches::is_valid_name(name));
        let commit = reply.commit.filter(|id| is_object_id(id));
        Some(RequestHead {
            link: link.clone(),
            branch: branch.ok_or_else(invalid)?,
            commit: commit.ok_or_else(invalid)?,
            fork: reply
                .cross_repository
                .unwrap_or(reply.source_project_id != reply.target_project_id),
        })
    } else {
        None
    };
    Ok(Source {
        link: link.clone(),
        title: title.trim().to_owned(),
        body: plain(&reply.body.unwrap_or_default(), BODY_LIMIT)
            .trim()
            .to_owned(),
        head,
    })
}

fn is_object_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The first `limit` characters of `text` as the user will read it: no control characters and
/// none of the invisible ones that hide words or reorder them.
pub(super) fn plain(text: &str, limit: usize) -> String {
    let text = text.replace("\r\n", "\n");
    let mut shown = text
        .chars()
        .filter(|&c| matches!(c, '\n' | '\t') || !(c.is_control() || is_invisible(c)));
    let mut out: String = shown.by_ref().take(limit).collect();
    if shown.next().is_some() {
        out.push_str(CUT_NOTE);
    }
    out
}

/// Direction overrides, zero-width marks and Unicode tags. The joiners stay: emoji and some
/// scripts are spelled with them.
fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{061C}'
            | '\u{200B}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2069}'
            | '\u{FEFF}'
            | '\u{E0000}'..='\u{E007F}'
    )
}

#[cfg(test)]
mod tests;
