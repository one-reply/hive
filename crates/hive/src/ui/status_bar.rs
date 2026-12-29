//! Bottom bar with the Pipelines toggle, the overview of every project's pipeline runs,
//! provider limits, the controls of the file on screen and workspace controls.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::motion::{Transition, TransitionId, transition};
use gpui_kit::component::button::Button;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hive_core::usage::{self, Provider, UsageLevel, UsageWindow, Vendor};
use std::time::Duration;

use crate::app::AppState;
use crate::state::keep_awake::KeepAwake;
use crate::state::store::Store;
use crate::state::usage::Usage;
use crate::ui::editor_panel::{EditorPanel, status as file_status};
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _, mix_colors};
use crate::ui::hover_card::hover_card;
use crate::ui::stepped_spinner::SteppedSpinner;
use crate::ui::workspace::{PipelinesOverview, TogglePipelines, Workspace};
use crate::ui::{keymap, settings};

/// Width of the per-provider bar in the status bar.
const BAR_WIDTH: Pixels = px(56.);
const BAR_HEIGHT: Pixels = px(3.);
const WIDE_STATUS: Rems = rems(82.);
const INACTIVE_ICON_OPACITY: f32 = 0.5;
/// Width of the details card shown on hover.
const CARD_WIDTH: Pixels = px(240.);
/// Height of the line between the Pipelines controls and the limits: shorter than the icons,
/// so it separates the groups without reading as a control.
const DIVIDER_HEIGHT: Pixels = px(12.);
/// How long the keep-awake icon takes to change color between off, on and holding.
const KEEP_AWAKE_TRANSITION: Duration = Duration::from_millis(180);

fn show_details(width: Pixels, rem: Pixels) -> bool {
    width >= WIDE_STATUS.to_pixels(rem)
}

pub struct StatusBarView {
    workspace: WeakEntity<Workspace>,
    usage: Entity<Usage>,
    store: Entity<Store>,
    keep_awake: Entity<KeepAwake>,
    pipelines: Entity<PipelinesOverview>,
    /// The editor tab on screen, whose file the bar describes; `None` for any other tab.
    editor: Option<Entity<EditorPanel>>,
    /// Turns the language server's starting badge of that file.
    file_spinner: SteppedSpinner,
    _editor: Option<Subscription>,
    _observers: [Subscription; 3],
}

impl StatusBarView {
    pub fn new(workspace: WeakEntity<Workspace>, cx: &mut Context<Self>) -> Self {
        let app = AppState::get(cx);
        let (usage, store, keep_awake) =
            (app.usage.clone(), app.store.clone(), app.keep_awake.clone());
        let observers = [
            cx.observe(&usage, |_, _, cx| cx.notify()),
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&keep_awake, |_, _, cx| cx.notify()),
        ];
        Self {
            workspace,
            usage,
            store,
            keep_awake,
            pipelines: cx.new(PipelinesOverview::new),
            editor: None,
            file_spinner: SteppedSpinner::new(cx),
            _editor: None,
            _observers: observers,
        }
    }

    /// Follows the editor tab on screen. The panel notifies when its file's diagnostics,
    /// language server or Git changes do, so the bar follows those too.
    pub(crate) fn set_editor(
        &mut self,
        editor: Option<Entity<EditorPanel>>,
        cx: &mut Context<Self>,
    ) {
        if self.editor == editor {
            return;
        }
        self._editor = editor
            .as_ref()
            .map(|editor| cx.observe(editor, |_, _, cx| cx.notify()));
        self.editor = editor;
        cx.notify();
    }

    /// Coffee cup that turns the setting on and off; it fades from muted to the foreground
    /// when on, and to the success color while it actually keeps the Mac awake.
    fn keep_awake_button(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        let enabled = self
            .store
            .read(cx)
            .state
            .settings
            .keep_awake_while_agents_work;
        let holding = self.keep_awake.read(cx).is_holding();
        let on = transition(
            "keep-awake-on",
            if enabled { 1.0_f32 } else { 0. },
            Transition::new(KEEP_AWAKE_TRANSITION).ease(ease_in_out),
            window,
            cx,
        );
        let held = transition(
            "keep-awake-holding",
            if holding { 1.0_f32 } else { 0. },
            Transition::new(KEEP_AWAKE_TRANSITION).ease(ease_in_out),
            window,
            cx,
        );
        let theme = cx.theme();
        let color = mix_colors(
            mix_colors(
                theme.muted_foreground.opacity(INACTIVE_ICON_OPACITY),
                theme.foreground,
                on,
            ),
            theme.success,
            held,
        );
        let hover = Hover::new("keep-awake", window, cx);
        let store = self.store.clone();
        Button::new("keep-awake")
            .cursor_pointer()
            .xsmall()
            .icon(Icon::new(Lucide::Coffee).text_color(color))
            .when(
                show_details(window.viewport_size().width, window.rem_size()),
                |button| button.label("Keep awake"),
            )
            .tooltip(keep_awake_tooltip(enabled, holding))
            .on_click(move |_, _, cx| {
                store.update(cx, |store, cx| {
                    store.set_keep_awake_while_agents_work(!enabled, cx)
                })
            })
            .smooth_hover(ButtonLook::Ghost, &hover, cx)
    }
}

fn keep_awake_tooltip(enabled: bool, holding: bool) -> &'static str {
    match (enabled, holding) {
        (false, _) => "Keep Mac awake while agents work: off",
        (true, false) => "Keep Mac awake while agents work: on",
        (true, true) => "Keeping this Mac awake while agents work",
    }
}

/// A thin vertical line between the Pipelines controls and the limits.
fn divider(cx: &App) -> Div {
    div()
        .flex_none()
        // The button after the line pads its icon; the counters before it end at their
        // text, so the line would sit closer to them.
        .ml_1()
        .w_px()
        .h(DIVIDER_HEIGHT)
        .bg(cx.theme().border)
}

fn logo_svg(vendor: Vendor) -> &'static [u8] {
    match vendor {
        Vendor::Claude => include_bytes!("../../assets/claude.svg"),
        Vendor::Codex => include_bytes!("../../assets/openai.svg"),
        Vendor::Cursor => include_bytes!("../../assets/cursor.svg"),
        Vendor::Antigravity => include_bytes!("../../assets/antigravity.svg"),
    }
}

fn vendor_title(vendor: Vendor) -> Div {
    h_flex()
        .gap_2()
        .items_center()
        .child(Icon::default().data(logo_svg(vendor)).xsmall())
        .child(div().font_weight(FontWeight::SEMIBOLD).child(vendor.name()))
}

/// The color of a limit's level, blending into the next one when the level changes, in step
/// with the bar's own fill.
fn level_color(
    id: impl Into<TransitionId>,
    level: UsageLevel,
    window: &mut Window,
    cx: &mut App,
) -> Hsla {
    let position = transition(
        id,
        level_position(level),
        cx.theme().motion_tokens().move_transition(),
        window,
        cx,
    );
    let theme = cx.theme();
    level_ramp(position, [theme.success, theme.warning, theme.danger])
}

fn level_position(level: UsageLevel) -> f32 {
    match level {
        UsageLevel::Ok => 0.,
        UsageLevel::Warning => 1.,
        UsageLevel::Critical => 2.,
    }
}

/// The color at `position` along ok → warning → critical. A jump from ok to critical passes
/// through the warning color, as the levels themselves do.
fn level_ramp(position: f32, [ok, warning, critical]: [Hsla; 3]) -> Hsla {
    if position <= 1. {
        mix_colors(ok, warning, position)
    } else {
        mix_colors(warning, critical, position - 1.)
    }
}

fn remaining_label(limit: &UsageWindow) -> String {
    format!("{:.0}%", limit.remaining_percent())
}

/// Show the binding limit in the bar and all windows on hover.
fn provider_item(ix: usize, provider: &Provider, window: &mut Window, cx: &mut App) -> AnyElement {
    let binding = provider.binding_window();
    let summary = if let Some(binding) = binding {
        Progress::new(("usage-bar", ix))
            .with_size(BAR_HEIGHT)
            .w(BAR_WIDTH)
            .value(binding.remaining_percent() as f32)
            .color(level_color(
                (provider.vendor.name(), "usage-level"),
                binding.level(),
                window,
                cx,
            ))
            .into_any_element()
    } else {
        // An unavailable limit has no numeric value to announce as zero remaining.
        div()
            .w(BAR_WIDTH)
            .h(BAR_HEIGHT)
            .rounded(cx.theme().radius.min(BAR_HEIGHT / 2.))
            .bg(cx.theme().muted)
            .into_any_element()
    };
    let detailed = show_details(window.viewport_size().width, window.rem_size());
    let trigger = div()
        .id(("usage-trigger", ix))
        .role(Role::Group)
        .aria_label(provider.vendor.name())
        .when(binding.is_none(), |trigger| {
            trigger.aria_description(
                provider
                    .error
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "no data".into()),
            )
        })
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    Icon::default()
                        .data(logo_svg(provider.vendor))
                        .xsmall()
                        .when(binding.is_none(), |icon| {
                            icon.text_color(
                                cx.theme().muted_foreground.opacity(INACTIVE_ICON_OPACITY),
                            )
                        }),
                )
                .when(detailed, |row| {
                    row.child(div().text_xs().child(provider.vendor.name()))
                })
                .child(summary)
                .when_some(binding.filter(|_| detailed), |row, usage| {
                    row.child(div().text_xs().child(remaining_label(usage)))
                }),
        );
    let provider = provider.clone();
    hover_card(
        ("usage-card", ix),
        Anchor::BottomLeft,
        trigger,
        move |_, window, cx| usage_card(&provider, window, cx).p_3(),
        window,
        cx,
    )
}

fn usage_card(provider: &Provider, window: &mut Window, cx: &mut App) -> Div {
    let card = v_flex()
        .w(CARD_WIDTH)
        .gap_3()
        .child(vendor_title(provider.vendor));
    if let Some(error) = &provider.error {
        return card.child(error.to_string());
    }
    if provider.groups().is_empty() {
        return card.child("no data");
    }
    let mut bar_ix = 0;
    card.children(
        provider
            .groups()
            .iter()
            .enumerate()
            .map(|(group_ix, group)| {
                let windows: Vec<Div> = group
                    .windows
                    .iter()
                    .map(|limit| {
                        let ix = bar_ix;
                        bar_ix += 1;
                        window_details(ix, limit, window, cx)
                    })
                    .collect();
                group_details(group_ix > 0, group.name.as_deref(), windows, cx)
            }),
    )
}

fn group_details(divided: bool, name: Option<&str>, windows: Vec<Div>, cx: &App) -> Div {
    v_flex()
        .gap_3()
        .when(divided, |section| {
            section.child(div().w_full().h_px().bg(cx.theme().border))
        })
        .child(
            v_flex()
                .gap_2()
                .when_some(name, |section, name| {
                    section.child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(cx.theme().muted_foreground)
                            .child(SharedString::from(name.to_owned())),
                    )
                })
                .child(v_flex().gap_3().children(windows)),
        )
}

fn window_details(ix: usize, limit: &UsageWindow, window: &mut Window, cx: &mut App) -> Div {
    let reset = limit
        .resets_at
        .map(|t| format!("{:.0}% used · resets in {}", limit.percent, usage::until(t)))
        .unwrap_or_else(|| format!("{:.0}% used", limit.percent));
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .justify_between()
                .child(div().font_weight(FontWeight::MEDIUM).child(limit.label))
                .child(format!("{} left", remaining_label(limit))),
        )
        .child(
            Progress::new(("usage-card-bar", ix))
                .small()
                .value(limit.remaining_percent() as f32)
                .color(level_color(
                    (ix, "usage-card-level"),
                    limit.level(),
                    window,
                    cx,
                )),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(reset),
        )
}

impl Render for StatusBarView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let loading = self.usage.read(cx).loading;
        let pipelines_open = self
            .workspace
            .upgrade()
            .is_some_and(|workspace| workspace.read(cx).pipelines_open());
        let pipelines_hover = Hover::new("toggle-pipelines", window, cx);
        let refresh_hover = Hover::new("refresh-usage", window, cx).enabled(!loading);
        let settings_hover = Hover::new("settings", window, cx);
        let providers: Vec<AnyElement> = self
            .usage
            .read(cx)
            .providers
            .clone()
            .iter()
            .enumerate()
            .map(|(ix, p)| provider_item(ix, p, window, cx))
            .collect();
        let usage = self.usage.clone();
        let keep_awake = self.keep_awake_button(window, cx);
        let file = self
            .editor
            .clone()
            .and_then(|editor| file_status::render(&editor, &self.file_spinner, window, cx));
        let position = self.editor.as_ref().and_then(|panel| {
            let document = panel.read(cx).document.read(cx);
            if document.content.shows_preview()
                || document.base.is_none()
                || !show_details(window.viewport_size().width, window.rem_size())
            {
                return None;
            }
            let cursor = document.editor.read(cx).cursor_position();
            Some(div().text_xs().child(format!(
                "Ln {}, Col {}    UTF-8",
                cursor.line + 1,
                cursor.character + 1
            )))
        });
        self.file_spinner.keep_ticking(cx);
        StatusBar::new()
            .border_t_0()
            .bg(cx.theme().status_bar)
            .text_color(cx.theme().muted_foreground)
            .left(
                Button::new("toggle-pipelines")
                    .cursor_pointer()
                    .xsmall()
                    .icon(Lucide::Workflow)
                    .label("Pipelines")
                    .accessibility_label("Toggle Pipelines")
                    .tooltip_with_action(
                        "Toggle Pipelines",
                        &TogglePipelines,
                        Some(keymap::CONTEXT),
                    )
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(TogglePipelines), cx))
                    .panel_toggle(pipelines_open, &pipelines_hover, cx),
            )
            .left(self.pipelines.clone())
            .left(divider(cx))
            .left(
                Button::new("refresh-usage")
                    .cursor_pointer()
                    .xsmall()
                    .icon(IconName::RefreshCw)
                    .loading(loading)
                    .tooltip("Refresh limits")
                    .on_click(move |_, _, cx| usage.update(cx, |u, cx| u.refresh(cx)))
                    .smooth_hover(ButtonLook::Ghost, &refresh_hover, cx),
            )
            .left(h_flex().gap_3().children(providers))
            .right(
                h_flex()
                    .gap_1()
                    .items_center()
                    .when_some(file, |row, file| row.child(file).child(divider(cx)))
                    .children(position)
                    .child(keep_awake)
                    .child(
                        Button::new("settings")
                            .cursor_pointer()
                            .xsmall()
                            .icon(IconName::Settings)
                            .tooltip("Settings")
                            .on_click(|_, _, cx| settings::open(cx))
                            .smooth_hover(ButtonLook::Ghost, &settings_hover, cx),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{keep_awake_tooltip, level_position, level_ramp};
    use crate::ui::hover::mix_colors;
    use gpui_kit::{hsla, px};

    #[test]
    fn provider_names_and_caret_details_yield_to_controls_at_large_text_sizes() {
        assert!(super::show_details(px(1440.), px(16.)));
        assert!(!super::show_details(px(1440.), px(20.)));
        assert!(!super::show_details(px(800.), px(16.)));
    }
    use hive_core::usage::UsageLevel;

    #[test]
    fn a_usage_bar_rests_on_its_level_color_and_blends_between_levels() {
        let (ok, warning, critical) = (
            hsla(0.35, 0.6, 0.45, 1.),
            hsla(0.1, 0.9, 0.5, 1.),
            hsla(0., 0.8, 0.5, 1.),
        );
        let ramp = |level| level_ramp(level, [ok, warning, critical]);
        assert_eq!(ramp(level_position(UsageLevel::Ok)), ok);
        assert_eq!(ramp(level_position(UsageLevel::Warning)), warning);
        assert_eq!(ramp(level_position(UsageLevel::Critical)), critical);
        assert_eq!(ramp(0.5), mix_colors(ok, warning, 0.5));
        assert_eq!(ramp(1.5), mix_colors(warning, critical, 0.5));
    }

    #[test]
    fn keep_awake_tooltip_names_each_state() {
        assert_eq!(
            keep_awake_tooltip(false, true),
            "Keep Mac awake while agents work: off"
        );
        assert_eq!(
            keep_awake_tooltip(true, false),
            "Keep Mac awake while agents work: on"
        );
        assert_eq!(
            keep_awake_tooltip(true, true),
            "Keeping this Mac awake while agents work"
        );
    }
    use hive_core::{
        keychain::CredentialError,
        usage::{Provider, UsageError, UsageWindow, Vendor},
    };

    #[test]
    fn fractional_usage_has_a_whole_percent_label() {
        let label = |percent| {
            super::remaining_label(&UsageWindow {
                label: "5h",
                percent,
                resets_at: None,
            })
        };
        assert_eq!(label(52.673861384391785), "47%");
        assert_eq!(label(52.1), "48%");
        assert_eq!(label(0.), "100%");
        assert_eq!(label(100.), "0%");
    }

    #[test]
    fn unavailable_limits_never_show_cached_usage() {
        let mut provider = Provider::single(
            Vendor::Antigravity,
            vec![UsageWindow {
                label: "5h",
                percent: 40.,
                resets_at: None,
            }],
        );
        assert!(provider.binding_window().is_some());
        for error in [
            UsageError::Credentials(CredentialError::Expired("agy")),
            UsageError::Http("offline".into()),
        ] {
            provider.error = Some(error);
            assert!(provider.binding_window().is_none());
        }
        provider.error = None;
        assert!(provider.binding_window().is_some());
        assert!(
            Provider::single(Vendor::Antigravity, vec![])
                .binding_window()
                .is_none()
        );
    }

    use gpui_kit as gpui;

    #[gpui::test]
    fn grouped_usage_card_renders_each_pool_within_card_width(cx: &mut gpui::TestAppContext) {
        use super::{CARD_WIDTH, usage_card};
        use gpui_kit::{
            Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Window, div,
        };
        use hive_core::usage::UsageGroup;

        struct CardView(Provider);
        impl Render for CardView {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div().child(usage_card(&self.0, window, cx).debug_selector(|| "usage-card".into()))
            }
        }

        let window_of = |label, percent| UsageWindow {
            label,
            percent,
            resets_at: None,
        };
        let provider = Provider::grouped(
            Vendor::Antigravity,
            vec![
                UsageGroup {
                    name: Some("Gemini Models".into()),
                    windows: vec![window_of("5h", 65.), window_of("7d", 7.)],
                },
                UsageGroup {
                    name: Some("Claude and GPT models".into()),
                    windows: vec![window_of("5h", 0.), window_of("7d", 98.)],
                },
            ],
            0,
        );
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|_, _| CardView(provider));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let bounds = cx.debug_bounds("usage-card").unwrap();
        assert_eq!(bounds.size.width, CARD_WIDTH);
        assert!(bounds.size.height > gpui_kit::px(180.));
    }
}
