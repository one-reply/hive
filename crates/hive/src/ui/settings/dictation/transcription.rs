//! The Transcription card: the model that turns a recording into text, and its prompt.
//! Keys and model catalogs belong to `AiProviders`, the choice to `Store`.
use crate::{
    app::AppState,
    state::ai_providers::{AiProviders, KeyStatus, Models},
    ui::{
        hover::{ButtonLook, Hover, SmoothButton as _},
        text_field::TextField,
    },
};
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::{
    assets::IconName as Lucide,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::Button,
        combobox::{Combobox, ComboboxEvent, ComboboxState},
        h_flex,
        input::{InputEvent, Textarea, TextareaState},
        searchable_list::{SearchableListItem, SearchableVec},
        select::{Select, SelectEvent, SelectState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use hive_core::dictation::{DEFAULT_PROMPT, LANGUAGES, Recipe};
use hive_core::llm::{AUDIO_PROVIDERS, Provider};

use crate::ui::settings::section::{Item, Section};

mod prompt;

pub(super) const TRANSCRIPTION: Item = Item::new(
    "Transcription",
    "The model that turns a recording into text. Dictate a task in New run: hold Space in \
     the Task field or click the microphone.",
)
.keywords(&[
    "microphone",
    "voice",
    "speech",
    "transcription",
    "language",
    "vocabulary",
    "dictionary",
]);

/// Tint behind the Ready / Needs setup label.
const STATE_TINT: f32 = 0.15;
/// Rows of the vocabulary field: a few lines of terms before it scrolls.
const VOCABULARY_ROWS: usize = 3;

/// A provider that takes audio, as the picker lists it.
#[derive(Clone, IntoElement)]
struct ProviderItem {
    provider: Provider,
    status: &'static str,
    available: bool,
}

impl SearchableListItem for ProviderItem {
    type Value = Provider;
    fn title(&self) -> SharedString {
        format!("{}{}", self.provider.name(), self.status).into()
    }
    fn display_title(&self) -> Option<AnyElement> {
        Some(self.clone().into_any_element())
    }
    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.clone()
    }
    fn value(&self) -> &Provider {
        &self.provider
    }
    fn disabled(&self) -> bool {
        !self.available
    }
}

impl RenderOnce for ProviderItem {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        h_flex()
            .min_w_0()
            .items_center()
            .gap_2()
            .child(
                Icon::default()
                    .data(super::super::ai::logo(self.provider))
                    .size_4()
                    .flex_none(),
            )
            .child(div().min_w_0().truncate().child(self.provider.name()))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.status),
            )
    }
}

/// The providers to offer: those with a key, and the saved one even when its key is gone,
/// so the picker never shows an empty selection for a saved choice.
fn provider_items(providers: &AiProviders, saved: Option<Provider>) -> Vec<ProviderItem> {
    AUDIO_PROVIDERS
        .into_iter()
        .filter_map(|provider| {
            let (available, status) =
                super::super::ai::availability(providers.provider(provider).status);
            (available || saved == Some(provider)).then_some(ProviderItem {
                provider,
                status,
                available,
            })
        })
        .collect()
}

/// The models to offer: those of the catalog that take a recording, and the saved one even
/// when the catalog failed to load or no longer lists it.
fn model_items(models: &Models, saved: Option<&str>) -> Vec<String> {
    let mut items: Vec<String> = match models {
        Models::Ready(models) => models
            .iter()
            .filter(|model| model.accepts_audio())
            .map(|model| model.id.clone())
            .collect(),
        _ => Vec::new(),
    };
    if let Some(saved) = saved
        && !items.iter().any(|id| id == saved)
    {
        items.insert(0, saved.to_owned());
    }
    items
}

/// What is still missing before dictation can work, in the order the user fixes it.
fn setup_notice(recipe: &Recipe, key: Option<KeyStatus>) -> Option<&'static str> {
    if recipe.provider().is_none() {
        return Some("Choose a provider that has an API key in AI settings.");
    }
    if key == Some(KeyStatus::Missing) {
        return Some("Selected provider has no API key. Add it in AI settings.");
    }
    if recipe.model().is_none() {
        return Some("Choose a model to turn dictation on.");
    }
    None
}

pub(in crate::ui::settings) struct TranscriptionCard {
    providers: Entity<AiProviders>,
    provider: Entity<SelectState<SearchableVec<ProviderItem>>>,
    model: Entity<SelectState<SearchableVec<String>>>,
    languages: Entity<ComboboxState<SearchableVec<String>>>,
    vocabulary: Entity<TextareaState>,
    prompt: Entity<TextareaState>,
    /// Whether the prompt shows as its field rather than as a preview of its first lines.
    editing_prompt: bool,
    error: Option<SharedString>,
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
        let languages = cx.new(|cx| {
            let names = LANGUAGES.map(str::to_owned).to_vec();
            let mut combobox = ComboboxState::new(SearchableVec::new(names), vec![], window, cx)
                .multiple(true)
                .searchable(true);
            let saved = recipe(cx).languages().to_vec();
            combobox.set_selected_values(&saved, window, cx);
            combobox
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
                card.sync(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(&provider, window, |card, _, event, window, cx| {
                let SelectEvent::Confirm(provider) = event;
                card.error = edit(cx, |recipe| recipe.set_provider(*provider))
                    .err()
                    .map(|error| error.to_string().into());
                card.sync(window, cx);
                cx.notify();
            }),
            cx.subscribe(&model, |_, _, event, cx| {
                let SelectEvent::Confirm(model) = event;
                edit(cx, |recipe| recipe.set_model(model.clone()));
                cx.notify();
            }),
            cx.subscribe(&languages, |card, _, event, cx| {
                let ComboboxEvent::Change(languages) = event else {
                    return;
                };
                card.error = edit(cx, |recipe| recipe.set_languages(languages.clone()))
                    .err()
                    .map(|error| error.to_string().into());
                cx.notify();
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
            languages,
            vocabulary,
            prompt,
            editing_prompt: false,
            error: None,
            _subscriptions: subscriptions,
        };
        card.sync(window, cx);
        card
    }

    /// Re-reads which providers have a key: it changes on the AI page, outside this card.
    pub(in crate::ui::settings) fn refresh(&self, cx: &mut Context<Self>) {
        self.providers.update(cx, |providers, cx| {
            for provider in AUDIO_PROVIDERS {
                providers.check(provider, cx);
            }
        });
    }

    fn save_prompt(&mut self, cx: &mut App) {
        let prompt = self.prompt.read(cx).value().to_string();
        self.error = edit(cx, |recipe| recipe.set_prompt(prompt))
            .err()
            .map(|error| error.to_string().into());
    }

    fn save_vocabulary(&mut self, cx: &mut App) {
        let text = self.vocabulary.read(cx).value().to_string();
        self.error = edit(cx, |recipe| recipe.set_vocabulary(&text))
            .err()
            .map(|error| error.to_string().into());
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
        cx: &mut Context<Self>,
    ) -> Div {
        let state = self.providers.read(cx).provider(provider);
        let configured = state.status == KeyStatus::Configured;
        let loading = matches!(state.models, Models::Loading) || state.status.is_busy();
        let listed = |id: &str| match &state.models {
            Models::Ready(models) => models.iter().any(|m| m.id == id && m.accepts_audio()),
            _ => true,
        };
        let error: Option<SharedString> = match &state.models {
            Models::Failed(error) => Some(error.clone()),
            Models::Ready(models) if !models.iter().any(|m| m.accepts_audio()) => {
                Some("This provider lists no model that takes audio.".into())
            }
            _ if saved.is_some_and(|id| !listed(id)) => Some(
                "Saved model is no longer listed. Select another model if dictation fails.".into(),
            ),
            _ => None,
        };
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
                            .accessibility_label("Dictation model")
                            .disabled(loading || !configured),
                    )
                    .child(
                        Button::new("reload-dictation-models")
                            .cursor_pointer()
                            .small()
                            .ghost()
                            .icon(Lucide::RefreshCw)
                            .loading(loading)
                            .disabled(loading || !configured)
                            .tooltip("Reload models / Retry")
                            .on_click(cx.listener(move |card, _, _, cx| {
                                card.providers.update(cx, |providers, cx| {
                                    providers.load_models(provider, true, cx)
                                })
                            })),
                    ),
            )
            .when_some(error, |column, error| {
                column.child(div().text_sm().text_color(cx.theme().danger).child(error))
            })
    }
}

/// The name of a field, a step quieter than the card's title.
fn label(text: &'static str) -> Div {
    div().text_sm().font_weight(FontWeight::MEDIUM).child(text)
}

impl TranscriptionCard {
    /// Whether dictation can run as set up, shown beside the section's title.
    fn state(ready: bool, cx: &App) -> Div {
        let theme = cx.theme();
        let (status, color) = if ready {
            ("Ready", theme.success)
        } else {
            ("Needs setup", theme.warning)
        };
        h_flex()
            .flex_none()
            .gap_1p5()
            .px_2()
            .py_0p5()
            .rounded_full()
            .bg(color.opacity(STATE_TINT))
            .text_xs()
            .text_color(color)
            .child(div().size_1p5().rounded_full().bg(color))
            .child(status)
    }
}

impl Render for TranscriptionCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let saved = recipe(cx).clone();
        let key = saved
            .provider()
            .map(|provider| self.providers.read(cx).provider(provider).status);
        let notice = setup_notice(&saved, key);
        let model = saved
            .provider()
            .map(|provider| self.model_control(provider, saved.model(), cx));
        let state = Self::state(notice.is_none(), cx);
        let prompt = self.prompt_section(&saved, window, cx);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let source = v_flex()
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
                                    .accessibility_label("Dictation provider")
                                    .cleanable(true),
                            ),
                    )
                    .children(model),
            )
            .when_some(notice, |source, notice| {
                source.child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .text_color(muted)
                        .child(Icon::new(Lucide::Info).size_4().flex_none())
                        .child(notice),
                )
            });
        let language = v_flex()
            .gap_2()
            .px_4()
            .py_3()
            .child(label("Languages"))
            .child(
                Combobox::new(&self.languages)
                    .placeholder("Detect automatically")
                    .search_placeholder("Search languages…")
                    .cleanable(true),
            )
            .child(div().text_xs().text_color(muted).child(
                "Choose every language you dictate in, such as Ukrainian and English when you \
                 mix English terms into Ukrainian. A model left to detect them mistakes close \
                 languages for each other.",
            ));
        let vocabulary = v_flex()
            .gap_2()
            .px_4()
            .py_3()
            .child(label("Vocabulary"))
            .child(TextField::textarea(
                Textarea::new(&self.vocabulary).aria_label("Dictation vocabulary"),
                &self.vocabulary,
                cx,
            ))
            .child(div().text_xs().text_color(muted).child(
                "Names and terms to spell exactly as written, separated by commas or new \
                 lines. Saves when you leave the field.",
            ));
        let error = self.error.clone().map(|error| {
            div()
                .px_4()
                .py_3()
                .text_sm()
                .text_color(theme.danger)
                .child(error)
        });
        Section::titled(TRANSCRIPTION.title)
            .description(TRANSCRIPTION.description)
            .action(state)
            .row(source)
            .row(language)
            .row(vocabulary)
            .row(div().px_4().py_3().child(prompt))
            .rows(error)
    }
}

#[cfg(test)]
mod tests {
    use super::{model_items, setup_notice};
    use crate::state::ai_providers::{KeyStatus, Models};
    use hive_core::dictation::Recipe;
    use hive_core::llm::{Capability, Model, Provider};

    fn model(id: &str, capability: Capability) -> Model {
        Model {
            id: id.into(),
            name: id.into(),
            capability,
        }
    }

    #[test]
    fn only_models_that_take_audio_are_offered() {
        let models = Models::Ready(vec![
            model("text-only", Capability::Text),
            model("audio-only", Capability::Audio),
            model("both", Capability::TextAndAudio),
        ]);
        assert_eq!(model_items(&models, None), ["audio-only", "both"]);
    }

    #[test]
    fn a_saved_model_stays_offered_when_the_catalog_lacks_it_or_did_not_load() {
        let models = Models::Ready(vec![model("both", Capability::TextAndAudio)]);
        assert_eq!(model_items(&models, Some("retired")), ["retired", "both"]);
        assert_eq!(model_items(&models, Some("both")), ["both"]);
        assert_eq!(
            model_items(&Models::Failed("offline".into()), Some("both")),
            ["both"]
        );
        assert!(model_items(&Models::Loading, None).is_empty());
    }

    #[test]
    fn setup_names_the_first_missing_piece_and_is_quiet_when_ready() {
        let mut recipe = Recipe::default();
        assert!(setup_notice(&recipe, None).unwrap().contains("provider"));
        recipe.set_provider(Some(Provider::OpenAi)).unwrap();
        let missing_key = setup_notice(&recipe, Some(KeyStatus::Missing)).unwrap();
        assert!(missing_key.contains("API key"));
        assert!(
            setup_notice(&recipe, Some(KeyStatus::Configured))
                .unwrap()
                .contains("model")
        );
        recipe.set_model(Some("gpt-audio".into()));
        assert_eq!(setup_notice(&recipe, Some(KeyStatus::Configured)), None);
        // A key not checked yet does not hold the card back.
        assert_eq!(setup_notice(&recipe, Some(KeyStatus::Unknown)), None);
    }
}
