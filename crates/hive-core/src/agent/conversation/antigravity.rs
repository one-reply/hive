//! Past Antigravity CLI (`agy`) conversations started in a directory.
//!
//! `agy` writes a summary cache to `~/.gemini/antigravity-cli/cache/conversation_metadata.json`
//! (which also lists desktop app conversations that `agy --conversation` cannot resume), logs
//! interactive prompts immediately to `history.jsonl`, and stores generated or edited titles in
//! `annotations/<id>.pbtxt`. Only conversations whose store file exists in `conversations/` are
//! resumable by `agy`.
use super::history::{Conversation, Origin, SCAN_LIMIT, conversation};
use super::{read_bounded, read_tail};
use crate::agent::{AgentKind, launch::ResumeSession};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Default Antigravity CLI data folder relative to `$HOME`.
pub(super) const DATA_DIR: &str = ".gemini/antigravity-cli";
const METADATA_LIMIT: u64 = 16 * 1024 * 1024;
const LAST_CONVERSATIONS_LIMIT: u64 = 1024 * 1024;
const HISTORY_TAIL: u64 = 2 * 1024 * 1024;
const ANNOTATION_LIMIT: u64 = 16 * 1024;
const CLI_APP_DATA_DIR: &str = "antigravity-cli";
/// Matches `remote::pty::history`'s year-9999 upper bound on timestamps.
const MAX_UNIX_SECS: u64 = 253_402_300_799;

pub(super) fn home() -> Option<PathBuf> {
    crate::state::home_dir().map(|home| home.join(DATA_DIR))
}

#[derive(Deserialize)]
struct MetadataCache {
    #[serde(default)]
    conversations: HashMap<String, MetadataEntry>,
}

#[derive(Deserialize)]
struct MetadataEntry {
    summary: Option<Summary>,
    #[serde(default)]
    is_internal: bool,
    last_modified_time: Option<String>,
}

#[derive(Deserialize)]
struct Summary {
    #[serde(rename = "ID", default)]
    id: String,
    #[serde(rename = "Title", default)]
    title: String,
    #[serde(rename = "Preview", default)]
    preview: String,
    #[serde(rename = "NumSteps", default)]
    num_steps: u64,
    #[serde(rename = "UpdatedAt")]
    updated_at: Option<String>,
    #[serde(rename = "WorkspaceURIs", default)]
    workspace_uris: Vec<String>,
    #[serde(rename = "AppDataDir", default)]
    app_data_dir: String,
    #[serde(rename = "Archived", default)]
    archived: bool,
    #[serde(rename = "Internal", default)]
    internal: bool,
    #[serde(rename = "Bot", default)]
    bot: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryLine {
    conversation_id: Option<String>,
    workspace: Option<PathBuf>,
    display: Option<String>,
    timestamp: Option<u64>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

struct Candidate {
    session: ResumeSession,
    title: Option<String>,
    updated: SystemTime,
    /// Require an annotation title before showing (used for slash-only history or last-cache fallback).
    needs_title: bool,
}

#[derive(Default)]
struct HistoryRecord {
    latest_time: Option<SystemTime>,
    latest_prompt: Option<String>,
}

#[derive(Default)]
struct Annotation {
    title: Option<String>,
    archived: bool,
}

/// Resumable Antigravity CLI conversations started in `directory`.
pub(super) fn conversations(root: &Path, directory: &Path) -> Vec<Conversation> {
    let existing = existing_conversations(&root.join("conversations"));
    if existing.is_empty() {
        return Vec::new();
    }
    let canonical = directory.canonicalize().ok();
    let (mut candidates, excluded) =
        from_metadata(root, directory, canonical.as_deref(), &existing);
    overlay_history(
        root,
        directory,
        canonical.as_deref(),
        &existing,
        &excluded,
        &mut candidates,
    );
    overlay_last_conversation(
        root,
        directory,
        canonical.as_deref(),
        &existing,
        &excluded,
        &mut candidates,
    );
    let mut ranked: Vec<Candidate> = candidates.into_values().collect();
    ranked.sort_by(|left, right| {
        right
            .updated
            .cmp(&left.updated)
            .then_with(|| left.session.id().cmp(right.session.id()))
    });
    let annotations = root.join("annotations");
    ranked
        .into_iter()
        .take(SCAN_LIMIT)
        .filter_map(|mut candidate| {
            if let Some(annotation) = read_annotation(&annotations, candidate.session.id()) {
                if annotation.archived {
                    return None;
                }
                if annotation.title.is_some() {
                    candidate.title = annotation.title;
                }
            }
            if candidate.needs_title && candidate.title.is_none() {
                return None;
            }
            Some(conversation(
                candidate.session,
                candidate.title.as_deref(),
                Origin::Cli,
                candidate.updated,
            ))
        })
        .collect()
}

fn existing_conversations(folder: &Path) -> HashMap<String, SystemTime> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(
                    path = %folder.display(),
                    %error,
                    "cannot list Antigravity conversations"
                );
            }
            return HashMap::new();
        }
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            let extension = path.extension()?.to_str()?;
            if extension != "db" && extension != "pb" {
                return None;
            }
            let id = path.file_stem()?.to_str()?.to_owned();
            let metadata = entry.metadata().ok()?;
            let modified = metadata.modified().ok()?;
            (metadata.is_file() && metadata.len() > 0).then_some((id, modified))
        })
        .collect()
}

fn from_metadata(
    root: &Path,
    directory: &Path,
    canonical: Option<&Path>,
    existing: &HashMap<String, SystemTime>,
) -> (HashMap<String, Candidate>, HashSet<String>) {
    let mut candidates: HashMap<String, Candidate> = HashMap::new();
    let mut excluded = HashSet::new();
    let path = root.join("cache/conversation_metadata.json");
    let Some(bytes) = read_bounded(&path, METADATA_LIMIT) else {
        return (candidates, excluded);
    };
    let Ok(cache) = serde_json::from_slice::<MetadataCache>(&bytes) else {
        return (candidates, excluded);
    };
    for (key, entry) in cache.conversations {
        let id = entry
            .summary
            .as_ref()
            .filter(|summary| !summary.id.is_empty())
            .map_or(key.as_str(), |summary| summary.id.as_str());
        let hidden = entry.is_internal
            || entry
                .summary
                .as_ref()
                .is_some_and(|summary| summary.internal || summary.archived || summary.bot);
        if hidden {
            excluded.insert(id.to_owned());
            continue;
        }
        let Some(summary) = entry.summary.as_ref() else {
            continue;
        };
        if !summary.app_data_dir.is_empty() && summary.app_data_dir != CLI_APP_DATA_DIR {
            continue;
        }
        let Some(&file_mtime) = existing.get(id) else {
            continue;
        };
        let title = non_blank(&summary.title).or_else(|| non_blank(&summary.preview));
        if summary.num_steps == 0 && title.is_none() {
            continue;
        }
        let in_directory = summary
            .workspace_uris
            .iter()
            .filter_map(|uri| file_uri_to_path(uri))
            .any(|path| matches_directory(&path, directory, canonical));
        if !in_directory {
            continue;
        }
        let Some(session) = ResumeSession::new(AgentKind::Antigravity, id) else {
            continue;
        };
        let updated = parse_rfc3339(summary.updated_at.as_deref())
            .or_else(|| parse_rfc3339(entry.last_modified_time.as_deref()))
            .unwrap_or(file_mtime);
        let id = session.id().to_owned();
        if candidates
            .get(&id)
            .is_none_or(|kept| updated > kept.updated)
        {
            candidates.insert(
                id,
                Candidate {
                    session,
                    title,
                    updated,
                    needs_title: false,
                },
            );
        }
    }
    (candidates, excluded)
}

fn overlay_history(
    root: &Path,
    directory: &Path,
    canonical: Option<&Path>,
    existing: &HashMap<String, SystemTime>,
    excluded: &HashSet<String>,
    candidates: &mut HashMap<String, Candidate>,
) {
    let Some(tail) = read_tail(&root.join("history.jsonl"), HISTORY_TAIL) else {
        return;
    };
    let mut records: HashMap<String, HistoryRecord> = HashMap::new();
    for line in tail.split(|&byte| byte == b'\n') {
        let Ok(line) = serde_json::from_slice::<HistoryLine>(line) else {
            continue;
        };
        let (Some(id), Some(workspace)) = (line.conversation_id, line.workspace) else {
            continue;
        };
        if excluded.contains(&id)
            || !existing.contains_key(&id)
            || !matches_directory(&workspace, directory, canonical)
        {
            continue;
        }
        let record = records.entry(id).or_default();
        if let Some(time) = line.timestamp.and_then(unix_millis) {
            record.latest_time = Some(record.latest_time.map_or(time, |kept| kept.max(time)));
        }
        if line.kind.as_deref() != Some("slash_command")
            && let Some(prompt) = line.display.as_deref().and_then(non_blank)
        {
            record.latest_prompt = Some(prompt);
        }
    }
    for (id, record) in records {
        let Some(&file_mtime) = existing.get(&id) else {
            continue;
        };
        let updated = record
            .latest_time
            .map_or(file_mtime, |time| time.max(file_mtime));
        if let Some(candidate) = candidates.get_mut(&id) {
            candidate.updated = candidate.updated.max(updated);
            if candidate.title.is_none() {
                candidate.title = record.latest_prompt;
            }
            continue;
        }
        let Some(session) = ResumeSession::new(AgentKind::Antigravity, &id) else {
            continue;
        };
        let needs_title = record.latest_prompt.is_none();
        candidates.insert(
            id,
            Candidate {
                session,
                title: record.latest_prompt,
                updated,
                needs_title,
            },
        );
    }
}

/// Catches a fresh `--prompt-interactive` session recorded in `last_conversations.json` before
/// `conversation_metadata.json` refreshes, keeping it only when its annotation names it.
fn overlay_last_conversation(
    root: &Path,
    directory: &Path,
    canonical: Option<&Path>,
    existing: &HashMap<String, SystemTime>,
    excluded: &HashSet<String>,
    candidates: &mut HashMap<String, Candidate>,
) {
    let path = root.join("cache/last_conversations.json");
    let Some(bytes) = read_bounded(&path, LAST_CONVERSATIONS_LIMIT) else {
        return;
    };
    let Ok(entries) = serde_json::from_slice::<HashMap<String, serde_json::Value>>(&bytes) else {
        return;
    };
    for (workspace, value) in entries {
        let Some(id) = value.as_str() else {
            continue;
        };
        if excluded.contains(id)
            || candidates.contains_key(id)
            || !matches_directory(Path::new(&workspace), directory, canonical)
        {
            continue;
        }
        let Some(&file_mtime) = existing.get(id) else {
            continue;
        };
        let Some(session) = ResumeSession::new(AgentKind::Antigravity, id) else {
            continue;
        };
        candidates.insert(
            id.to_owned(),
            Candidate {
                session,
                title: None,
                updated: file_mtime,
                needs_title: true,
            },
        );
    }
}

fn read_annotation(annotations: &Path, id: &str) -> Option<Annotation> {
    let bytes = read_bounded(&annotations.join(format!("{id}.pbtxt")), ANNOTATION_LIMIT)?;
    let text = std::str::from_utf8(&bytes).ok()?;
    Some(parse_annotation(text))
}

/// Extracts `title:"..."` and `archived:true` from a protobuf text annotation file.
fn parse_annotation(text: &str) -> Annotation {
    let bytes = text.as_bytes();
    let mut annotation = Annotation::default();
    let mut ix = 0;
    while ix < bytes.len() {
        while ix < bytes.len() && bytes[ix].is_ascii_whitespace() {
            ix += 1;
        }
        let start = ix;
        while ix < bytes.len() && (bytes[ix].is_ascii_alphanumeric() || bytes[ix] == b'_') {
            ix += 1;
        }
        let key = &text[start..ix];
        while ix < bytes.len() && bytes[ix].is_ascii_whitespace() {
            ix += 1;
        }
        if ix >= bytes.len() || bytes[ix] != b':' {
            ix = skip_value(bytes, ix);
            continue;
        }
        ix += 1;
        while ix < bytes.len() && bytes[ix].is_ascii_whitespace() {
            ix += 1;
        }
        match key {
            "title" if ix < bytes.len() && bytes[ix] == b'"' => {
                if let Some((title, next)) = parse_pbtxt_string(bytes, ix) {
                    annotation.title = non_blank(&title);
                    ix = next;
                } else {
                    break;
                }
            }
            "archived" => {
                let value_start = ix;
                while ix < bytes.len() && bytes[ix].is_ascii_alphanumeric() {
                    ix += 1;
                }
                annotation.archived = &text[value_start..ix] == "true";
            }
            _ => ix = skip_value(bytes, ix),
        }
    }
    annotation
}

fn skip_value(bytes: &[u8], mut ix: usize) -> usize {
    if ix >= bytes.len() {
        return ix;
    }
    if bytes[ix] == b'"' {
        return parse_pbtxt_string(bytes, ix).map_or(bytes.len(), |(_, next)| next);
    }
    if bytes[ix] == b'{' {
        let mut depth = 0usize;
        while ix < bytes.len() {
            match bytes[ix] {
                b'"' => ix = parse_pbtxt_string(bytes, ix).map_or(bytes.len(), |(_, next)| next),
                b'{' => {
                    depth += 1;
                    ix += 1;
                }
                b'}' => {
                    depth = depth.saturating_sub(1);
                    ix += 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => ix += 1,
            }
        }
        return ix;
    }
    while ix < bytes.len() && !bytes[ix].is_ascii_whitespace() {
        ix += 1;
    }
    ix
}

/// Decodes one double-quoted protobuf text string starting at `ix`, supporting standard escapes
/// and octal/hex byte sequences alongside raw UTF-8.
fn parse_pbtxt_string(bytes: &[u8], mut ix: usize) -> Option<(String, usize)> {
    if *bytes.get(ix)? != b'"' {
        return None;
    }
    ix += 1;
    let mut out = Vec::new();
    while ix < bytes.len() {
        match bytes[ix] {
            b'"' => return Some((String::from_utf8(out).ok()?, ix + 1)),
            b'\\' => {
                ix += 1;
                let escaped = *bytes.get(ix)?;
                match escaped {
                    b'\\' | b'"' | b'\'' => {
                        out.push(escaped);
                        ix += 1;
                    }
                    b'n' => {
                        out.push(b'\n');
                        ix += 1;
                    }
                    b'r' => {
                        out.push(b'\r');
                        ix += 1;
                    }
                    b't' => {
                        out.push(b'\t');
                        ix += 1;
                    }
                    b'0'..=b'7' => {
                        let mut value = 0u16;
                        for _ in 0..3 {
                            let Some(&digit) = bytes.get(ix) else { break };
                            if !(b'0'..=b'7').contains(&digit) {
                                break;
                            }
                            value = value * 8 + u16::from(digit - b'0');
                            ix += 1;
                        }
                        out.push(u8::try_from(value).ok()?);
                    }
                    b'x' => {
                        let hi = hex_digit(*bytes.get(ix + 1)?)?;
                        let lo = hex_digit(*bytes.get(ix + 2)?)?;
                        out.push((hi << 4) | lo);
                        ix += 3;
                    }
                    other => {
                        out.push(other);
                        ix += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                ix += 1;
            }
        }
    }
    None
}

fn non_blank(text: &str) -> Option<String> {
    (!text.trim().is_empty()).then(|| text.to_owned())
}

fn parse_rfc3339(text: Option<&str>) -> Option<SystemTime> {
    let parsed = chrono::DateTime::parse_from_rfc3339(text?.trim()).ok()?;
    let secs = u64::try_from(parsed.timestamp()).ok()?;
    if secs > MAX_UNIX_SECS {
        return None;
    }
    let nanos = parsed.timestamp_subsec_nanos();
    UNIX_EPOCH.checked_add(Duration::new(secs, nanos))
}

fn unix_millis(millis: u64) -> Option<SystemTime> {
    let secs = millis / 1000;
    if secs > MAX_UNIX_SECS {
        return None;
    }
    UNIX_EPOCH.checked_add(Duration::from_millis(millis))
}

/// Decodes a local `file://` URI into a filesystem path.
fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri
        .strip_prefix("file://localhost")
        .or_else(|| uri.strip_prefix("file://"))?;
    let rest = rest.split(['?', '#']).next()?;
    if !rest.starts_with('/') {
        return None;
    }
    let raw = rest.as_bytes();
    let mut decoded = Vec::with_capacity(raw.len());
    let mut ix = 0;
    while ix < raw.len() {
        if raw[ix] == b'%'
            && ix + 2 < raw.len()
            && let (Some(hi), Some(lo)) = (hex_digit(raw[ix + 1]), hex_digit(raw[ix + 2]))
        {
            decoded.push((hi << 4) | lo);
            ix += 3;
            continue;
        }
        decoded.push(raw[ix]);
        ix += 1;
    }
    String::from_utf8(decoded).ok().map(PathBuf::from)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn matches_directory(candidate: &Path, directory: &Path, canonical: Option<&Path>) -> bool {
    if candidate == directory {
        return true;
    }
    let Some(resolved) = canonical else {
        return false;
    };
    candidate == resolved
        || candidate
            .canonicalize()
            .ok()
            .is_some_and(|candidate| candidate == resolved)
}

#[cfg(test)]
mod tests {
    use super::super::history::tests::scratch;
    use super::*;

    /// Captured from Antigravity CLI 1.6.5 on macOS, values replaced.
    const CLI_METADATA_ENTRY: &str = r#"{
        "summary": {
            "ID": "2429f193-cb74-4e9a-b605-d3ad7f8c7373",
            "Title": "SEO and GEO website optimization recommendations",
            "Preview": "що б ти покращив для SEO і GEO на цьому сайті?",
            "NumSteps": 274,
            "Loaded": true,
            "UpdatedAt": "2026-12-29T11:20:17.765537Z",
            "WorkspaceURIs": ["file:///Users/me/project"],
            "AppDataDir": "antigravity-cli",
            "Archived": false,
            "Internal": false,
            "Bot": false
        },
        "is_internal": false,
        "last_modified_time": "2026-12-29T12:21:15.524979389+01:00"
    }"#;

    fn id(n: u32) -> String {
        format!("2429f193-cb74-4e9a-b605-{n:012}")
    }

    fn touch_store(root: &Path, conversation_id: &str, modified: SystemTime) {
        let dir = root.join("conversations");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{conversation_id}.db"));
        std::fs::write(&path, "sqlite-placeholder").unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(modified).unwrap();
    }

    fn write_metadata(root: &Path, entries: &[(&str, String)]) {
        let cache = root.join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        let body: Vec<String> = entries
            .iter()
            .map(|(k, v)| format!("\"{k}\": {v}"))
            .collect();
        std::fs::write(
            cache.join("conversation_metadata.json"),
            format!("{{\"conversations\": {{{}}}}}", body.join(",")),
        )
        .unwrap();
    }

    fn write_annotation(root: &Path, conversation_id: &str, content: &str) {
        let dir = root.join("annotations");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{conversation_id}.pbtxt")), content).unwrap();
    }

    fn entry_for(id: &str, dir: &Path) -> String {
        CLI_METADATA_ENTRY
            .replace("2429f193-cb74-4e9a-b605-d3ad7f8c7373", id)
            .replace("/Users/me/project", dir.to_str().unwrap())
    }

    fn titles(found: &[Conversation]) -> Vec<(String, Option<String>)> {
        found
            .iter()
            .map(|item| {
                (
                    item.session().id().to_owned(),
                    item.title().map(str::to_owned),
                )
            })
            .collect()
    }

    #[test]
    fn cli_conversations_of_the_directory_are_listed_and_non_resumable_ones_are_skipped() {
        let root = scratch("agy-list");
        let project = root.join("project");
        let other = root.join("other");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let now = SystemTime::now();

        let kept = id(1);
        let preview_only = id(2);
        let desktop_app = id(3);
        let internal = id(4);
        let archived = id(5);
        let empty = id(6);
        let deleted = id(7);
        let foreign = id(8);

        for cid in [
            &kept,
            &preview_only,
            &desktop_app,
            &internal,
            &archived,
            &empty,
            &foreign,
        ] {
            touch_store(&root, cid, now);
        }

        write_metadata(
            &root,
            &[
                (&kept, entry_for(&kept, &project)),
                (
                    &preview_only,
                    entry_for(&preview_only, &project)
                        .replace("SEO and GEO website optimization recommendations", "")
                        .replace("2026-12-29T11:20:17.765537Z", "0001-01-01T00:00:00Z"),
                ),
                (
                    &desktop_app,
                    entry_for(&desktop_app, &project).replace("antigravity-cli", "antigravity"),
                ),
                (
                    &internal,
                    entry_for(&internal, &project)
                        .replace("\"is_internal\": false", "\"is_internal\": true"),
                ),
                (
                    &archived,
                    entry_for(&archived, &project)
                        .replace("\"Archived\": false", "\"Archived\": true"),
                ),
                (
                    &empty,
                    entry_for(&empty, &project)
                        .replace("SEO and GEO website optimization recommendations", "")
                        .replace("що б ти покращив для SEO і GEO на цьому сайті?", "")
                        .replace("\"NumSteps\": 274", "\"NumSteps\": 0"),
                ),
                (&deleted, entry_for(&deleted, &project)),
                (&foreign, entry_for(&foreign, &other)),
            ],
        );

        let found = conversations(&root, &project);
        assert_eq!(
            titles(&found),
            [
                (
                    preview_only,
                    Some("що б ти покращив для SEO і GEO на цьому сайті?".into())
                ),
                (
                    kept,
                    Some("SEO and GEO website optimization recommendations".into())
                ),
            ]
        );
        assert!(found.iter().all(|c| {
            c.session().agent() == AgentKind::Antigravity && c.origin() == Origin::Cli
        }));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn fresh_conversation_in_history_jsonl_uses_annotation_title_and_ignores_slash_only() {
        let root = scratch("agy-fresh");
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let store_mtime = UNIX_EPOCH + Duration::from_secs(1_798_546_000);

        let titled = id(10);
        let prompt_only = id(11);
        let slash_only = id(12);
        let archived_via_ann = id(13);
        for cid in [&titled, &prompt_only, &slash_only, &archived_via_ann] {
            touch_store(&root, cid, store_mtime);
        }

        let ws = project.to_str().unwrap();
        let history = [
            format!(
                r#"{{"display":"/model","timestamp":1798546412000,"workspace":"{ws}","conversationId":"{titled}","type":"slash_command"}}"#
            ),
            format!(
                r#"{{"display":"чомусь немає чатів","timestamp":1798546443000,"workspace":"{ws}","conversationId":"{titled}"}}"#
            ),
            format!(
                r#"{{"display":"first prompt","timestamp":1798546500000,"workspace":"{ws}","conversationId":"{prompt_only}"}}"#
            ),
            format!(
                r#"{{"display":"/clear","timestamp":1798546600000,"workspace":"{ws}","conversationId":"{slash_only}","type":"slash_command"}}"#
            ),
            format!(
                r#"{{"display":"hide me","timestamp":1798546700000,"workspace":"{ws}","conversationId":"{archived_via_ann}"}}"#
            ),
            "{not json".to_owned(),
        ];
        std::fs::write(root.join("history.jsonl"), history.join("\n") + "\n").unwrap();
        write_annotation(
            &root,
            &titled,
            r#"title:"Explain missing Antigravity chats"  last_user_view_time:{seconds:1798546775  nanos:383058000}  marked_as_unread:false"#,
        );
        write_annotation(&root, &archived_via_ann, r#"title:"Old" archived:true"#);

        let found = conversations(&root, &project);
        assert_eq!(
            titles(&found),
            [
                (prompt_only, Some("first prompt".into())),
                (titled, Some("Explain missing Antigravity chats".into())),
            ]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn internal_conversation_in_metadata_is_not_resurrected_by_history_jsonl() {
        let root = scratch("agy-internal");
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let internal = id(20);
        touch_store(&root, &internal, SystemTime::now());
        write_metadata(
            &root,
            &[(
                &internal,
                r#"{"is_internal": true, "last_modified_time": "2026-12-21T12:36:54Z"}"#.into(),
            )],
        );
        let ws = project.to_str().unwrap();
        std::fs::write(
            root.join("history.jsonl"),
            format!(
                "{{\"display\":\"prompt\",\"timestamp\":1798546443000,\"workspace\":\"{ws}\",\"conversationId\":\"{internal}\"}}\n"
            ),
        )
        .unwrap();
        assert!(conversations(&root, &project).is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn file_uris_decode_spaces_utf8_and_localhost_and_reject_remote_uris() {
        assert_eq!(
            file_uri_to_path("file:///Users/me/projects/hive"),
            Some(PathBuf::from("/Users/me/projects/hive"))
        );
        assert_eq!(
            file_uri_to_path("file:///Users/me/my%20project"),
            Some(PathBuf::from("/Users/me/my project"))
        );
        assert_eq!(
            file_uri_to_path("file:///Users/me/%D0%BF%D1%80%D0%BE%D1%94%D0%BA%D1%82"),
            Some(PathBuf::from("/Users/me/проєкт"))
        );
        assert_eq!(
            file_uri_to_path("file://localhost/Users/me/hive"),
            Some(PathBuf::from("/Users/me/hive"))
        );
        assert!(file_uri_to_path("https://example.com/hive").is_none());
        assert!(file_uri_to_path("file://other-host/hive").is_none());
    }

    #[test]
    fn pbtxt_annotations_decode_escapes_octal_utf8_and_archived_flag() {
        let parsed = parse_annotation(
            r#"title:"Fix \"quote\" \320\220"  last_user_view_time:{seconds:1 nanos:2}  archived:false"#,
        );
        assert_eq!(parsed.title.as_deref(), Some("Fix \"quote\" А"));
        assert!(!parsed.archived);

        let archived = parse_annotation("last_user_view_time: { seconds: 1 } archived: true");
        assert!(archived.archived);
        assert!(archived.title.is_none());

        let broken = parse_annotation("title:\"unterminated");
        assert!(broken.title.is_none());
    }

    #[test]
    fn missing_or_malformed_stores_degrade_to_empty() {
        let root = scratch("agy-missing");
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        assert!(conversations(&root, &project).is_empty());
        touch_store(&root, &id(30), SystemTime::now());
        std::fs::create_dir_all(root.join("cache")).unwrap();
        std::fs::write(root.join("cache/conversation_metadata.json"), "{broken").unwrap();
        assert!(conversations(&root, &project).is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn last_conversation_cache_surfaces_titled_fresh_session_only() {
        let root = scratch("agy-last-cache");
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let fresh = id(40);
        touch_store(&root, &fresh, SystemTime::now());
        std::fs::create_dir_all(root.join("cache")).unwrap();
        std::fs::write(
            root.join("cache/last_conversations.json"),
            format!("{{\"{}\": \"{fresh}\"}}", project.display()),
        )
        .unwrap();
        // Without an annotation title it could be an empty session, so stay hidden.
        assert!(conversations(&root, &project).is_empty());
        write_annotation(&root, &fresh, r#"title:"Fix build from task""#);
        assert_eq!(
            titles(&conversations(&root, &project)),
            [(fresh, Some("Fix build from task".into()))]
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
