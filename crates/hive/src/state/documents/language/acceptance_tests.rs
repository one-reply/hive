//! Exercise the actual editor, deferred LSP response and undo stack with captured server output.
use super::{Document, Family, LanguageSession, OpenFile, Session, Store, Target};
use crate::state::documents::language_features;
use gpui::component::input::{Editor, EditorState, RopeExt as _};
use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Styled as _, TestAppContext, WeakEntity, Window, div,
};
use gpui_kit as gpui;
use hive_core::{files::Snapshot, host::Host, language_service::Outbox};
use lsp_types::ServerCapabilities;
use serde_json::{Value, json};
use std::path::Path;

struct Harness(Entity<EditorState>, Entity<Document>);
impl Render for Harness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .capture_action(crate::ui::editor_panel::import_menu::accept_on_enter(
                self.1.clone(),
            ))
            .capture_action(crate::ui::editor_panel::suggestions::accept_fix_on_enter(
                self.0.clone(),
            ))
            .child(Editor::new(&self.0))
    }
}

fn mount<'a>(
    source: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<Document>, Outbox, &'a mut gpui::VisualTestContext) {
    let capabilities = json!({
        "textDocumentSync": 1,
        "codeActionProvider": {"resolveProvider": true},
        "completionProvider": {"resolveProvider": true, "triggerCharacters": ["."]}
    });
    mount_file("src/Demo.tsx", Family::TypeScript, capabilities, source, cx)
}

/// Opens `path` with `source` in an editor whose language server declares `capabilities`
/// and answers through the returned outbox.
fn mount_file<'a>(
    path: &str,
    family: Family,
    capabilities: Value,
    source: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<Document>, Outbox, &'a mut gpui::VisualTestContext) {
    cx.update(gpui::init);
    let (client, outbox) = Session::detached(32);
    let mut doc = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let capabilities = serde_json::from_value::<ServerCapabilities>(capabilities).unwrap();
        let session = cx.new(|_| LanguageSession {
            host: Host::Local,
            root: "/project/ts".into(),
            family,
            capabilities: Some(capabilities),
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
        let store = cx.new(Store::with_held_recovery);
        let request = OpenFile {
            target: Target {
                host: Host::Local,
                project: "/project/ts".into(),
                path: "/project/ts".into(),
            },
            path: path.into(),
            position: None,
            preview: false,
            placement: Default::default(),
        };
        let document = cx.new(|cx| {
            Document::isolated_for_test(request, store, WeakEntity::new_invalid(), window, cx)
        });
        document.update(cx, |doc, cx| {
            doc.base = Some(Snapshot::parse(Path::new(path), source.as_bytes()).unwrap());
            doc.editor
                .update(cx, |editor, cx| editor.set_value(source, window, cx));
            doc.attach_language(session, cx);
        });
        language_features::install(&document, WeakEntity::new_invalid(), cx);
        doc = Some(document.clone());
        let view = cx.new(|cx| Harness(document.read(cx).editor.clone(), document.clone()));
        gpui::base::Root::new(view, window, cx)
    });
    let doc = doc.unwrap();
    assert_eq!(outbox.take(), Some("textDocument/didOpen"));
    (doc, outbox, cx)
}

#[gpui::test]
fn a_deferred_autoimport_is_one_undo_and_a_stale_reply_cannot_overwrite_typing(
    cx: &mut TestAppContext,
) {
    let fixture: Value = serde_json::from_str(include_str!(
        "../language_features/fixtures/typescript-autoimport.json"
    ))
    .unwrap();
    let source = fixture["source"].as_str().unwrap();
    let (doc, outbox, cx) = mount(&source[..source.len() - 1], cx);
    let editor = cx.read(|cx| doc.read(cx).editor.clone());
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.focus(window, cx);
            editor.set_cursor_position(
                editor.text().offset_to_position(source.len() - 1),
                window,
                cx,
            );
        });
        window.draw(cx).clear(cx);
    });
    for stale in [false, true] {
        if stale {
            cx.update(|window, cx| {
                editor.update(cx, |editor, cx| {
                    editor.set_cursor_position(
                        editor.text().offset_to_position(source.len()),
                        window,
                        cx,
                    );
                    editor.show_completions(window, cx);
                });
            });
        } else {
            cx.simulate_keystrokes("t");
            assert_eq!(outbox.take(), Some("textDocument/didChange"));
        }
        let (method, params) = outbox.respond(json!([fixture["initial"]])).unwrap();
        assert_eq!(method, "textDocument/completion");
        assert_eq!(params["context"], json!({"triggerKind":1}));
        cx.run_until_parked();
        assert!(cx.read(|cx| doc.read(cx).import_menu.is_some()));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        if stale {
            cx.update(|window, cx| {
                editor.update(cx, |editor, cx| {
                    editor.set_value("a".repeat(source.len()), window, cx);
                    editor.set_cursor_position(
                        editor.text().offset_to_position(source.len()),
                        window,
                        cx,
                    );
                })
            });
        }
        let (method, params) = outbox.respond(fixture["resolved"].clone()).unwrap();
        assert_eq!(method, "completionItem/resolve");
        assert_eq!(params["data"], fixture["initial"]["data"]);
        cx.run_until_parked();
        if stale {
            cx.read(|cx| assert_eq!(editor.read(cx).text().to_string(), "a".repeat(source.len())));
        } else {
            cx.read(|cx| {
                assert_eq!(
                    editor.read(cx).text().to_string(),
                    "import { Button } from \"./Button\";\n\nexport const Demo = () => <Button"
                )
            });
            cx.simulate_keystrokes("cmd-z");
            cx.read(|cx| assert_eq!(editor.read(cx).text().to_string(), source));
        }
    }
}

#[gpui::test]
fn closing_the_last_panel_dismisses_an_autoimport_and_releases_its_client_without_focus_out(
    cx: &mut TestAppContext,
) {
    let fixture: Value = serde_json::from_str(include_str!(
        "../language_features/fixtures/typescript-autoimport.json"
    ))
    .unwrap();
    let source = fixture["source"].as_str().unwrap();
    let (doc, outbox, cx) = mount(&source[..source.len() - 1], cx);
    let editor = cx.read(|cx| doc.read(cx).editor.clone());
    cx.update(|window, cx| {
        doc.update(cx, |d, cx| d.panel_added(cx));
        editor.update(cx, |e, cx| {
            e.focus(window, cx);
            e.set_cursor_position(e.text().offset_to_position(source.len() - 1), window, cx);
        });
    });
    cx.simulate_keystrokes("t");
    assert_eq!(outbox.take(), Some("textDocument/didChange"));
    assert_eq!(
        outbox.respond(json!([fixture["initial"]])).unwrap().0,
        "textDocument/completion"
    );
    cx.run_until_parked();
    assert!(cx.read(|cx| doc.read(cx).import_menu.is_some()));
    doc.update(cx, |d, cx| d.panel_removed(cx));
    cx.run_until_parked();
    assert!(cx.read(|cx| doc.read(cx).import_menu.is_none()));
    assert!(outbox.is_closed());
}

#[gpui::test]
fn a_resolved_typescript_quick_fix_through_the_editor_requires_one_undo(cx: &mut TestAppContext) {
    let capture: Value = serde_json::from_str(include_str!(
        "../language_features/fixtures/typescript-fix.json"
    ))
    .unwrap();
    let source = "export const Demo = () => Button(\"a\", 1);";
    let (doc, outbox, cx) = mount("", cx);
    let editor = cx.read(|cx| doc.read(cx).editor.clone());
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_value(source, window, cx);
            editor.focus(window, cx);
            editor.set_cursor_position(
                editor
                    .text()
                    .offset_to_position(source.find("Button").unwrap()),
                window,
                cx,
            );
        });
        doc.update(cx, |doc, _| {
            doc.diagnostics = serde_json::from_value(capture["diagnostics"].clone()).unwrap();
        });
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.dispatch_action(gpui::base::input::ToggleCodeActions);
    cx.run_until_parked();
    assert_eq!(outbox.take(), Some("textDocument/didChange"));
    let unresolved = json!({"title":capture["title"], "kind":"quickfix", "data":{"fix":42}});
    let (method, params) = outbox.respond(json!([unresolved])).unwrap();
    assert_eq!(method, "textDocument/codeAction");
    assert_eq!(params["context"]["diagnostics"][0]["code"], 2304);
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.read(|cx| editor.read(cx).code_action_menu_state().open));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let (method, params) = outbox.respond(capture).unwrap();
    assert_eq!(method, "codeAction/resolve");
    assert_eq!(params["data"]["fix"], 42);
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(
            editor.read(cx).text().to_string(),
            format!("import {{ Button }} from \"./Button\";\n\n{source}")
        )
    });
    cx.simulate_keystrokes("cmd-z");
    cx.read(|cx| assert_eq!(editor.read(cx).text().to_string(), source));
}

#[gpui::test]
fn a_dismissed_or_empty_quick_fix_does_not_hold_the_old_server(test: &mut TestAppContext) {
    for response in [
        json!([]),
        json!([{"title":"Rename constant", "kind":"quickfix", "data":{"fix":42}}]),
    ] {
        let has_actions = !response.as_array().unwrap().is_empty();
        let (doc, outbox, cx) = mount("const name = 1;", test);
        let editor = cx.read(|cx| doc.read(cx).editor.clone());
        cx.update(|window, cx| editor.update(cx, |editor, cx| editor.focus(window, cx)));
        cx.dispatch_action(gpui::base::input::ToggleCodeActions);
        cx.run_until_parked();
        assert_eq!(
            outbox.respond(response).unwrap().0,
            "textDocument/codeAction"
        );
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(editor.read(cx).code_action_menu_state().open, has_actions);
            editor.update(cx, |editor, cx| editor.dismiss_code_action_overlay(cx));
            if has_actions {
                let session = doc.read(cx).language.clone().unwrap();
                session.update(cx, |s, _| {
                    s.client = Session::detached(32).0;
                    s.reset_sync_state();
                });
            } else {
                doc.update(cx, |doc, cx| doc.detach_language(cx));
            }
        });
        cx.run_until_parked();
        assert!(
            outbox.is_closed(),
            "a quick-fix offer kept the detached server alive"
        );
    }
}

#[gpui::test]
fn a_quick_fix_cannot_cross_a_close_and_reopen_on_a_shared_server(cx: &mut TestAppContext) {
    let source = "const name = 1;";
    let (doc, outbox, cx) = mount(source, cx);
    let editor = cx.read(|cx| doc.read(cx).editor.clone());
    let action = json!({
        "title": "Rename constant", "kind": "quickfix",
        "edit": {"changes": {"file:///project/ts/src/Demo.tsx": [{
            "range": {"start": {"line": 0, "character": 6}, "end": {"line": 0, "character": 10}},
            "newText": "updated"
        }]}}
    });
    cx.update(|window, cx| editor.update(cx, |e, cx| e.focus(window, cx)));
    cx.dispatch_action(gpui::base::input::ToggleCodeActions);
    cx.run_until_parked();
    assert_eq!(
        outbox.respond(json!([action.clone()])).unwrap().0,
        "textDocument/codeAction"
    );
    cx.run_until_parked();
    cx.update(|window, cx| {
        let session = doc.read(cx).language.clone().unwrap();
        let other = Path::new("/project/ts/src/other.ts");
        session.update(cx, |s, _| {
            s.sync(
                super::position::uri(other).unwrap(),
                other,
                &"second tab".into(),
            )
            .unwrap();
        });
        assert_eq!(outbox.take(), Some("textDocument/didOpen"));
        doc.update(cx, |d, cx| {
            d.panel_added(cx);
            d.panel_removed(cx);
            d.reopen(false);
            d.panel_added(cx);
            d.attach_language(session, cx);
        });
        assert_eq!(outbox.take(), Some("textDocument/didClose"));
        assert_eq!(outbox.take(), Some("textDocument/didOpen"));
        let provider = editor
            .read(cx)
            .lsp()
            .code_action_providers
            .iter()
            .find(|p| p.id().as_ref() == "language-server")
            .unwrap()
            .clone();
        provider
            .perform_code_action(
                editor.clone(),
                serde_json::from_value(action).unwrap(),
                true,
                window,
                cx,
            )
            .detach();
    });
    cx.run_until_parked();
    cx.read(|cx| assert_eq!(editor.read(cx).text().to_string(), source));
}

#[gpui::test]
fn quick_fixes_cannot_cross_a_language_server_restart(cx: &mut TestAppContext) {
    let source = "const name = 1;";
    let (doc, outbox, cx) = mount(source, cx);
    let editor = cx.read(|cx| doc.read(cx).editor.clone());
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.focus(window, cx)));
    for resolve_in_flight in [false, true] {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.dispatch_action(gpui::base::input::ToggleCodeActions);
        cx.run_until_parked();
        let (method, _) = outbox
            .respond(json!([{"title":"Rename constant", "kind":"quickfix", "data":{"fix":42}}]))
            .unwrap();
        assert_eq!(method, "textDocument/codeAction");
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.read(|cx| editor.read(cx).code_action_menu_state().open));
        if resolve_in_flight {
            cx.simulate_keystrokes("enter");
            cx.run_until_parked();
        }
        cx.update(|_, cx| {
            let session = doc.read(cx).language.clone().unwrap();
            session.update(cx, |session, cx| {
                session.reset_sync_state();
                cx.notify();
            });
        });
        cx.run_until_parked();
        if resolve_in_flight {
            let (method, _) = outbox
                .respond(json!({
                    "title":"Rename constant",
                    "edit":{"changes":{"file:///project/ts/src/Demo.tsx":[{
                        "range":{"start":{"line":0,"character":6},"end":{"line":0,"character":10}},
                        "newText":"other"
                    }]}}
                }))
                .unwrap();
            assert_eq!(method, "codeAction/resolve");
        }
        assert_eq!(outbox.take(), Some("textDocument/didOpen"));
        if !resolve_in_flight {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.simulate_keystrokes("enter");
        }
        cx.run_until_parked();
        assert_eq!(outbox.take(), None);
        cx.read(|cx| assert_eq!(editor.read(cx).text().to_string(), source));
    }
}

#[gpui::test]
fn a_stale_empty_publication_does_not_clear_current_diagnostics(cx: &mut TestAppContext) {
    use lsp_types::{Diagnostic, PublishDiagnosticsParams};
    let (doc, _, cx) = mount("const name = 1;", cx);
    let uri =
        hive_core::language_service::position::uri(Path::new("/project/ts/src/Demo.tsx")).unwrap();
    cx.update(|_, cx| {
        let session = doc.read(cx).language.clone().unwrap();
        session.update(cx, |session, cx| {
            session.receive_diagnostics(PublishDiagnosticsParams::new(
                uri.clone(),
                vec![Diagnostic::default()],
                Some(1),
            ));
            session.receive_diagnostics(PublishDiagnosticsParams::new(
                uri.clone(),
                Vec::new(),
                Some(0),
            ));
            cx.notify();
        });
    });
    cx.read(|cx| assert_eq!(doc.read(cx).diagnostics.len(), 1));
}

#[gpui::test]
fn quick_fix_results_are_discarded_after_the_selection_moves(cx: &mut TestAppContext) {
    let (doc, outbox, cx) = mount("const name = 1;", cx);
    let editor = cx.read(|cx| doc.read(cx).editor.clone());
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        window.draw(cx).clear(cx);
    });
    cx.dispatch_action(gpui::base::input::ToggleCodeActions);
    cx.run_until_parked();
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_cursor_position(lsp_types::Position::new(0, 6), window, cx);
        })
    });
    let (method, _) = outbox
        .respond(json!([{"title":"Rename constant", "kind":"quickfix", "data":{"fix":42}}]))
        .unwrap();
    assert_eq!(method, "textDocument/codeAction");
    cx.run_until_parked();
    assert!(!cx.read(|cx| editor.read(cx).code_action_menu_state().open));
}

#[gpui::test]
fn php_formats_through_its_language_server_as_one_undo(cx: &mut TestAppContext) {
    let source = "<?php\nif($a){\necho 1;\n}\n";
    let capabilities = json!({"textDocumentSync": 1, "documentFormattingProvider": true});
    let (doc, outbox, cx) = mount_file("src/Kernel.php", Family::Php, capabilities, source, cx);
    assert!(cx.read(|cx| doc.read(cx).can_format(cx)));
    cx.update(|window, cx| doc.update(cx, |doc, cx| doc.format(window, cx)));
    let edits = json!([
        {"range": {"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 2}}, "newText": " "},
        {"range": {"start": {"line": 1, "character": 6}, "end": {"line": 1, "character": 6}}, "newText": " "},
        {"range": {"start": {"line": 2, "character": 0}, "end": {"line": 2, "character": 0}}, "newText": "    "}
    ]);
    let (method, params) = outbox.respond(edits).unwrap();
    assert_eq!(method, "textDocument/formatting");
    assert_eq!(
        params["options"]["tabSize"], 4,
        "PHP indents with four spaces"
    );
    assert_eq!(params["options"]["insertSpaces"], true);
    cx.run_until_parked();
    let formatted = "<?php\nif ($a) {\n    echo 1;\n}\n";
    let editor = cx.read(|cx| doc.read(cx).editor.clone());
    assert_eq!(cx.read(|cx| editor.read(cx).text().to_string()), formatted);
    assert!(cx.read(|cx| doc.read(cx).format_error.is_none()));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        window.draw(cx).clear(cx);
    });
    cx.simulate_keystrokes("cmd-z");
    assert_eq!(cx.read(|cx| editor.read(cx).text().to_string()), source);
}

#[gpui::test]
fn edits_that_do_not_fit_the_document_leave_it_unchanged(cx: &mut TestAppContext) {
    let source = "<?php\necho 1;\n";
    let capabilities = json!({"textDocumentSync": 1, "documentFormattingProvider": true});
    let (doc, outbox, cx) = mount_file("src/Kernel.php", Family::Php, capabilities, source, cx);
    cx.update(|window, cx| doc.update(cx, |doc, cx| doc.format(window, cx)));
    let beyond = json!([{"range": {"start": {"line": 9, "character": 0}, "end": {"line": 9, "character": 0}}, "newText": "x"}]);
    outbox.respond(beyond).unwrap();
    cx.run_until_parked();
    let editor = cx.read(|cx| doc.read(cx).editor.clone());
    assert_eq!(cx.read(|cx| editor.read(cx).text().to_string()), source);
    let error = cx.read(|cx| doc.read(cx).format_error.clone()).unwrap();
    assert!(error.contains("could not format"), "{error}");
}

#[gpui::test]
fn a_server_without_formatting_offers_no_format(cx: &mut TestAppContext) {
    let capabilities = json!({"textDocumentSync": 1});
    let (doc, _outbox, cx) = mount_file("src/Kernel.php", Family::Php, capabilities, "<?php\n", cx);
    assert!(!cx.read(|cx| doc.read(cx).can_format(cx)));
}
