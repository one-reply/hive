//! The language and optional text model offered in Dictation.
use super::*;
use crate::ui::settings::ai;
use gpui_kit::component::searchable_list::SearchableListItem;

#[derive(Clone)]
pub(super) struct LanguageItem(pub(super) Language);

impl SearchableListItem for LanguageItem {
    type Value = Language;

    fn title(&self) -> SharedString {
        self.0.label().into()
    }

    fn value(&self) -> &Language {
        &self.0
    }
}

#[derive(Clone, IntoElement)]
pub(super) struct ProviderItem {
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
                    .data(ai::logo(self.provider))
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
pub(super) fn provider_items(
    providers: &AiProviders,
    saved: Option<Provider>,
) -> Vec<ProviderItem> {
    Provider::ALL
        .into_iter()
        .filter_map(|provider| {
            let (available, status) = ai::availability(providers.provider(provider).status);
            (available || saved == Some(provider)).then_some(ProviderItem {
                provider,
                status,
                available,
            })
        })
        .collect()
}

/// Keep the saved ID visible if the catalog is unavailable or the model was retired.
pub(super) fn model_items(models: &Models, saved: Option<&str>) -> Vec<String> {
    let mut items: Vec<String> = models
        .text()
        .into_iter()
        .flatten()
        .map(|model| model.id.clone())
        .collect();
    if let Some(saved) = saved
        && !matches!(models, Models::Ready(list) if list.iter().any(|model| model.id == saved))
    {
        items.insert(0, saved.to_owned());
    }
    items
}

pub(super) fn setup_notice(recipe: &Recipe, key: Option<KeyStatus>) -> Option<&'static str> {
    if !recipe.formatting_enabled() {
        return None;
    }
    if recipe.provider().is_none() {
        return Some("Choose a provider or add an API key in AI settings.");
    }
    if key == Some(KeyStatus::Missing) {
        return Some("Add an API key for this provider in AI settings.");
    }
    if !recipe.is_configured() {
        return Some("Choose a text model to format your dictation.");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{LanguageItem, SearchableListItem, model_items, setup_notice};
    use crate::state::ai_providers::{KeyStatus, Models};
    use hive_core::dictation::{Language, Recipe};
    use hive_core::llm::{Capability, Model, Provider};

    #[test]
    fn the_language_picker_starts_with_auto_and_uses_native_names() {
        let items = Language::ALL.map(LanguageItem);
        assert_eq!(items[0].value(), &Recipe::default().language());
        assert_eq!(
            items.map(|item| item.title().to_string()),
            ["Auto", "English", "Русский", "Українська"]
        );
    }

    fn model(id: &str, capability: Capability) -> Model {
        Model {
            id: id.into(),
            name: id.into(),
            capability,
        }
    }

    #[test]
    fn only_models_that_generate_text_are_offered() {
        let models = Models::Ready(vec![
            model("text-only", Capability::Text),
            model("audio-only", Capability::Audio),
            model("both", Capability::TextAndAudio),
        ]);
        assert_eq!(model_items(&models, None), ["text-only", "both"]);
        assert_eq!(
            model_items(&models, Some("audio-only")),
            ["text-only", "both"]
        );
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
        assert_eq!(setup_notice(&recipe, None), None);
        recipe.set_formatting_enabled(true);
        assert!(setup_notice(&recipe, None).unwrap().contains("provider"));
        recipe.set_provider(Some(Provider::Anthropic));
        let missing_key = setup_notice(&recipe, Some(KeyStatus::Missing)).unwrap();
        assert!(missing_key.contains("API key"));
        assert!(
            setup_notice(&recipe, Some(KeyStatus::Configured))
                .unwrap()
                .contains("model")
        );
        recipe.set_model(Some("saved-model".into()));
        assert_eq!(setup_notice(&recipe, Some(KeyStatus::Configured)), None);
        // A key not checked yet does not hold the card back.
        assert_eq!(setup_notice(&recipe, Some(KeyStatus::Unknown)), None);
        recipe.set_formatting_enabled(false);
        assert_eq!(setup_notice(&recipe, Some(KeyStatus::Missing)), None);
    }
}
