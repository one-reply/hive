//! Disk matches stream from the helper. In their place in path order, open files yield a
//! marker so the desktop searches the exact editor snapshot without sending it to the host.
use super::{Error, helper_command, install, protocol, protocol::Request};
use crate::{
    command::{self, Cancellation},
    files::content_search::{
        self as engine, FileMatches, MAX_MATCHED_LINES, Matcher, WorktreeQuery, WorktreeSummary,
    },
    host::Host,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
enum Event {
    Disk(FileMatches),
    Buffer(#[serde(with = "crate::path_encoding")] PathBuf),
    Finished(WorktreeSummary),
}

pub(super) fn serve(
    query: &WorktreeQuery,
    writer: &mut impl Write,
    cancellation: &Cancellation,
) -> Result<(), Error> {
    if !query.root.is_absolute()
        || (!query.folder.as_os_str().is_empty() && !protocol::relative(&query.folder))
        || query.buffers.iter().any(|b| !protocol::relative(&b.path))
    {
        return Err(Error::Protocol("invalid search path".into()));
    }
    let mut index = query
        .index(cancellation)
        .map_err(|e| Error::Protocol(e.to_string()))?;
    let open: BTreeSet<_> = query.buffers.iter().map(|b| &b.path).collect();
    let mut eligible = Vec::new();
    index.paths.retain(|p| {
        if open.contains(p) {
            eligible.push(p.clone());
            false
        } else {
            true
        }
    });
    let mut eligible = eligible.into_iter().peekable();
    let mut send = |event: Event| {
        writer
            .write_all(&protocol::encode(&event)?)
            .and_then(|_| writer.flush())
            .map_err(|e| Error::Connection(e.to_string()))
    };
    let mut send_error = None;
    let summary = engine::search(
        &query.root,
        &index.paths,
        &query.query,
        cancellation,
        |file| {
            if send_error.is_some() {
                return;
            }
            let result = (|| {
                while let Some(path) = eligible.next_if(|p| p < &file.path) {
                    send(Event::Buffer(path))?;
                }
                send(Event::Disk(file))
            })();
            if let Err(error) = result {
                cancellation.cancel();
                send_error = Some(error);
            }
        },
    );
    if let Some(error) = send_error {
        return Err(error);
    }
    let summary = summary.map_err(|e| Error::Protocol(e.to_string()))?;
    for path in eligible {
        send(Event::Buffer(path))?;
    }
    send(Event::Finished(WorktreeSummary {
        truncated: summary.truncated,
        index_truncated: index.truncated,
    }))
}

pub(crate) fn run(
    host: &Host,
    query: WorktreeQuery,
    cancellation: &Cancellation,
    buffer: impl Fn(&Path) -> Option<String>,
    mut emit: impl FnMut(FileMatches),
) -> Result<WorktreeSummary, engine::Error> {
    let matcher = Matcher::new(&query.query)?;
    let access_error = |error| super::file_error(host, &query.root, error);
    let input = protocol::encode(&Request::Search(query.clone())).map_err(access_error)?;
    let mut receiver = Receiver::new(&query, &matcher);
    let mut may_reinstall = true;
    loop {
        install::ensure(host, cancellation).map_err(access_error)?;
        let mut frames = protocol::FrameStream::default();
        let output = command::stream_with_input(
            helper_command(host),
            &input,
            cancellation,
            Duration::from_secs(120),
            8192,
            |bytes| frames.push(bytes, |event| receiver.accept(event, &buffer, &mut emit)),
        )
        .map_err(|e| access_error(Error::Connection(e.to_string())))?;
        if output.code == Some(0) {
            frames
                .finish()
                .map_err(|e| access_error(Error::Protocol(e.to_string())))?;
            return receiver.done.ok_or_else(|| {
                access_error(Error::Protocol("incomplete search response".into())).into()
            });
        }
        if may_reinstall
            && install::helper_missing(output.code)
            && receiver.last_path.is_none()
            && receiver.done.is_none()
        {
            may_reinstall = false;
            install::forget(host);
            continue;
        }
        return Err(access_error(Error::Connection(format!(
            "SSH search failed (exit {:?}): {}",
            output.code,
            String::from_utf8_lossy(&output.stderr).trim()
        )))
        .into());
    }
}

struct Receiver<'a> {
    query: &'a WorktreeQuery,
    matcher: &'a Matcher,
    open: BTreeSet<&'a PathBuf>,
    last_path: Option<PathBuf>,
    disk_lines: usize,
    emitted: usize,
    truncated: bool,
    done: Option<WorktreeSummary>,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid or out-of-order remote search result",
    )
}

impl<'a> Receiver<'a> {
    fn new(query: &'a WorktreeQuery, matcher: &'a Matcher) -> Self {
        Self {
            query,
            matcher,
            open: query.buffers.iter().map(|b| &b.path).collect(),
            last_path: None,
            disk_lines: 0,
            emitted: 0,
            truncated: false,
            done: None,
        }
    }

    fn accept(
        &mut self,
        event: Event,
        buffer: impl Fn(&Path) -> Option<String>,
        mut emit: impl FnMut(FileMatches),
    ) -> io::Result<()> {
        if self.done.is_some() {
            return Err(invalid());
        }
        let path = match &event {
            Event::Buffer(path) => path,
            Event::Disk(file) => &file.path,
            Event::Finished(summary) => {
                self.done = Some(WorktreeSummary {
                    truncated: summary.truncated || self.truncated,
                    index_truncated: summary.index_truncated,
                });
                return Ok(());
            }
        };
        if !protocol::relative(path)
            || !path.starts_with(&self.query.folder)
            || self.query.scope.excludes(path)
            || self.last_path.as_ref().is_some_and(|p| p >= path)
        {
            return Err(invalid());
        }
        self.last_path = Some(path.clone());
        let remaining = MAX_MATCHED_LINES - self.emitted;
        let mut file = match event {
            Event::Buffer(path) if self.open.contains(&path) => {
                let text = buffer(&path).ok_or_else(invalid)?;
                let lines = self.matcher.matching_lines(&text, remaining + 1);
                FileMatches { path, lines }
            }
            Event::Disk(file) if !self.open.contains(&file.path) => {
                self.disk_lines += file.lines.len();
                if self.disk_lines > MAX_MATCHED_LINES
                    || file.lines.is_empty()
                    || !file.valid_lines()
                {
                    return Err(invalid());
                }
                file
            }
            _ => return Err(invalid()),
        };
        if file.lines.len() > remaining {
            file.lines.truncate(remaining);
            self.truncated = true;
        }
        if !file.lines.is_empty() {
            self.emitted += file.lines.len();
            emit(file);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
