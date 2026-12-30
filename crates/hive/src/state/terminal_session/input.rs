use super::{SessionEvent, TerminalSession};
use gpui_kit::{ClipboardEntry, ClipboardItem, Context};
use hive_core::agent::reference::CodeReference;
use hive_core::terminal::paste;
use hive_core::{host::Host, projects::Target};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

pub(super) enum Input {
    Bytes(Vec<u8>),
    Text(String),
    Image(Vec<u8>),
}

impl TerminalSession {
    pub(crate) fn write_input(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.enqueue_input(Input::Bytes(bytes), cx);
    }

    pub(crate) fn paste_transcript(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(terminal) = self.terminal().filter(|_| !self.exited) else {
            return false;
        };
        let input = if text.chars().any(char::is_control) {
            // Plain paste turns newlines into Enter. A pending image can outlast bracketed mode.
            if self.paste_task.is_some() || !self.pending_input.is_empty() {
                return false;
            }
            let Some(bytes) = hive_core::agent::draft::paste_bytes(text, terminal.mode()) else {
                return false;
            };
            Input::Bytes(bytes)
        } else {
            Input::Text(text.to_owned())
        };
        self.enqueue_input(input, cx);
        true
    }

    pub(crate) fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let directory = self.directory.as_deref();
        let input = match reference_text(&item, &self.host, self.worktree.as_deref(), directory) {
            Some(text) => Ok(Some(Input::Text(text))),
            None => clipboard_input(item, &self.host),
        };
        match input {
            Ok(Some(input)) => self.enqueue_input(input, cx),
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(%error, "could not paste copied files");
                cx.emit(SessionEvent::PasteFailed(error));
            }
        }
    }

    /// Files dragged from the Files panel of any worktree on this terminal's host.
    pub(crate) fn accepts_file_drop(&self, target: &Target) -> bool {
        target.host == self.host && self.is_running()
    }

    /// Files dragged from Finder or the desktop live on this Mac.
    pub(crate) fn accepts_external_drop(&self) -> bool {
        self.host.is_local() && self.is_running()
    }

    pub(crate) fn is_running(&self) -> bool {
        !self.exited && self.terminal().is_some()
    }

    /// Relative to the terminal's directory inside the same local worktree, absolute otherwise.
    pub(crate) fn insert_file_references(
        &mut self,
        target: &Target,
        paths: &[PathBuf],
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !self.accepts_file_drop(target) {
            return Err("Drop the file into a running terminal on the same host.".into());
        }
        let references = if self.host.is_local()
            && same_worktree(&self.host, target, self.worktree.as_deref())
        {
            let directory = self.directory.as_deref().unwrap_or(&target.path);
            paste::file_references(&target.path, paths, directory)
        } else {
            paste::absolute_references(&target.path, paths)
        };
        let references = references.map_err(|error| error.to_string())?;
        self.enqueue_input(Input::Text(references), cx);
        Ok(())
    }

    pub(crate) fn insert_external_paths(
        &mut self,
        paths: &[PathBuf],
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !self.is_running() {
            return Err("Drop the file into a running terminal.".into());
        }
        let text = external_paths_text(paths, &self.host)?;
        self.enqueue_input(Input::Text(text), cx);
        Ok(())
    }

    pub(super) fn enqueue_input(&mut self, input: Input, cx: &mut Context<Self>) {
        // Typing after the menu request invalidates its foreground snapshot.
        self.launch_task = None;
        if self.exited || self.terminal().is_none() {
            return;
        }
        self.typed_at = Some(std::time::Instant::now());
        if self
            .terminal()
            .is_some_and(|terminal| terminal.clear_selection())
        {
            cx.notify();
        }
        if !self.host.is_local() && matches!(input, Input::Image(_)) {
            cx.emit(SessionEvent::PasteFailed(
                "Image upload to SSH terminals is not available yet.".into(),
            ));
            return;
        }
        self.pending_input.push_back(input);
        self.flush_input(cx);
    }

    fn flush_input(&mut self, cx: &mut Context<Self>) {
        if self.paste_task.is_some() {
            return;
        }
        while let Some(input) = self.pending_input.pop_front() {
            let Some(terminal) = self.terminal().filter(|_| !self.exited) else {
                self.pending_input.clear();
                return;
            };
            let bytes = match input {
                Input::Bytes(bytes) => bytes,
                Input::Text(text) => paste::text_bytes(&text, terminal.mode()),
                Input::Image(bytes) => {
                    self.start_image_paste(bytes, cx);
                    return;
                }
            };
            terminal.scroll_to_bottom();
            #[cfg(test)]
            let sent = bytes.clone();
            terminal.write(bytes);
            #[cfg(test)]
            self.written.extend(sent);
        }
    }

    fn start_image_paste(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let save = cx.background_executor().spawn(async move {
            let result = paste::save_image(&bytes).and_then(|path| paste::quoted_path(&path));
            if let Err(error) = &result {
                tracing::error!(%error, "could not paste clipboard image");
            }
            result
        });
        self.paste_task = Some(cx.spawn(async move |this, cx| {
            let result = save.await;
            // The weak entity keeps a late image from reaching a closed or different pane.
            let _ = this.update(cx, |this, cx| {
                this.paste_task = None;
                if this.exited || this.terminal().is_none() {
                    this.pending_input.clear();
                    return;
                }
                match result {
                    Ok(path) => this.pending_input.push_front(Input::Text(path)),
                    Err(error) => {
                        discard_submissions(&mut this.pending_input);
                        cx.emit(SessionEvent::PasteFailed(format!(
                            "{error}. Paste the image again before pressing Enter."
                        )));
                    }
                }
                this.flush_input(cx);
            });
        }));
    }
}

fn same_worktree(host: &Host, target: &Target, worktree: Option<&Path>) -> bool {
    target.host == *host && worktree == Some(target.path.as_path())
}

/// Lines copied with "Copy lines for agent", named for a terminal of `worktree` in
/// `directory`: relative to the directory when the lines are in the same worktree.
fn reference_text(
    item: &ClipboardItem,
    host: &Host,
    worktree: Option<&Path>,
    directory: Option<&Path>,
) -> Option<String> {
    let [ClipboardEntry::String(string)] = item.entries() else {
        return None;
    };
    let reference: CodeReference = string.metadata_json()?;
    let worktree = worktree?;
    Some(reference.to_text_in(host, worktree, directory.unwrap_or(worktree)))
}

fn clipboard_input(item: ClipboardItem, host: &Host) -> Result<Option<Input>, String> {
    if item
        .entries()
        .iter()
        .any(|entry| matches!(entry, ClipboardEntry::Image(_)))
    {
        return Ok(item.into_entries().find_map(|entry| match entry {
            ClipboardEntry::Image(image) => Some(Input::Image(image.bytes)),
            _ => None,
        }));
    }
    // Finder also offers the bare file names as text, which no agent can resolve.
    let copied_files = item.entries().iter().find_map(|entry| match entry {
        ClipboardEntry::ExternalPaths(paths) => Some(paths.paths()),
        _ => None,
    });
    let Some(paths) = copied_files else {
        return Ok(item.text().map(Input::Text));
    };
    external_paths_text(paths, host).map(|text| Some(Input::Text(text)))
}

/// Files copied or dragged from Finder, as quoted absolute paths on this Mac.
fn external_paths_text(paths: &[PathBuf], host: &Host) -> Result<String, String> {
    if !host.is_local() {
        return Err("Files from Finder are on this Mac, not on the SSH host.".into());
    }
    paste::quoted_paths(paths).map_err(|error| error.to_string())
}

fn discard_submissions(pending: &mut VecDeque<Input>) {
    // Enter, Ctrl+J and Alt+Enter must not submit a prompt whose image failed to save.
    pending.retain(|input| !matches!(input, Input::Bytes(bytes) if submits(bytes)));
}

/// Whether `bytes` are what Enter or Ctrl+J sends, with other modifiers or without: in xterm's
/// encoding, or in the kitty protocol's (`CSI 13 ; … u`, `CSI 106 ; 5 … u`).
fn submits(bytes: &[u8]) -> bool {
    let kitty = |key: &[u8]| {
        bytes
            .strip_prefix(key)
            .is_some_and(|rest| rest.ends_with(b"u"))
    };
    matches!(bytes, b"\r" | b"\n" | b"\x1b\r") || kitty(b"\x1b[13;") || kitty(b"\x1b[106;5")
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit as gpui;
    use gpui_kit::{ExternalPaths, Image, ImageFormat};
    use hive_core::agent::reference::Version;

    #[gpui::test]
    fn multiline_dictation_cannot_wait_behind_an_image_paste(cx: &mut gpui::TestAppContext) {
        use alacritty_terminal::vte::ansi::Processor;
        use gpui::AppContext as _;
        use hive_core::terminal::{Terminal, TerminalSize};

        let terminal = Terminal::spawn(None, Some("/bin/cat"), TerminalSize::new(80, 24)).unwrap();
        let mut parser: Processor = Processor::new();
        parser.advance(&mut *terminal.term().lock(), b"\x1b[?2004h");
        let session = cx.new(|_| TerminalSession::for_test(terminal));
        session.update(cx, |session, cx| {
            session.paste_task = Some(gpui::Task::ready(()));
            assert!(!session.paste_transcript("one\ntwo", cx));
            assert!(session.paste_transcript("plain", cx));
            assert!(session.written.is_empty());
            parser.advance(
                &mut *session.terminal().unwrap().term().lock(),
                b"\x1b[?2004l",
            );
            session.paste_task = None;
            session.flush_input(cx);
            assert_eq!(session.written, b"plain");
        });
    }

    #[test]
    fn file_drops_only_target_the_same_local_worktree() {
        let mut target = Target {
            project: "/repo".into(),
            path: "/repo-worktrees/feature".into(),
            host: Host::Local,
        };
        assert!(same_worktree(&Host::Local, &target, Some(&target.path)));
        assert!(!same_worktree(&Host::Local, &target, Some(&target.project)));
        assert!(!same_worktree(
            &Host::Local,
            &target,
            Some(Path::new("/other"))
        ));
        assert!(!same_worktree(&Host::Local, &target, None));
        target.host = Host::Ssh {
            target: "remote".into(),
        };
        assert!(!same_worktree(&Host::Local, &target, Some(&target.path)));
    }

    #[test]
    fn copied_lines_are_relative_to_a_terminal_of_their_worktree() {
        let reference = CodeReference::new(
            Host::Local,
            Path::new("/repo"),
            Path::new("src/app.js"),
            3..=4,
            Version::Worktree,
        )
        .unwrap();
        let item = ClipboardItem::new_string_with_metadata(
            reference.to_text(),
            serde_json::to_string(&reference).unwrap(),
        );
        let paste = |worktree: &str, directory: Option<&str>| {
            reference_text(
                &item,
                &Host::Local,
                Some(Path::new(worktree)),
                directory.map(Path::new),
            )
        };
        assert_eq!(paste("/repo", None).as_deref(), Some("@src/app.js#L3-4 "));
        assert_eq!(
            paste("/repo", Some("/repo/src")).as_deref(),
            Some("@app.js#L3-4 ")
        );
        assert_eq!(
            paste("/other", None).as_deref(),
            Some("@/repo/src/app.js#L3-4 ")
        );
    }

    #[test]
    fn other_clipboards_paste_as_they_are() {
        let host = Host::Local;
        let worktree = Some(Path::new("/repo"));
        let text = ClipboardItem::new_string("@src/app.js#L3".into());
        assert_eq!(reference_text(&text, &host, worktree, None), None);
        // Zed-based editors write their own metadata under the same pasteboard type.
        let zed = ClipboardItem::new_string_with_metadata("x".into(), "[{\"len\":1}]".into());
        assert_eq!(reference_text(&zed, &host, worktree, None), None);
    }

    #[test]
    fn snapshots_image_bytes_and_preserves_text_clipboards() {
        let item = ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]));
        assert!(
            matches!(clipboard_input(item, &Host::Local), Ok(Some(Input::Image(bytes))) if bytes == [1, 2, 3])
        );
        assert!(matches!(
            clipboard_input(ClipboardItem::new_string("one\ntwo".into()), &Host::Local),
            Ok(Some(Input::Text(text))) if text == "one\ntwo"
        ));
    }

    /// GPUI also adds Finder's bare file names as a string entry, which only the
    /// macOS pasteboard can build; the paths entry is what must win over it.
    fn finder_copy(paths: &[&str]) -> ClipboardItem {
        let paths = paths.iter().map(PathBuf::from).collect();
        ClipboardEntry::ExternalPaths(ExternalPaths(paths)).into()
    }

    #[test]
    fn finder_files_paste_as_quoted_absolute_paths_instead_of_bare_names() {
        let item = finder_copy(&["/Users/me/Desktop/Screenshot 1.png", "/tmp/notes.md"]);
        assert!(matches!(
            clipboard_input(item, &Host::Local),
            Ok(Some(Input::Text(text))) if text == "'/Users/me/Desktop/Screenshot 1.png' /tmp/notes.md "
        ));
    }

    #[test]
    fn finder_files_are_refused_in_ssh_terminals_and_on_invalid_paths() {
        let ssh = Host::Ssh {
            target: "remote".into(),
        };
        assert!(clipboard_input(finder_copy(&["/tmp/a.png"]), &ssh).is_err());
        assert!(clipboard_input(finder_copy(&["/tmp/line\n.png"]), &Host::Local).is_err());
    }

    #[test]
    fn failed_image_keeps_typing_and_other_pastes_but_removes_queued_submit_keys() {
        let mut pending = VecDeque::from([
            Input::Bytes(b"a".to_vec()),
            Input::Bytes(b"\r".to_vec()),
            Input::Text("pasted text".into()),
            Input::Image(vec![2]),
            Input::Bytes(b"\x1b[D".to_vec()),
            Input::Bytes(b"\x1b\r".to_vec()),
            Input::Bytes(b"\n".to_vec()),
            // The same keys in the kitty protocol: Shift+Enter, Option+Enter held, Ctrl+J.
            Input::Bytes(b"\x1b[13;2u".to_vec()),
            Input::Bytes(b"\x1b[13;3:2u".to_vec()),
            Input::Bytes(b"\x1b[106;5u".to_vec()),
        ]);
        discard_submissions(&mut pending);
        assert_eq!(pending.len(), 4);
        assert!(matches!(pending.pop_front(), Some(Input::Bytes(bytes)) if bytes == b"a"));
        assert!(matches!(pending.pop_front(), Some(Input::Text(text)) if text == "pasted text"));
        assert!(matches!(pending.pop_front(), Some(Input::Image(bytes)) if bytes == [2]));
        assert!(matches!(pending.pop_front(), Some(Input::Bytes(bytes)) if bytes == b"\x1b[D"));

        // Shift+F3 and Option+J share their numbers with Enter and Ctrl+J, and are neither.
        assert!(!submits(b"\x1b[13;2~"));
        assert!(!submits(b"\x1b[106;3u"));
    }
}
