//! What a hosting service holds against an open request: its failing checks with the end of
//! their logs, and the review comments nobody has resolved. Both become one prompt the user
//! edits before an agent gets it. Everything read here is written by others, so it is bounded,
//! stripped of invisible characters and labelled as data.
mod checks;
mod comments;
pub use checks::failing_checks;
pub use comments::review_comments;

use super::{Error, Provider, published::request_address, response_error, run_cli, task};
use crate::host::Host;
use std::path::Path;

/// Longest check or account name, in characters.
const NAME_CHARS: usize = 200;

fn invalid_address() -> Error {
    Error::Response("This request has no usable web address.".into())
}

fn address(url: &str) -> Result<(Provider, &str, &str), Error> {
    request_address(url).ok_or_else(invalid_address)
}

/// `server/group/name` as the server and the project path its API is asked for.
fn server_and_project(repository: &str) -> Result<(&str, &str), Error> {
    repository.split_once('/').ok_or_else(invalid_address)
}

/// GitLab takes a project path as one encoded segment.
fn encoded(project: &str) -> String {
    project.replace('/', "%2F")
}

fn api(
    host: &Host,
    cwd: &Path,
    provider: Provider,
    server: &str,
    request: &[&str],
) -> Result<Vec<u8>, Error> {
    let mut args = vec!["api", "--hostname", server];
    args.extend_from_slice(request);
    let output = run_cli(host, cwd, provider, &args)?;
    if output.code != Some(0) {
        return Err(response_error(provider.cli(), &output.stderr));
    }
    Ok(output.stdout)
}

fn one_line(text: &str) -> String {
    task::plain(text, NAME_CHARS).replace('\n', " ")
}
