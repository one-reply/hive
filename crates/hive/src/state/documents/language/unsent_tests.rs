//! A full queue to the language server refuses a notification. An edit is sent again as the
//! document's full text on the next sync; a close or a save would be gone for good.
use super::{LanguageSession, RESYNC_DELAY};
use gpui::{AppContext as _, Entity, TestAppContext};
use gpui_kit as gpui;
use gpui_kit::component::input::Rope;
use hive_core::host::Host;
use hive_core::language_service::{Error, Family, Outbox, Session, position};
use lsp_types::{
    ServerCapabilities, TextDocumentSyncCapability, TextDocumentSyncKind, TextDocumentSyncOptions,
    TextDocumentSyncSaveOptions,
};
use std::path::Path;

/// A session whose server queue holds one message at a time.
fn busy_session(cx: &mut TestAppContext) -> (Entity<LanguageSession>, Outbox) {
    cx.update(|cx| detached_session(Path::new("/repo"), 1, false, cx))
}

pub(super) fn detached_session(
    root: &Path,
    capacity: usize,
    include: bool,
    cx: &mut gpui::App,
) -> (Entity<LanguageSession>, Outbox) {
    let (client, outbox) = Session::detached(capacity);
    let session = cx.new(|_| LanguageSession {
        host: Host::Local,
        root: root.into(),
        family: Family::TypeScript,
        capabilities: Some(ServerCapabilities {
            text_document_sync: Some(TextDocumentSyncCapability::Options(
                TextDocumentSyncOptions {
                    open_close: Some(true),
                    change: Some(TextDocumentSyncKind::FULL),
                    save: Some(if include {
                        TextDocumentSyncSaveOptions::SaveOptions(lsp_types::SaveOptions {
                            include_text: Some(true),
                        })
                    } else {
                        TextDocumentSyncSaveOptions::Supported(true)
                    }),
                    ..Default::default()
                },
            )),
            ..Default::default()
        }),
        error: None,
        diagnostics: Default::default(),
        diagnostics_limited: false,
        client,
        generation: 0,
        last_version: 0,
        documents: Default::default(),
        unsent: Default::default(),
        install: Default::default(),
        _events: None,
        _resync: None,
    });
    (session, outbox)
}

fn wait_out_the_resync(cx: &mut TestAppContext) {
    cx.executor().advance_clock(RESYNC_DELAY);
    cx.run_until_parked();
}

#[gpui::test]
fn reopening_an_unchanged_uri_on_the_same_server_invalidates_its_previous_version(
    cx: &mut TestAppContext,
) {
    let (session, outbox) = busy_session(cx);
    let path = Path::new("/repo/a.ts");
    let uri = position::uri(path).unwrap();
    let other = Path::new("/repo/b.ts");
    let text = Rope::from("unchanged");
    session.update(cx, |session, cx| {
        session.sync(uri.clone(), path, &text).unwrap();
        let first = session.synchronized_revision(&uri).unwrap();
        assert_eq!(outbox.take(), Some("textDocument/didOpen"));
        session
            .sync(position::uri(other).unwrap(), other, &text)
            .unwrap();
        assert_eq!(outbox.take(), Some("textDocument/didOpen"));
        session.close(&uri, cx);
        assert_eq!(outbox.take(), Some("textDocument/didClose"));
        session.sync(uri.clone(), path, &text).unwrap();
        let reopened = session.synchronized_revision(&uri).unwrap();
        assert_eq!(first.0, reopened.0);
        assert!(reopened.1 > first.1);
    });
}

#[gpui::test]
fn a_save_and_a_close_the_full_queue_refused_reach_the_server_in_order(cx: &mut TestAppContext) {
    let (session, outbox) = busy_session(cx);
    let uri = position::uri(Path::new("/repo/a.ts")).unwrap();
    let path = Path::new("a.ts");
    let sync = |session: &mut LanguageSession| session.sync(uri.clone(), path, &Rope::from("one"));
    session.update(cx, |session, _| {
        sync(session).unwrap();
    });
    session.update(cx, |session, cx| {
        session.saved(uri.clone(), path, &Rope::from("one"), cx);
        session.close(&uri, cx);
    });
    assert_eq!(outbox.take(), Some("textDocument/didOpen"));

    // Opened again while the queue has room but the session still owes the save and the
    // close: those go first, and the open waits for a later sync.
    session.update(cx, |session, _| {
        assert!(matches!(sync(session), Err(Error::Busy)));
    });
    assert_eq!(outbox.take(), Some("textDocument/didSave"));
    wait_out_the_resync(cx);
    assert_eq!(outbox.take(), Some("textDocument/didClose"));
    wait_out_the_resync(cx);
    assert_eq!(outbox.take(), None);

    session.update(cx, |session, _| {
        sync(session).unwrap();
    });
    assert_eq!(outbox.take(), Some("textDocument/didOpen"));
}

#[gpui::test]
fn a_busy_server_receives_the_saved_version_before_save_and_close(cx: &mut TestAppContext) {
    let (session, outbox) = busy_session(cx);
    let uri = position::uri(Path::new("/repo/a.ts")).unwrap();
    let path = Path::new("a.ts");
    session.update(cx, |session, cx| {
        session
            .sync(uri.clone(), path, &Rope::from("first"))
            .unwrap();
        session.saved(uri.clone(), path, &Rope::from("second"), cx);
        session.close(&uri, cx);
    });
    cx.run_until_parked();
    assert_eq!(outbox.take(), Some("textDocument/didOpen"));
    wait_out_the_resync(cx);
    let (method, params) = outbox.notification().unwrap();
    assert_eq!(method, "textDocument/didChange");
    assert_eq!(params["contentChanges"][0]["text"], "second");
    wait_out_the_resync(cx);
    assert_eq!(outbox.take(), Some("textDocument/didSave"));
    wait_out_the_resync(cx);
    assert_eq!(outbox.take(), Some("textDocument/didClose"));
    assert!(session.read_with(cx, |s, _| s.documents.is_empty() && s.unsent.is_empty()));
}
