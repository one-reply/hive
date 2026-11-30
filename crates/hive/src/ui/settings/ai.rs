//! AI page: one row per LLM provider with the state of its key, and the form that adds one.
//! Credential IO and validation belong to AiProviders / hive-core.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hive_core::llm::Provider;

use super::page::Page;
use super::search::{Destination, Findable};
use super::section::Section;
use crate::app::AppState;
use crate::state::ai_providers::{AiProviders, KeyStatus};
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _};
use crate::ui::text_field::TextField;

const INPUT_MIN_WIDTH: Pixels = px(150.);
const LOGO_TILE: Pixels = px(32.);
const LOGO_SIZE: Pixels = px(18.);
/// The form and messages under a provider line up with its name, past the logo.
const TEXT_INSET: Pixels = px(44.);
const STATUS_DOT: Pixels = px(6.);

/// Each provider for the settings search, by its name.
pub(super) fn findables() -> Vec<Findable> {
    Provider::ALL
        .into_iter()
        .map(|provider| {
            Findable::new(
                provider.name(),
                "API key",
                &["key", "keychain", "llm"],
                Destination::Page(Page::Ai),
            )
        })
        .collect()
}

/// How a key's state reads: good, neutral or a problem.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Tone {
    Positive,
    Neutral,
    Negative,
}

/// The line under a provider's name for each state of its key.
fn status_line(status: KeyStatus) -> (&'static str, Tone) {
    match status {
        KeyStatus::Configured => ("Connected", Tone::Positive),
        KeyStatus::Missing => ("Not connected", Tone::Neutral),
        KeyStatus::Checking => ("Checking Keychain…", Tone::Neutral),
        KeyStatus::Saving => ("Verifying key…", Tone::Neutral),
        KeyStatus::Deleting => ("Removing key…", Tone::Neutral),
        KeyStatus::Unknown => ("Keychain unavailable", Tone::Negative),
    }
}

struct ProviderInput {
    provider: Provider,
    input: Entity<InputState>,
    /// The add-key form is open.
    editing: bool,
}

pub(super) struct AiPage {
    providers: Entity<AiProviders>,
    inputs: Vec<ProviderInput>,
    _subscriptions: Vec<Subscription>,
}

impl AiPage {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let providers = AppState::get(cx).ai_providers.clone();
        let mut subscriptions = vec![cx.observe_in(&providers, window, |this, _, window, cx| {
            // A key that was saved closes its form and leaves no copy in the field; a failed
            // one keeps the form open next to its error.
            for row in &mut this.inputs {
                if this.providers.read(cx).provider(row.provider).status == KeyStatus::Configured {
                    row.editing = false;
                    if !row.input.read(cx).value().is_empty() {
                        row.input
                            .update(cx, |input, cx| input.set_value("", window, cx));
                    }
                }
            }
            cx.notify();
        })];
        let inputs = Provider::ALL
            .into_iter()
            .map(|provider| {
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .masked(true)
                        .placeholder("Paste API key")
                });
                subscriptions.push(cx.subscribe(&input, move |this, _, event, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.save(provider, cx);
                    }
                    cx.notify();
                }));
                ProviderInput {
                    provider,
                    input,
                    editing: false,
                }
            })
            .collect();
        Self {
            providers,
            inputs,
            _subscriptions: subscriptions,
        }
    }

    /// Leaving the page closes every form and forgets what was typed.
    pub(super) fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for row in &mut self.inputs {
            row.editing = false;
            row.input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    pub(super) fn refresh(&self, cx: &mut Context<Self>) {
        self.providers
            .update(cx, |providers, cx| providers.refresh(cx));
    }

    fn save(&self, provider: Provider, cx: &mut Context<Self>) {
        let Some(row) = self.inputs.iter().find(|row| row.provider == provider) else {
            return;
        };
        let value = row.input.read(cx).value().to_string();
        self.providers
            .update(cx, |providers, cx| providers.save(provider, value, cx));
    }

    fn set_editing(
        &mut self,
        provider: Provider,
        editing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.inputs.iter_mut().find(|row| row.provider == provider) else {
            return;
        };
        row.editing = editing;
        row.input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            if editing {
                input.focus(window, cx);
            }
        });
        cx.notify();
    }

    fn render_provider(
        &self,
        row: &ProviderInput,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let provider = row.provider;
        let state = self.providers.read(cx).provider(provider);
        let (status, error) = (state.status, state.error.clone());
        let theme = cx.theme();
        let (text, tone) = status_line(status);
        let tone_color = match tone {
            Tone::Positive => theme.success,
            Tone::Neutral => theme.muted_foreground,
            Tone::Negative => theme.danger,
        };
        let open = row.editing || status == KeyStatus::Saving;
        let logo = div()
            .size(LOGO_TILE)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(Icon::default().data(logo(provider)).size(LOGO_SIZE));
        let name = v_flex()
            .flex_1()
            .min_w_0()
            .gap_0p5()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(provider.name()),
            )
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .text_xs()
                    .text_color(tone_color)
                    .child(div().size(STATUS_DOT).rounded_full().bg(tone_color))
                    .child(text),
            );
        let action = (!open).then(|| self.render_action(provider, status, window, cx));
        v_flex()
            .gap_3()
            .px_4()
            .py_3()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(logo)
                    .child(name)
                    .children(action),
            )
            .when(open, |block| {
                block.child(self.render_form(row, status, window, cx))
            })
            .when_some(error, |block, error| {
                block.child(
                    div()
                        .pl(TEXT_INSET)
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(error),
                )
            })
    }

    /// What can be done with the key now: remove it, add one, or retry the Keychain.
    fn render_action(
        &self,
        provider: Provider,
        status: KeyStatus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = ("key-action", provider as usize);
        let hover = Hover::new(id, window, cx).enabled(!status.is_busy());
        let button = Button::new(id)
            .cursor_pointer()
            .small()
            .loading(status.is_busy())
            .disabled(status.is_busy());
        match status {
            KeyStatus::Configured | KeyStatus::Deleting => {
                let providers = self.providers.clone();
                button
                    .label("Remove key")
                    .on_click(move |_, window, cx| {
                        confirm_remove(providers.clone(), provider, window, cx)
                    })
                    .smooth_hover(ButtonLook::Ghost, &hover, cx)
                    .into_any_element()
            }
            KeyStatus::Missing | KeyStatus::Saving => button
                .icon(Lucide::Plus)
                .label("Add key")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_editing(provider, true, window, cx)
                }))
                .smooth_hover(ButtonLook::Outline, &hover, cx)
                .into_any_element(),
            KeyStatus::Checking | KeyStatus::Unknown => {
                let providers = self.providers.clone();
                button
                    .icon(Lucide::RotateCcw)
                    .label("Retry")
                    .on_click(move |_, _, cx| {
                        providers.update(cx, |providers, cx| providers.check(provider, cx))
                    })
                    .smooth_hover(ButtonLook::Ghost, &hover, cx)
                    .into_any_element()
            }
        }
    }

    /// The masked field with Verify & Save and Cancel, under the provider's name.
    fn render_form(
        &self,
        row: &ProviderInput,
        status: KeyStatus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let provider = row.provider;
        let saving = status == KeyStatus::Saving;
        let can_save = !status.is_busy() && !row.input.read(cx).value().is_empty();
        let save_hover = Hover::new(("save-key", provider as usize), window, cx).enabled(can_save);
        let cancel_hover =
            Hover::new(("cancel-key", provider as usize), window, cx).enabled(!saving);
        h_flex()
            .pl(TEXT_INSET)
            .gap_2()
            .flex_wrap()
            .child(
                div()
                    .flex_1()
                    .min_w(INPUT_MIN_WIDTH)
                    .child(TextField::input(
                        Input::new(&row.input)
                            .disabled(saving)
                            .aria_label(format!("{} API key", provider.name())),
                        &row.input,
                        cx,
                    )),
            )
            .child(
                Button::new(("save-key", provider as usize))
                    .cursor_pointer()
                    .small()
                    .label("Verify & Save")
                    .loading(saving)
                    .disabled(!can_save)
                    .on_click(cx.listener(move |this, _, _, cx| this.save(provider, cx)))
                    .smooth_hover(ButtonLook::Primary, &save_hover, cx),
            )
            .child(
                Button::new(("cancel-key", provider as usize))
                    .cursor_pointer()
                    .small()
                    .label("Cancel")
                    .disabled(saving)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_editing(provider, false, window, cx)
                    }))
                    .smooth_hover(ButtonLook::Ghost, &cancel_hover, cx),
            )
    }
}

impl Render for AiPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<Div> = self
            .inputs
            .iter()
            .map(|row| self.render_provider(row, window, cx))
            .collect();
        Section::titled("Providers").rows(rows)
    }
}

fn confirm_remove(
    providers: Entity<AiProviders>,
    provider: Provider,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_alert_dialog(cx, move |alert, _, _| {
        let providers = providers.clone();
        let alert = alert
            .confirm()
            .title(format!("Remove {} API key?", provider.name()))
            .description("Remove this key from Hive's Keychain storage. This does not revoke it with the provider.");
        crate::ui::destructive::confirmation(alert, "Remove Key", move |_, cx| {
            providers.update(cx, |providers, cx| providers.delete(provider, cx));
            true
        })
    });
}

/// Whether a provider can be chosen in a settings picker, and what the picker says after
/// its name when it cannot: a provider is of use only once its key is known to be there.
pub(super) fn availability(status: KeyStatus) -> (bool, &'static str) {
    match status {
        KeyStatus::Configured => (true, ""),
        status if status.is_busy() => (false, " · checking"),
        _ => (false, " · unavailable"),
    }
}

pub(super) fn logo(provider: Provider) -> &'static [u8] {
    match provider {
        Provider::GoogleAi => include_bytes!("../../../assets/google-ai.svg"),
        Provider::OpenAi => include_bytes!("../../../assets/openai.svg"),
        Provider::OpenRouter => include_bytes!("../../../assets/openrouter.svg"),
        Provider::Anthropic => include_bytes!("../../../assets/anthropic.svg"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Tone, status_line};
    use crate::state::ai_providers::KeyStatus;

    #[test]
    fn every_key_state_has_its_own_line() {
        let states = [
            KeyStatus::Unknown,
            KeyStatus::Checking,
            KeyStatus::Missing,
            KeyStatus::Configured,
            KeyStatus::Saving,
            KeyStatus::Deleting,
        ];
        let lines: Vec<_> = states.iter().map(|status| status_line(*status)).collect();
        for (ix, (text, _)) in lines.iter().enumerate() {
            assert!(!text.is_empty());
            assert!(
                !lines[..ix].iter().any(|(other, _)| other == text),
                "{text} repeats"
            );
        }
        assert_eq!(status_line(KeyStatus::Configured).1, Tone::Positive);
        assert_eq!(status_line(KeyStatus::Unknown).1, Tone::Negative);
        assert_eq!(status_line(KeyStatus::Missing).1, Tone::Neutral);
    }
}
