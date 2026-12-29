//! Bottom bar with the Pipelines toggle, the overview of every project's pipeline runs,
//! provider limits, the controls of the file on screen and workspace controls.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::motion::{Transition, TransitionId, transition};
use gpui_kit::component::button::Button;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::scroll::ScrollableElement as _;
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
const COMPACT_STATUS: Rems = rems(48.);
const COMPACT_BAR_WIDTH: Rems = rems(1.);
const WIDE_STATUS: Rems = rems(82.);
const INACTIVE_ICON_OPACITY: f32 = 0.5;
/// Width of the details card shown on hover.
const CARD_WIDTH: Rems = rems(15.);
/// Leave the status bar, card padding and the popover's window margins outside the scroller.
const CARD_CLEARANCE: Rems = rems(4.5);
/// Height of the line between the Pipelines controls and the limits: shorter than the icons,
/// so it separates the groups without reading as a control.
const DIVIDER_HEIGHT: Pixels = px(12.);
/// How long the keep-awake icon takes to change color between off, on and holding.
const KEEP_AWAKE_TRANSITION: Duration = Duration::from_millis(180);

fn show_details(width: Pixels, rem: Pixels) -> bool {
    width >= WIDE_STATUS.to_pixels(rem)
}

fn compact(window: &Window) -> bool {
    window.viewport_size().width < COMPACT_STATUS.to_pixels(window.rem_size())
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
    let compact = compact(window);
    let width = if compact {
        COMPACT_BAR_WIDTH.to_pixels(window.rem_size())
    } else {
        BAR_WIDTH
    };
    let binding = provider.binding_window();
    let summary = if let Some(binding) = binding {
        Progress::new(("usage-bar", ix))
            .with_size(BAR_HEIGHT)
            .w(width)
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
            .w(width)
            .h(BAR_HEIGHT)
            .rounded(cx.theme().radius.min(BAR_HEIGHT / 2.))
            .bg(cx.theme().muted)
            .into_any_element()
    };
    let detailed = show_details(window.viewport_size().width, window.rem_size());
    let trigger = div()
        .id(("usage-trigger", ix))
        .debug_selector(move || format!("usage-trigger-{ix}"))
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
            (if compact {
                v_flex().gap_0p5()
            } else {
                h_flex().gap_2()
            })
            .items_center()
            .child(
                Icon::default()
                    .data(logo_svg(provider.vendor))
                    .xsmall()
                    .when(binding.is_none(), |icon| {
                        icon.text_color(cx.theme().muted_foreground.opacity(INACTIVE_ICON_OPACITY))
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
        move |_, window, cx| usage_card(&provider, window, cx),
        window,
        cx,
    )
}

fn usage_card(provider: &Provider, window: &mut Window, cx: &mut App) -> Div {
    let viewport = window.viewport_size();
    let rem = window.rem_size();
    let width = CARD_WIDTH.to_pixels(rem).min(viewport.width - rem);
    let max_height = (viewport.height - CARD_CLEARANCE.to_pixels(rem)).max(rem);
    div()
        .w(width)
        .p_3()
        .debug_selector(|| "usage-card".into())
        .child(
            usage_content(provider, window, cx)
                .max_h(max_height)
                .overflow_y_scrollbar()
                .id((ElementId::from("usage-windows"), provider.vendor.name())),
        )
}

fn usage_content(provider: &Provider, window: &mut Window, cx: &mut App) -> Div {
    let card = v_flex().gap_3().child(vendor_title(provider.vendor));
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
                .debug_selector(move || format!("usage-reset-{ix}"))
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
        let refresh = Button::new("refresh-usage")
            .cursor_pointer()
            .xsmall()
            .icon(IconName::RefreshCw)
            .loading(loading)
            .tooltip("Refresh limits")
            .on_click(move |_, _, cx| usage.update(cx, |u, cx| u.refresh(cx)))
            .smooth_hover(ButtonLook::Ghost, &refresh_hover, cx);
        let left = usage_controls(
            pipelines_open,
            self.pipelines.clone(),
            refresh,
            providers,
            window,
            cx,
        );
        let file = h_flex()
            .gap_1()
            .when_some(file, |row, file| row.child(file).child(divider(cx)))
            .children(position);
        let pinned = h_flex().gap_1().child(keep_awake).child(
            Button::new("settings")
                .cursor_pointer()
                .xsmall()
                .icon(IconName::Settings)
                .tooltip("Settings")
                .on_click(|_, _, cx| settings::open(cx))
                .smooth_hover(ButtonLook::Ghost, &settings_hover, cx),
        );
        status_row(left, file, pinned, cx)
    }
}

fn usage_controls(
    open: bool,
    overview: impl IntoElement + 'static,
    refresh: impl IntoElement + 'static,
    providers: Vec<AnyElement>,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let compact = compact(window);
    let hover = Hover::new("toggle-pipelines", window, cx);
    let toggle = Button::new("toggle-pipelines")
        .cursor_pointer()
        .xsmall()
        .icon(Lucide::Workflow)
        .when(!compact, |button| button.label("Pipelines"))
        .accessibility_label("Toggle Pipelines")
        .tooltip_with_action("Toggle Pipelines", &TogglePipelines, Some(keymap::CONTEXT))
        .on_click(|_, window, cx| window.dispatch_action(Box::new(TogglePipelines), cx))
        .panel_toggle(open, &hover, cx)
        .debug_selector(|| "pipelines".into());
    h_flex()
        .gap_2()
        .when(compact, |row| row.gap_1())
        .child(toggle)
        .child(overview)
        .child(divider(cx))
        .child(refresh)
        .child(
            h_flex()
                .gap_3()
                .when(compact, |row| row.gap_1())
                .children(providers),
        )
}

/// Never squeeze one group into another. Extra file actions and run counts can make even
/// the compact bar overflow, so let it scroll without moving Keep awake or Settings.
fn status_row(left: Div, file: Div, pinned: Div, cx: &App) -> StatusBar {
    StatusBar::new()
        .border_t_0()
        .bg(cx.theme().status_bar)
        .text_color(cx.theme().muted_foreground)
        .child(
            h_flex()
                .flex_1()
                .gap_2()
                .justify_between()
                .child(left.flex_none())
                .child(file.flex_none())
                .overflow_x_scrollbar()
                .id("status-actions"),
        )
        .child(pinned.flex_none())
}

#[cfg(test)]
mod tests;
