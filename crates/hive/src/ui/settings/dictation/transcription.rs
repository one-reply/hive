//! Local transcription and optional AI formatting share a saved dictation recipe.
//! Keys and model catalogs belong to `AiProviders`, the choice to `Store`.
use crate::{
    app::AppState,
    state::ai_providers::{AiProviders, KeyStatus, Models},
    ui::{
        hover::{ButtonLook, Hover, SmoothButton as _},
        text_field::TextField,
    },
};
use gpui_kit::{
    assets::IconName as Lucide,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::Button,
        h_flex,
        input::{InputEvent, Textarea, TextareaState},
        searchable_list::SearchableVec,
        select::{Select, SelectEvent, SelectState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use hive_core::dictation::{DEFAULT_PROMPT, DEFAULT_VOCABULARY, Language, Recipe};
use hive_core::llm::Provider;

use crate::ui::settings::section::{self, Item, Section, row, switch};
use choices::{LanguageItem, ProviderItem, model_items, provider_items, setup_notice};

mod choices;
mod prompt;

pub(super) const TRANSCRIPTION: Item = Item::new(
    "Transcription",
    "TinyASR runs offline. Hold Space in the New run task field or click the microphone.",
)
.keywords(&[
    "microphone",
    "voice",
    "speech",
    "language",
    "vocabulary",
    "dictionary",
    "English",
    "Russian",
    "Ukrainian",
]);

pub(super) const FORMATTING: Item = Item::new(
    "AI Formatting",
    "Send the transcript, vocabulary and prompt to your provider for editing. Audio stays on your Mac.",
)
.keywords(&["model", "style", "provider", "prompt"]);

const LANGUAGE_WIDTH: Rems = rems(10.);
/// Rows of the vocabulary field: a few lines of terms before it scrolls.
const VOCABULARY_ROWS: usize = 4;

pub(in crate::ui::settings) struct TranscriptionCard {
    providers: Entity<AiProviders>,
    provider: Entity<SelectState<SearchableVec<ProviderItem>>>,
    model: Entity<SelectState<SearchableVec<String>>>,
    language: Entity<SelectState<Vec<LanguageItem>>>,
    vocabulary: Entity<TextareaState>,
    prompt: Entity<TextareaState>,
    /// Whether the prompt shows as its field rather than as a preview of its first lines.
    editing_prompt: bool,
    vocabulary_error: Option<SharedString>,
    prompt_error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

/// The saved dictation settings.
fn recipe(cx: &App) -> &Recipe {
    &AppState::get(cx).store.read(cx).state.settings.dictation
}

/// Changes the saved dictation settings; `Store` writes them when they differ.
fn edit<T>(cx: &mut App, change: impl FnOnce(&mut Recipe) -> T) -> T {
    let store = AppState::get(cx).store.clone();
    store.update(cx, |store, cx| store.edit_dictation(cx, change))
}

impl TranscriptionCard {
    pub(in crate::ui::settings) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let providers = AppState::get(cx).ai_providers.clone();
        let provider = cx.new(|cx| {
            SelectState::new(SearchableVec::<ProviderItem>::new(vec![]), None, window, cx)
        });
        let model = cx.new(|cx| {
            SelectState::new(SearchableVec::<String>::new(vec![]), None, window, cx)
                .searchable(true)
        });
        let language = cx.new(|cx| {
            let items = Language::ALL.map(LanguageItem).to_vec();
            let saved = recipe(cx).language();
            let mut select = SelectState::new(items, None, window, cx);
            select.set_selected_value(&saved, window, cx);
            select
        });
        let vocabulary = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(VOCABULARY_ROWS)
                .placeholder("Claude Code, GPUI, pull request")
        });
        let terms = recipe(cx).vocabulary().join(", ");
        vocabulary.update(cx, |input, cx| input.set_value(terms, window, cx));
        let prompt = cx.new(|cx| TextareaState::new(window, cx).rows(prompt::EDIT_ROWS));
        let saved = recipe(cx).prompt().to_owned();
        prompt.update(cx, |input, cx| input.set_value(saved, window, cx));
        let subscriptions = vec![
            cx.observe_in(&providers, window, |card, _, window, cx| {
                if recipe(cx).formatting_enabled() {
                    card.sync(window, cx);
                    cx.notify();
                }
            }),
            cx.subscribe_in(&provider, window, |card, _, event, window, cx| {
                let SelectEvent::Confirm(provider) = event;
                edit(cx, |recipe| recipe.set_provider(*provider));
                card.sync(window, cx);
                cx.notify();
            }),
            cx.subscribe(&model, |_, _, event, cx| {
                let SelectEvent::Confirm(model) = event;
                edit(cx, |recipe| recipe.set_model(model.clone()));
                cx.notify();
            }),
            cx.subscribe(&language, |_, _, event, cx| {
                if let SelectEvent::Confirm(Some(language)) = event {
                    edit(cx, |recipe| recipe.set_language(*language));
                }
            }),
            cx.subscribe(&vocabulary, |card, _, event, cx| {
                if matches!(event, InputEvent::Blur) {
                    card.save_vocabulary(cx);
                    cx.notify();
                }
            }),
            cx.subscribe(&prompt, |card, _, event, cx| {
                if matches!(event, InputEvent::Blur) {
                    card.save_prompt(cx);
                    cx.notify();
                }
            }),
            cx.on_release(|card, cx| {
                card.save_prompt(cx);
                card.save_vocabulary(cx);
            }),
        ];
        let mut card = Self {
            providers,
            provider,
            model,
            language,
            vocabulary,
            prompt,
            editing_prompt: false,
            vocabulary_error: None,
            prompt_error: None,
            _subscriptions: subscriptions,
        };
        if recipe(cx).formatting_enabled() {
            card.sync(window, cx);
        }
        card
    }

    /// Re-reads which providers have a key: it changes on the AI page, outside this card.
    pub(in crate::ui::settings) fn refresh(&self, cx: &mut Context<Self>) {
        if !recipe(cx).formatting_enabled() {
            return;
        }
        self.providers.update(cx, |providers, cx| {
            for provider in Provider::ALL {
                providers.check(provider, cx);
            }
        });
    }

    fn save_prompt(&mut self, cx: &mut App) {
        let prompt = self.prompt.read(cx).value().to_string();
        self.prompt_error = edit(cx, |recipe| recipe.set_prompt(prompt))
            .err()
            .map(|error| error.to_string().into());
    }

    fn save_vocabulary(&mut self, cx: &mut App) {
        let text = self.vocabulary.read(cx).value().to_string();
        self.vocabulary_error = edit(cx, |recipe| recipe.set_vocabulary(&text))
            .err()
            .map(|error| error.to_string().into());
    }

    fn reset_vocabulary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.vocabulary.update(cx, |input, cx| {
            input.set_value(DEFAULT_VOCABULARY, window, cx)
        });
        self.save_vocabulary(cx);
        cx.notify();
    }

    /// Fills both pickers from the saved choice and what the providers offer now.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let saved = recipe(cx).clone();
        let items = provider_items(self.providers.read(cx), saved.provider());
        self.provider.update(cx, |select, cx| {
            select.set_items(SearchableVec::new(items), window, cx);
            match saved.provider() {
                Some(provider) => select.set_selected_value(&provider, window, cx),
                None => select.set_selected_index(None, window, cx),
            }
        });
        let Some(provider) = saved.provider() else {
            return;
        };
        let items = model_items(
            &self.providers.read(cx).provider(provider).models,
            saved.model(),
        );
        self.model.update(cx, |select, cx| {
            select.set_items(SearchableVec::new(items), window, cx);
            match saved.model() {
                Some(model) => select.set_selected_value(&model.to_owned(), window, cx),
                None => select.set_selected_index(None, window, cx),
            }
        });
        self.providers.update(cx, |providers, cx| {
            providers.load_models(provider, false, cx)
        });
    }

    fn model_control(
        &self,
        provider: Provider,
        saved: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = self.providers.read(cx).provider(provider);
        let configured = state.status == KeyStatus::Configured;
        let loading = matches!(state.models, Models::Loading) || state.status.is_busy();
        let error: Option<SharedString> = match (&state.models, state.models.text()) {
            (Models::Failed(error), _) => Some(error.clone()),
            (_, Some(models)) if models.is_empty() => {
                Some("This provider has no text models.".into())
            }
            (_, Some(models)) if saved.is_some_and(|id| !models.iter().any(|m| m.id == id)) => {
                Some(
                    "The saved model is no longer listed. Choose another if formatting fails."
                        .into(),
                )
            }
            _ => None,
        };
        let hover = Hover::new("reload-dictation-models", window, cx);
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(label("Model"))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Select::new(&self.model)
                            .flex_1()
                            .min_w_0()
                            .placeholder(if loading {
                                "Loading models…"
                            } else {
                                "Select a model"
                            })
                            .search_placeholder("Search models…")
                            .accessibility_label("AI formatting model")
                            .disabled(loading || !configured),
                    )
                    .child(
                        Button::new("reload-dictation-models")
                            .cursor_pointer()
                            .small()
                            .icon(Lucide::RefreshCw)
                            .loading(loading)
                            .disabled(loading || !configured)
                            .tooltip("Reload models")
                            .accessibility_label("Reload models")
                            .on_click(cx.listener(move |card, _, _, cx| {
                                card.providers.update(cx, |providers, cx| {
                                    providers.load_models(provider, true, cx)
                                })
                            }))
                            .smooth_hover(ButtonLook::Ghost, &hover, cx),
                    ),
            )
            .when_some(error, |column, error| {
                column.child(div().text_sm().text_color(cx.theme().danger).child(error))
            })
    }

    fn formatting_source(
        &self,
        saved: &Recipe,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = saved
            .provider()
            .map(|provider| self.providers.read(cx).provider(provider).status);
        let model = saved
            .provider()
            .map(|provider| self.model_control(provider, saved.model(), window, cx));
        v_flex()
            .gap_3()
            .px_4()
            .py_3()
            .child(
                h_flex()
                    .items_start()
                    .gap_3()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(label("Provider"))
                            .child(
                                Select::new(&self.provider)
                                    .placeholder("Select a provider")
                                    .accessibility_label("AI formatting provider")
                                    .cleanable(true),
                            ),
                    )
                    .children(model),
            )
            .when_some(setup_notice(saved, key), |source, notice| {
                source.child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .text_color(section::caption_color(cx.theme()))
                        .child(Icon::new(Lucide::Info).size_4().flex_none())
                        .child(div().min_w_0().flex_1().child(notice))
                        .when(key.is_none() || key == Some(KeyStatus::Missing), |line| {
                            let hover = Hover::new("dictation-ai-settings", window, cx);
                            line.child(
                                Button::new("dictation-ai-settings")
                                    .cursor_pointer()
                                    .small()
                                    .label("AI settings")
                                    .on_click(|_, _, cx| cx.defer(super::super::open_ai))
                                    .smooth_hover(ButtonLook::Outline, &hover, cx),
                            )
                        }),
                )
            })
    }
}

/// The name of a field, a step quieter than the card's title.
fn label(text: &'static str) -> Div {
    div().text_sm().font_weight(FontWeight::MEDIUM).child(text)
}

impl Render for TranscriptionCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let language = row(
            section::label(
                "English, Russian, Ukrainian",
                "Auto detects one language per recording.",
                cx,
            ),
            Select::new(&self.language)
                .w(LANGUAGE_WIDTH)
                .accessibility_label("Dictation language"),
        );
        let reset_hover = Hover::new("reset-dictation-vocabulary", window, cx);
        let reset = Button::new("reset-dictation-vocabulary")
            .cursor_pointer()
            .small()
            .icon(Lucide::RotateCcw)
            .tooltip("Reset vocabulary")
            .accessibility_label("Reset vocabulary")
            .disabled(self.vocabulary.read(cx).value().as_ref() == DEFAULT_VOCABULARY)
            .on_click(cx.listener(|card, _, window, cx| card.reset_vocabulary(window, cx)))
            .smooth_hover(ButtonLook::Ghost, &reset_hover, cx);
        let vocabulary = v_flex()
            .gap_2()
            .px_4()
            .py_3()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(label("Vocabulary"))
                    .child(reset),
            )
            .child(TextField::textarea(
                Textarea::new(&self.vocabulary).aria_label("Dictation vocabulary"),
                &self.vocabulary,
                cx,
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(section::caption_color(cx.theme()))
                    .child(
                        "Separate terms with commas or line breaks. TinyASR uses up to 64 hints.",
                    ),
            )
            .when_some(self.vocabulary_error.clone(), |field, error| {
                field.child(div().text_sm().text_color(cx.theme().danger).child(error))
            });
        let transcription = Section::titled(TRANSCRIPTION.title)
            .description(TRANSCRIPTION.description)
            .row(language)
            .row(vocabulary);
        let enabled = recipe(cx).formatting_enabled();
        let card = cx.entity();
        let toggle = switch(&FORMATTING, enabled, move |enabled, cx| {
            edit(cx, |recipe| recipe.set_formatting_enabled(enabled));
            card.update(cx, |card, cx| {
                if enabled {
                    card.refresh(cx);
                } else if card.editing_prompt {
                    card.save_prompt(cx);
                }
                cx.notify();
            });
        });
        let formatting =
            Section::new()
                .row(row(FORMATTING.label(cx), toggle))
                .when(enabled, |section| {
                    let saved = recipe(cx).clone();
                    section.row(self.formatting_source(&saved, window, cx)).row(
                        div()
                            .px_4()
                            .py_3()
                            .child(self.prompt_section(&saved, window, cx)),
                    )
                });
        v_flex().gap_6().child(transcription).child(formatting)
    }
}
