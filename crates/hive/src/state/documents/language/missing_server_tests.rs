//! A worktree with no language server installed: the editor says so instead of offering a
//! Retry that fails again at once, and checking again after an install starts the server.
use super::{
    Family, LanguageStatus,
    trust_tests::{Opened, SERVER, Worktree, open},
};
use gpui::{TestAppContext, VisualTestContext};
use gpui_kit as gpui;
use hive_core::language_service::position;
use std::{
    fs,
    time::{Duration, Instant},
};

/// A real process answers on its own thread; this only bounds a broken test.
const STATUS_DEADLINE: Duration = Duration::from_secs(30);

/// Runs the app until the document's server has settled, either way.
fn settled(opened: &Opened, cx: &mut VisualTestContext) -> LanguageStatus {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        let status = cx.read(|cx| opened.document.read(cx).language_status(cx));
        if status != LanguageStatus::Starting {
            return status;
        }
        assert!(
            started.elapsed() < STATUS_DEADLINE,
            "the server never settled"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn a_server_that_is_not_installed_says_so_and_starts_once_it_is(cx: &mut TestAppContext) {
    // Session events come from the server's own thread, as in the app.
    cx.executor().allow_parking();
    let worktree = Worktree::new("missing-server");
    let server = worktree.root.join("node_modules/.bin").join(SERVER);
    // An npm-installed server is a `node` script: on a Mac without node it cannot start.
    let node = format!("hive-test-missing-node-{}", std::process::id());
    fs::write(&server, format!("#!/usr/bin/env {node}\n")).unwrap();
    let (opened, cx) = open(cx, &worktree, "a.ts", false, true);

    let LanguageStatus::NotInstalled {
        family,
        output,
        install: None,
    } = settled(&opened, cx)
    else {
        panic!("a missing program is not a crash to retry");
    };
    assert_eq!(family, Family::TypeScript);
    assert!(output.contains(&node), "{output}");

    // Installed now: answers `initialize`, then reads until Hive stops it. Not `exec cat`:
    // the shell keeps its stdout open, since a closed one is a server that stopped.
    let marker = worktree.marker(SERVER);
    let body = r#"{"jsonrpc":"2.0","id":0,"result":{"capabilities":{"textDocumentSync":1}}}"#;
    fs::write(
        &server,
        format!(
            "#!/bin/sh\n: > '{}'\nprintf 'Content-Length: {}\\r\\n\\r\\n%s' '{body}'\ncat >/dev/null\n",
            marker.display(),
            body.len()
        ),
    )
    .unwrap();
    let session = cx.read(|cx| opened.document.read(cx).language.clone().unwrap());
    session.update(cx, |session, cx| session.retry(cx));
    assert_eq!(settled(&opened, cx), LanguageStatus::Ready);
    worktree.assert_ran(SERVER);
    // The new server has the open buffer, so editor features work without reopening it.
    let uri = position::uri(&worktree.root.join("a.ts")).unwrap();
    assert_eq!(
        cx.read(|cx| session.read(cx).document_version(&uri)),
        Some(1)
    );
}
