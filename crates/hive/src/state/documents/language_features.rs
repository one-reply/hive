use super::*;
use gpui_kit::component::input::{DefinitionProvider, HoverProvider, Rope};
use hive_core::language_service::{self, position};
use lsp_types::{
    request::{
        Completion, GotoDefinition, GotoImplementation, GotoTypeDefinition, HoverRequest,
        Request as LspRequest,
    },
    *,
};
use std::{path::Path, rc::Rc};

mod completion_items;
mod imports;
pub(crate) use imports::ImportMenu;
mod fixes;
pub(super) mod rename;
mod signature;
pub(crate) use signature::CallSignature;

/// What Go to / Peek looks up for the symbol at the caret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lookup {
    Definition,
    TypeDefinition,
    Implementation,
}

impl Lookup {
    pub(crate) fn noun(self) -> &'static str {
        match self {
            Self::Definition => "definition",
            Self::TypeDefinition => "type definition",
            Self::Implementation => "implementation",
        }
    }

    fn offered(self, caps: &ServerCapabilities) -> bool {
        match self {
            Self::Definition => caps
                .definition_provider
                .as_ref()
                .is_some_and(|value| !matches!(value, OneOf::Left(false))),
            Self::TypeDefinition => caps.type_definition_provider.as_ref().is_some_and(|value| {
                !matches!(value, TypeDefinitionProviderCapability::Simple(false))
            }),
            Self::Implementation => caps.implementation_provider.as_ref().is_some_and(|value| {
                !matches!(value, ImplementationProviderCapability::Simple(false))
            }),
        }
    }
}

impl Document {
    /// Whether this file's language server answers `lookup`.
    pub(crate) fn supports(&self, lookup: Lookup, cx: &App) -> bool {
        self.language
            .as_ref()
            .and_then(|language| language.read(cx).capabilities.as_ref())
            .is_some_and(|caps| lookup.offered(caps))
    }

    /// Where the symbol at the caret is defined, typed or implemented, in editor ranges.
    pub(crate) fn lookup(
        document: &Entity<Self>,
        lookup: Lookup,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<LocationLink>, String>> {
        match lookup {
            Lookup::Definition => {
                let task = Self::definitions(document, window, cx);
                cx.background_executor()
                    .spawn(async move { task.await.map_err(|e| e.to_string()) })
            }
            Lookup::TypeDefinition => goto::<GotoTypeDefinition>(document, lookup, cx),
            Lookup::Implementation => goto::<GotoImplementation>(document, lookup, cx),
        }
    }

    pub(crate) fn references(
        document: &Entity<Self>,
        cx: &mut App,
    ) -> Task<Result<Vec<Location>, String>> {
        let editor = document.read(cx).editor.read(cx);
        let (text, offset) = (editor.text().clone(), editor.cursor());
        let captured = Snapshot::capture(
            &document.downgrade(),
            &text,
            offset,
            |caps| {
                caps.references_provider
                    .as_ref()
                    .is_some_and(|v| !matches!(v, OneOf::Left(false)))
            },
            cx,
        );
        let Some((snapshot, client, position)) = captured else {
            return Task::ready(Err(
                "References are unavailable. Start or retry the language tools.".into(),
            ));
        };
        let request = client.request::<request::References>(ReferenceParams {
            text_document_position: position,
            context: ReferenceContext {
                include_declaration: true,
            },
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        });
        cx.spawn(async move |cx| {
            let locations = request
                .map_err(|e| e.to_string())?
                .receive()
                .await
                .map_err(|e| e.to_string())?;
            if !cx.update(|cx| snapshot.current(cx)) {
                return Err("The source changed. Refresh references.".into());
            }
            Ok(locations.unwrap_or_default())
        })
    }

    pub(crate) fn definitions(
        document: &Entity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<gpui_kit::Result<Vec<LocationLink>>> {
        let editor = document.read(cx).editor.clone();
        let (provider, text, offset) = {
            let editor = editor.read(cx);
            (
                editor.lsp().definition_provider.clone(),
                editor.text().clone(),
                editor.cursor(),
            )
        };
        provider
            .map(|provider| provider.definitions(&text, offset, window, cx))
            .unwrap_or_else(|| Task::ready(Ok(Vec::new())))
    }
}

/// A `textDocument/typeDefinition`-shaped request: the definition's params and answer.
fn goto<R>(
    document: &Entity<Document>,
    lookup: Lookup,
    cx: &mut App,
) -> Task<Result<Vec<LocationLink>, String>>
where
    R: LspRequest<Params = GotoDefinitionParams, Result = Option<GotoDefinitionResponse>> + 'static,
{
    let editor = document.read(cx).editor.read(cx);
    let (text, offset) = (editor.text().clone(), editor.cursor());
    let unavailable = || {
        format!(
            "Go to {} is unavailable. Start or retry the language tools.",
            lookup.noun()
        )
    };
    let captured = Snapshot::capture(
        &document.downgrade(),
        &text,
        offset,
        |caps| lookup.offered(caps),
        cx,
    );
    let Some((snapshot, client, position)) = captured else {
        return Task::ready(Err(unavailable()));
    };
    let request = client.request::<R>(GotoDefinitionParams {
        text_document_position_params: position,
        work_done_progress_params: Default::default(),
        partial_result_params: Default::default(),
    });
    let Ok(request) = request else {
        return Task::ready(Err(unavailable()));
    };
    cx.spawn(async move |cx| {
        let response = request.receive().await.map_err(|e| e.to_string())?;
        if !cx.update(|cx| snapshot.current(cx)) {
            return Ok(Vec::new());
        }
        let Some(response) = response else {
            return Ok(Vec::new());
        };
        Ok(resolve_links(snapshot, links(response), cx).await)
    })
}

#[derive(Clone)]
struct Snapshot {
    source: DocumentVersion,
    text: Rope,
}

#[derive(Clone)]
struct DocumentVersion {
    uri: Uri,
    version: i32,
    generation: u64,
    revision: Option<u64>,
    session: EntityId,
    document: WeakEntity<Document>,
    target: Target,
    path: PathBuf,
}
impl Snapshot {
    fn capture(
        document: &WeakEntity<Document>,
        text: &Rope,
        offset: usize,
        feature: impl FnOnce(&ServerCapabilities) -> bool,
        cx: &mut App,
    ) -> Option<(Self, language_service::Session, TextDocumentPositionParams)> {
        let entity = document.upgrade()?;
        let (target, path) = {
            let d = entity.read(cx);
            if d.loading || d.path_busy || d.base.is_none() {
                return None;
            }
            if !d
                .language
                .as_ref()
                .and_then(|language| language.read(cx).capabilities.as_ref())
                .is_some_and(feature)
            {
                return None;
            }
            (d.target.clone(), d.path.clone())
        };
        let (client, uri) = entity.update(cx, |d, cx| d.language_client(text, cx))?;
        let session = entity.read(cx).language.as_ref()?;
        let (generation, version) = session.read(cx).synchronized_revision(&uri)?;
        let position = position::at(&text.to_string(), offset)?;
        Some((
            Self {
                source: DocumentVersion {
                    uri: uri.clone(),
                    version,
                    generation,
                    revision: None,
                    session: session.entity_id(),
                    document: document.clone(),
                    target,
                    path,
                },
                text: text.clone(),
            },
            client,
            TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri },
                position,
            },
        ))
    }
    fn current(&self, cx: &App) -> bool {
        self.source
            .current(cx)
            .is_some_and(|d| d.editor.read(cx).text() == &self.text)
    }
}

impl DocumentVersion {
    fn current<'a>(&self, cx: &'a App) -> Option<&'a Document> {
        let d = self.document.upgrade()?.read(cx);
        (d.target == self.target
            && d.path == self.path
            && !d.path_busy
            && self.revision.is_none_or(|v| d.revision == v)
            && d.language.as_ref().is_some_and(|s| {
                s.entity_id() == self.session
                    && s.read(cx).synchronized_revision(&self.uri)
                        == Some((self.generation, self.version))
            }))
        .then_some(d)
    }
}

pub(super) fn completion(
    document: &WeakEntity<Document>,
    text: &Rope,
    offset: usize,
    context: CompletionContext,
    window: &mut Window,
    cx: &mut App,
) -> Option<Task<gpui_kit::Result<Option<CompletionResponse>>>> {
    let (mut snapshot, client, position) = Snapshot::capture(
        document,
        text,
        offset,
        |caps| caps.completion_provider.is_some(),
        cx,
    )?;
    let entity = snapshot.source.document.upgrade()?;
    let options = entity
        .read(cx)
        .language
        .as_ref()?
        .read(cx)
        .capabilities
        .as_ref()?
        .completion_provider
        .as_ref()?;
    let resolve = options.resolve_provider == Some(true);
    let context = completion_context(context, options);
    let request = client
        .request::<Completion>(CompletionParams {
            text_document_position: position,
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
            context: Some(context),
        })
        .ok()?;
    Some(window.spawn(cx, async move |cx| {
        let response = request.receive().await;
        if !cx.update(|_, cx| snapshot.current(cx))? {
            return Ok(Some(CompletionResponse::Array(Vec::new())));
        }
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                tracing::debug!(%error,"completion fallback");
                return Ok(None);
            }
        };
        let items = match response {
            Some(CompletionResponse::Array(items)) => items,
            Some(CompletionResponse::List(list)) => list.items,
            None => return Ok(None),
        };
        let source = snapshot.text.to_string();
        let family = hive_core::completion::Family::for_path(&snapshot.source.path);
        let items = cx
            .background_executor()
            .spawn(async move { completion_items::candidates(items, &source, offset, family) })
            .await;
        if !cx.update(|_, cx| snapshot.current(cx))? {
            return Ok(Some(CompletionResponse::Array(Vec::new())));
        }
        let deferred = items
            .iter()
            .any(|candidate| imports::needs_acceptance(&candidate.raw, resolve));
        tracing::debug!(
            items = items.len(),
            resolve,
            deferred,
            "language completion list"
        );
        if !deferred {
            return Ok(Some(CompletionResponse::Array(
                items.into_iter().map(|c| c.shown).collect(),
            )));
        }
        cx.update(|window, cx| {
            if let Some(document) = snapshot.source.document.upgrade() {
                let editor = document.read(cx).editor.read(cx);
                if editor.focus_handle(cx).is_focused(window) && editor.cursor() == offset {
                    document.update(cx, |doc, cx| {
                        // GPUI invokes the provider while its Change event is still queued.
                        // At menu publication the editor and document revisions agree.
                        snapshot.source.revision = Some(doc.revision);
                        doc.import_menu =
                            Some(ImportMenu::new(snapshot, client, items, offset, resolve));
                        cx.notify();
                    });
                }
            }
        })?;
        // Hive handles acceptance of this list for mouse and keyboard. A successful empty list
        // closes the widget's plain-text menu without starting the local-name fallback.
        Ok(Some(CompletionResponse::List(CompletionList {
            is_incomplete: false,
            items: vec![],
        })))
    }))
}

// The widget passes the typed identifier as a trigger. The protocol reserves this
// trigger kind for exact characters advertised by the server (for example a dot).
fn completion_context(
    mut context: CompletionContext,
    options: &CompletionOptions,
) -> CompletionContext {
    if context.trigger_kind == CompletionTriggerKind::TRIGGER_CHARACTER
        && !context.trigger_character.as_ref().is_some_and(|trigger| {
            options
                .trigger_characters
                .as_ref()
                .is_some_and(|known| known.contains(trigger))
        })
    {
        context.trigger_kind = CompletionTriggerKind::INVOKED;
        context.trigger_character = None;
    }
    context
}

struct Features {
    document: WeakEntity<Document>,
    fallback: Option<Rc<dyn DefinitionProvider>>,
}

pub(super) fn install(document: &Entity<Document>, documents: WeakEntity<Documents>, cx: &mut App) {
    let editor = document.read(cx).editor.clone();
    let source = document.downgrade();
    editor.update(cx, |editor, _| {
        let lsp = editor.lsp_mut();
        let provider = Rc::new(Features {
            document: source.clone(),
            fallback: lsp.definition_provider.take(),
        });
        lsp.code_action_providers
            .push(Rc::new(fixes::QuickFixes::new(source.clone())));
        lsp.hover_provider = Some(provider.clone());
        lsp.definition_provider = Some(provider);
        lsp.show_document = Some(super::definitions::show_document(source, documents));
    });
}

impl HoverProvider for Features {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<gpui_kit::Result<Option<Hover>>> {
        let Some((snapshot, client, position)) = Snapshot::capture(
            &self.document,
            text,
            offset,
            |caps| {
                caps.hover_provider
                    .as_ref()
                    .is_some_and(|value| !matches!(value, HoverProviderCapability::Simple(false)))
            },
            cx,
        ) else {
            return Task::ready(Ok(None));
        };
        let Ok(request) = client.request::<HoverRequest>(HoverParams {
            text_document_position_params: position,
            work_done_progress_params: Default::default(),
        }) else {
            return Task::ready(Ok(None));
        };
        cx.spawn(async move |cx| {
            let Hover { contents, range } = match request.receive().await {
                Ok(Some(hover)) => hover,
                Ok(None) => return Ok(None),
                Err(error) => {
                    tracing::debug!(%error,"hover unavailable");
                    return Ok(None);
                }
            };
            // The popover opens any link it renders; see `language_service::markdown`.
            let contents = cx
                .background_executor()
                .spawn(async move { language_service::markdown::hover(contents) })
                .await;
            if !cx.update(|cx| snapshot.current(cx)) {
                return Ok(None);
            }
            let range = range.and_then(|range| {
                let source = snapshot.text.to_string();
                position::editor_range(&source, range)
            });
            Ok(Some(Hover { contents, range }))
        })
    }
}

impl DefinitionProvider for Features {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<gpui_kit::Result<Vec<LocationLink>>> {
        let fallback = self
            .fallback
            .as_ref()
            .map(|fallback| fallback.definitions(text, offset, window, cx))
            .unwrap_or_else(|| Task::ready(Ok(Vec::new())));
        let Some((snapshot, client, position)) = Snapshot::capture(
            &self.document,
            text,
            offset,
            |caps| {
                caps.definition_provider
                    .as_ref()
                    .is_some_and(|value| !matches!(value, OneOf::Left(false)))
            },
            cx,
        ) else {
            return fallback;
        };
        let Ok(request) = client.request::<GotoDefinition>(GotoDefinitionParams {
            text_document_position_params: position,
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        }) else {
            return fallback;
        };
        cx.spawn(async move |cx| {
            let response = request.receive().await;
            if !cx.update(|cx| snapshot.current(cx)) {
                return Ok(Vec::new());
            }
            let response = match response {
                Ok(Some(response)) => response,
                Ok(None) => return fallback.await,
                Err(error) => {
                    tracing::debug!(%error,"definition fallback");
                    return fallback.await;
                }
            };
            Ok(resolve_links(snapshot, links(response), cx).await)
        })
    }
}

/// The server's answer as links, each location a link of its own range.
fn links(response: GotoDefinitionResponse) -> Vec<LocationLink> {
    match response {
        GotoDefinitionResponse::Link(links) => links,
        GotoDefinitionResponse::Scalar(location) => vec![location_link(location)],
        GotoDefinitionResponse::Array(locations) => {
            locations.into_iter().map(location_link).collect()
        }
    }
}

/// Converts the server's UTF-16 ranges to editor ranges, reading each target from its open
/// buffer or, off the main thread, from disk. Empty when the source changed meanwhile.
async fn resolve_links(
    snapshot: Snapshot,
    links: Vec<LocationLink>,
    cx: &mut AsyncApp,
) -> Vec<LocationLink> {
    let (host, root, source_path, source) = (
        snapshot.source.target.host.clone(),
        snapshot.source.target.path.clone(),
        snapshot.source.path.clone(),
        snapshot.text.to_string(),
    );
    let buffers: std::collections::HashMap<_, _> = cx.update(|cx| {
        let documents = crate::app::AppState::get(cx).documents.read(cx);
        links
            .iter()
            .take(32)
            .filter_map(|link| {
                let path = position::path(&link.target_uri)?;
                Some((path.clone(), documents.buffer(&host, &path, cx)?))
            })
            .collect()
    });
    let result =
        crate::state::file_io::run(cx.background_executor().clone(), move |cancellation| {
            links
                .into_iter()
                .take(32)
                .filter_map(|mut link| {
                    let path = position::path(&link.target_uri)?;
                    let target = if path == root.join(&source_path) {
                        source.clone()
                    } else if let Some(buffer) = buffers.get(&path) {
                        buffer.clone()
                    } else {
                        if !path.starts_with(&root)
                            && language_service::Family::for_path(&path).is_none()
                        {
                            return None;
                        }
                        let (read_root, relative) = if let Ok(relative) = path.strip_prefix(&root) {
                            (root.as_path(), relative)
                        } else {
                            (path.parent()?, Path::new(path.file_name()?))
                        };
                        match hive_core::files::Access::new(&host, cancellation)
                            .read(read_root, relative)
                        {
                            Ok(snapshot) => snapshot.text(),
                            Err(error) => {
                                tracing::debug!(%error,"definition source unavailable");
                                return None;
                            }
                        }
                    };
                    link.origin_selection_range = link
                        .origin_selection_range
                        .and_then(|range| position::editor_range(&source, range));
                    link.target_range = position::editor_range(&target, link.target_range)?;
                    link.target_selection_range =
                        position::editor_range(&target, link.target_selection_range)?;
                    Some(link)
                })
                .collect()
        })
        .await;
    if !cx.update(|cx| snapshot.current(cx)) {
        return Vec::new();
    }
    result
}

fn location_link(location: Location) -> LocationLink {
    LocationLink {
        origin_selection_range: None,
        target_uri: location.uri,
        target_range: location.range,
        target_selection_range: location.range,
    }
}

#[cfg(test)]
mod lookup_tests {
    use super::Lookup;
    use lsp_types::{
        ImplementationProviderCapability, OneOf, ServerCapabilities,
        TypeDefinitionProviderCapability,
    };

    #[test]
    fn a_lookup_is_offered_only_when_the_server_declares_it() {
        let none = ServerCapabilities::default();
        let declared = ServerCapabilities {
            definition_provider: Some(OneOf::Left(true)),
            type_definition_provider: Some(TypeDefinitionProviderCapability::Simple(true)),
            implementation_provider: Some(ImplementationProviderCapability::Simple(true)),
            ..ServerCapabilities::default()
        };
        let refused = ServerCapabilities {
            definition_provider: Some(OneOf::Left(false)),
            type_definition_provider: Some(TypeDefinitionProviderCapability::Simple(false)),
            implementation_provider: Some(ImplementationProviderCapability::Simple(false)),
            ..ServerCapabilities::default()
        };
        for lookup in [
            Lookup::Definition,
            Lookup::TypeDefinition,
            Lookup::Implementation,
        ] {
            assert!(!lookup.offered(&none), "{lookup:?}");
            assert!(lookup.offered(&declared), "{lookup:?}");
            assert!(!lookup.offered(&refused), "{lookup:?}");
        }
    }
}
