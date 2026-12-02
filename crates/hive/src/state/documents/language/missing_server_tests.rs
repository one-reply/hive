//! A worktree with no language server or formatter installed: the editor says so instead of
//! failing again at once, reports a failed install, and starts the server or formats once an
//! install succeeds.
use super::{
    Family, InstallOutcome, LanguageStatus,
    trust_tests::{Opened, SERVER, Worktree, open},
};
use crate::state::documents::FormatterSetup;
use gpui::{TestAppContext, VisualTestContext};
use gpui_kit as gpui;
use hive_core::{
    formatting::Formatter,
    host::Host,
    language_service::{Error, position},
};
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
fn a_missing_server_reports_a_failed_install_and_starts_after_one_succeeds(
    cx: &mut TestAppContext,
) {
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
    let session = cx.read(|cx| opened.document.read(cx).language.clone().unwrap());

    // An installer that fails leaves the server missing and says why.
    let refused = "exit status 243: npm error code EACCES".to_owned();
    session.update(cx, |session, cx| {
        session.installed(
            Err(Error::Install {
                host: Host::Local,
                family,
                message: refused.clone(),
            }),
            cx,
        )
    });
    assert_eq!(
        settled(&opened, cx),
        LanguageStatus::NotInstalled {
            family,
            output: output.clone(),
            install: Some(InstallOutcome::Failed(refused)),
        }
    );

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
    // One that succeeds starts the server, and the failure before it no longer shows.
    session.update(cx, |session, cx| session.installed(Ok(()), cx));
    assert_eq!(settled(&opened, cx), LanguageStatus::Ready);
    assert!(cx.read(|cx| session.read(cx).install.outcome().is_none()));
    worktree.assert_ran(SERVER);
    // The new server has the open buffer, so editor features work without reopening it.
    let uri = position::uri(&worktree.root.join("a.ts")).unwrap();
    assert_eq!(
        cx.read(|cx| session.read(cx).document_version(&uri)),
        Some(1)
    );
}

/// Formats the document and waits for the formatter, which runs as a real process.
fn format(opened: &Opened, cx: &mut VisualTestContext) {
    opened
        .document
        .update_in(cx, |document, window, cx| document.format(window, cx));
    format_settled(opened, cx);
}

/// Stands in for the installer: its result lands as a real one's would.
fn installed(opened: &Opened, result: Result<(), String>, cx: &mut VisualTestContext) {
    opened.document.update_in(cx, |document, window, cx| {
        document.formatter_setup = FormatterSetup::Installing {
            formatter: Formatter::Prettier,
            output: "not found".into(),
            _installer: gpui::Task::ready(()),
        };
        document.formatter_installed(result, window, cx);
    });
}

#[gpui::test]
fn a_missing_formatter_reports_a_failed_install_and_formats_after_one_succeeds(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let worktree = Worktree::new("missing-formatter");
    let prettier = worktree.root.join("node_modules/.bin/prettier");
    let node = format!("hive-test-missing-node-{}", std::process::id());
    fs::write(&prettier, format!("#!/usr/bin/env {node}\n")).unwrap();
    let (opened, cx) = open(cx, &worktree, "a.ts", false, true);

    format(&opened, cx);
    cx.read(|cx| {
        let document = opened.document.read(cx);
        let FormatterSetup::Missing {
            formatter: Formatter::Prettier,
            output,
            install: None,
        } = &document.formatter_setup
        else {
            panic!("a missing formatter is not a failed one");
        };
        assert!(output.contains(&node), "{output}");
        let said = document.format_error.as_deref().unwrap_or_default();
        assert!(said.starts_with("Prettier is not installed."), "{said}");
    });

    installed(
        &opened,
        Err("exit status 243: npm error code EACCES".into()),
        cx,
    );
    cx.read(|cx| {
        assert!(matches!(
            &opened.document.read(cx).formatter_setup,
            FormatterSetup::Missing { install: Some(InstallOutcome::Failed(reason)), .. }
                if reason == "exit status 243: npm error code EACCES"
        ));
    });

    // Installed now: the format the user asked for runs at once.
    fs::write(&prettier, "#!/bin/sh\nprintf 'formatted\\n'\n").unwrap();
    installed(&opened, Ok(()), cx);
    format_settled(&opened, cx);
    cx.read(|cx| {
        let document = opened.document.read(cx);
        assert!(matches!(
            document.formatter_setup,
            FormatterSetup::Available
        ));
        assert_eq!(document.format_error, None);
        assert_eq!(document.editor.read(cx).text().to_string(), "formatted\n");
    });
}

/// Waits for the format in flight, which runs as a real process.
fn format_settled(opened: &Opened, cx: &mut VisualTestContext) {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if !cx.read(|cx| opened.document.read(cx).formatting) {
            return;
        }
        assert!(
            started.elapsed() < STATUS_DEADLINE,
            "formatting never ended"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
