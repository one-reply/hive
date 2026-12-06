use super::*;
use crate::state::documents::Lookup;
use crate::ui::code_reference::{self, CopyCodeReference};

impl Render for EditorPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let conflict_hover = Hover::new("file-conflict", window, cx);
        let toolbar = toolbar::render(self, window, cx);
        let document = self.document.read(cx);
        let packages = document.is_package_manifest();
        let package_note = packages
            .then(|| document.packages.status().map(str::to_owned))
            .flatten();
        let editor = document.editor.clone();
        let header = format!(
            "{} · {}",
            document.path.display(),
            document.target.path.display()
        );
        let (loading, dirty, ready) = (
            document.loading,
            document.dirty,
            document.base.is_some() && !document.path_busy,
        );
        let error = document
            .error
            .as_ref()
            .map(|error| error.message().to_owned())
            .or_else(|| document.format_error.clone());
        let conflict = document.conflict.is_some();
        let shows_preview = document.content.shows_preview();
        let shows_markdown = document.content.shows_markdown();
        let svg_mode = match document.content {
            Content::Svg { mode, .. } => Some(mode),
            _ => None,
        };
        let image = document.content.shows_image().then(|| {
            image_preview::render(
                &document
                    .content
                    .preview()
                    .expect("image content has a preview")
                    .state,
                cx,
            )
        });
        let source_error = match &document.content {
            Content::Svg { source_error, .. } => source_error.clone(),
            _ => None,
        };
        let mut body = v_flex()
            .id("file-content")
            .role(Role::Group)
            .aria_label(header.clone())
            .key_context(if packages {
                "EditorPanel PackageManifest"
            } else {
                EDITOR_PANEL_CONTEXT
            })
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape"
                    && (this.signature.take().is_some() || this._signature.is_some())
                {
                    this._signature = None;
                    cx.notify();
                }
                if event.keystroke.key == "escape" && (this.peek.is_open() || this._peek.is_some())
                {
                    this.close_peek(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_action(
                cx.listener(|this, _: &GoToLine, window, cx| goto_line(&this.document, window, cx)),
            )
            .on_action(cx.listener(|this, _: &NextDiagnostic, window, cx| {
                this.jump_diagnostic(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &PreviousDiagnostic, window, cx| {
                this.jump_diagnostic(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowSignature, window, cx| {
                this.signature_help(true, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &NextChange, window, cx| this.jump_change(true, window, cx)),
            )
            .on_action(cx.listener(|this, _: &ShowChange, window, cx| this.show_change(window, cx)))
            .on_action(
                cx.listener(|this, _: &RevertChange, window, cx| this.revert_change(window, cx)),
            )
            .on_action(cx.listener(|this, _: &PreviousChange, window, cx| {
                this.jump_change(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &WorkspaceSymbols, window, cx| {
                workspace_symbols::open(this.document.read(cx).target.clone(), window, cx)
            }))
            .on_action(cx.listener(|this, _: &RenameSymbol, window, cx| {
                rename::open(&this.document, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FindReferences, window, cx| {
                let target = this.document.read(cx).target.clone();
                crate::ui::excerpts::open(
                    crate::state::excerpts::Query::References(this.document.downgrade()),
                    target,
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &ShowProblems, window, cx| {
                let target = this.document.read(cx).target.clone();
                crate::ui::excerpts::open(
                    crate::state::excerpts::Query::Problems,
                    target,
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &PeekDefinition, window, cx| {
                this.look_up(Lookup::Definition, true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &GoToTypeDefinition, window, cx| {
                this.look_up(Lookup::TypeDefinition, false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &GoToImplementation, window, cx| {
                this.look_up(Lookup::Implementation, false, window, cx)
            }))
            // Only an image has no editor to hold the keyboard. Tracked for text too, a click on
            // the toolbar's empty space would take the keyboard from the editor.
            .when(shows_preview, |panel| panel.track_focus(&self.image_focus))
            .size_full()
            .min_w_0()
            .min_h_0()
            .on_action(cx.listener(|this, _: &SelectionToAgent, window, cx| {
                agent_context::open(&this.document, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FixWithAgent, window, cx| {
                agent_context::fix_problems(&this.document, window, cx)
            }))
            .on_action(cx.listener(|this, _: &CopyCodeReference, window, cx| {
                let reference = this.document.read(cx).code_reference(cx);
                code_reference::copy(reference, "This file has no lines to copy.", window, cx)
            }))
            .on_action(cx.listener(|this, _: &FormatDocument, window, cx| {
                this.document.update(cx, |d, cx| d.format(window, cx))
            }))
            .on_action(cx.listener(|this, _: &GoToSymbol, window, cx| {
                navigation::open(&this.document, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SaveFile, window, cx| {
                this.document.update(cx, |d, cx| {
                    d.save(None, window, cx);
                });
            }))
            .on_action(
                cx.listener(|this, _: &CloseFile, window, cx| this.request_close(window, cx)),
            )
            .children(toolbar);
        if packages {
            body = body.on_action(|_: &TogglePackageVersions, _, cx| packages::toggle(cx));
        }
        if let Some(note) = package_note {
            body = body.child(
                div()
                    .px_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(note),
            );
        }
        if let Some(error) = source_error {
            body = body.child(
                div()
                    .px_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(error),
            );
        }
        if dirty {
            body = body.child(
                div()
                    .px_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("Unsaved buffer · Git diff shows the disk version"),
            );
        }
        if let Some(error) = error {
            body = body.child(div().p_2().text_color(cx.theme().danger).child(error));
        }
        if conflict {
            body = body.child(
                Button::new("file-conflict")
                    .cursor_pointer()
                    .label("File changed on disk · Resolve conflict")
                    .on_click(cx.listener(|this, _, window, cx| {
                        actions::resolve_conflict(&this.document, window, cx)
                    }))
                    .smooth_hover(ButtonLook::Outline, &conflict_hover, cx),
            );
        }
        if shows_markdown {
            return body.child(markdown_preview::render(&self.document, cx));
        }
        if let Some(image) = image {
            let document = self.document.downgrade();
            return body.child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| this.image_focus.focus(window, cx)),
                    )
                    .when(svg_mode.is_some(), |view| {
                        view.child(
                            canvas(
                                move |bounds, window, cx| {
                                    let scale = window.scale_factor();
                                    window.defer(cx, move |_, cx| {
                                        if let Some(document) = document.upgrade() {
                                            document.update(cx, |d, cx| {
                                                d.resize_image(bounds.size, scale, cx)
                                            });
                                        }
                                    });
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .size_full(),
                        )
                    })
                    .child(image),
            );
        }
        if loading && !ready {
            body = body.child(gpui_kit::component::spinner::Spinner::new());
        }
        let blame = blame::overlay(
            cx.weak_entity(),
            self.document.clone(),
            editor.clone(),
            self.blame_fade.clone(),
        );
        let gutter = self.gutter.clone();
        let menu_document = self.document.clone();
        let selection_document = self.document.clone();
        let body = editing::bind(body, cx);
        import_menu::keys(body, &self.document, cx)
            .capture_action(suggestions::accept_on_tab(editor.clone()))
            .capture_action(suggestions::accept_fix_on_enter(editor.clone()))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .capture_any_mouse_down(move |event, _, cx| {
                        if event.button == MouseButton::Left {
                            selection_document
                                .update(cx, |d, cx| d.native_selections(event.modifiers.alt, cx));
                        }
                    })
                    .child(
                        Editor::new(&editor)
                            .readonly(!ready)
                            // Against the text area, so the search panel above it stays clear.
                            .when_some(
                                sticky::render(&self.document, window, cx),
                                Editor::text_overlay,
                            )
                            .bordered(false)
                            .capable_context_menu(move |menu, offers, _, cx| {
                                let document = menu_document.read(cx);
                                let extras = context_menu::Extras {
                                    changed: gutter.read(cx).change_at_cursor(cx).is_some(),
                                    problems: document.problems_draft(cx).is_some(),
                                    type_definition: document.supports(Lookup::TypeDefinition, cx),
                                    implementation: document.supports(Lookup::Implementation, cx),
                                };
                                context_menu::build(menu, offers, extras)
                            })
                            .size_full(),
                    )
                    .child(blame)
                    .when(packages, |view| {
                        view.child(packages::overlay(
                            cx.weak_entity(),
                            self.document.clone(),
                            self.package_hover.clone(),
                        ))
                    })
                    .children(self.render_blame_card(window, cx))
                    .children(self.render_signature(window, cx))
                    .children(self.render_imports(window, cx))
                    .children(self.render_peek(window, cx))
                    .children(self.render_change_card(window, cx))
                    .children(self.render_advisories(window, cx)),
            )
    }
}
