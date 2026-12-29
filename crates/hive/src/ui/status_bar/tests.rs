use super::{keep_awake_tooltip, level_position, level_ramp};
use crate::ui::hover::mix_colors;
use gpui::assets::IconName as Lucide;
use gpui::component::{Sizable as _, button::Button, h_flex};
use gpui::prelude::*;
use gpui::{Context, ScrollDelta, ScrollEvent, Window, div, hsla, point, px, size};
use gpui_kit as gpui;

use hive_core::{
    keychain::CredentialError,
    usage::{Provider, UsageError, UsageGroup, UsageLevel, UsageWindow, Vendor},
};

#[test]
fn percentages_and_caret_details_yield_to_controls_at_large_text_sizes() {
    assert!(super::show_details(px(1440.), px(16.)));
    assert!(!super::show_details(px(1440.), px(20.)));
    assert!(!super::show_details(px(800.), px(16.)));
}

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

#[gpui::test]
fn grouped_usage_card_renders_each_pool_within_card_width(cx: &mut gpui::TestAppContext) {
    use super::{CARD_WIDTH, usage_card};

    struct CardView(Provider);
    impl Render for CardView {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().child(usage_card(&self.0, window, cx))
        }
    }

    let provider = grouped_limits();
    cx.update(gpui_kit::init);
    let (_, cx) = cx.add_window_view(|_, _| CardView(provider));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let bounds = cx.debug_bounds("usage-card").unwrap();
    assert_eq!(bounds.size.width, CARD_WIDTH.to_pixels(px(16.)));
    assert!(bounds.size.height > gpui_kit::px(180.));
}

fn grouped_limits() -> Provider {
    let window_of = |label, percent| UsageWindow {
        label,
        percent,
        resets_at: Some(std::time::UNIX_EPOCH),
    };
    Provider::grouped(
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
    )
}

/// Real Pipelines toggle and four limit triggers, with the editor controls and run
/// count sized independently of any project, server or signed-in vendor.
struct TestBar;

impl Render for TestBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(24.));
        let button = |name: &'static str, icon: Lucide| {
            div()
                .debug_selector(move || name.into())
                .child(Button::new(name).cursor_pointer().xsmall().icon(icon))
        };
        let providers = Vendor::ALL
            .into_iter()
            .enumerate()
            .map(|(index, vendor)| {
                let limits = if vendor == Vendor::Antigravity {
                    grouped_limits()
                } else {
                    Provider::single(vendor, vec![])
                };
                super::provider_item(index, &limits, window, cx)
            })
            .collect::<Vec<_>>();
        let left = super::usage_controls(
            false,
            div().size(px(24.)),
            button("refresh", Lucide::RefreshCw),
            providers,
            window,
            cx,
        );
        let file = h_flex()
            .gap_1()
            .child(
                Button::new("tools")
                    .cursor_pointer()
                    .xsmall()
                    .icon(Lucide::Power)
                    .label("Enable tools"),
            )
            .child(button("format", Lucide::WandSparkles))
            .child(button("changes", Lucide::GitCompareArrows))
            .child(button("sources", Lucide::ChevronDown))
            .child(super::divider(cx));
        let pinned = h_flex()
            .gap_1()
            .child(button("awake", Lucide::Coffee))
            .child(button("settings", Lucide::Settings));
        div()
            .flex()
            .flex_col()
            .size_full()
            .justify_end()
            .child(super::status_row(left, file, pinned, cx))
    }
}

fn draw(cx: &mut gpui::VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

#[gpui::test]
fn a_wide_bar_adds_percentages_only_for_available_limits(cx: &mut gpui::TestAppContext) {
    cx.update(gpui::init);
    let (_, cx) = cx.add_window_view(|_, _| TestBar);
    let mut widths = |width| {
        cx.simulate_resize(size(px(width), px(420.)));
        draw(cx);
        ["usage-trigger-0", "usage-trigger-3"].map(|id| cx.debug_bounds(id).unwrap().size.width)
    };
    let [empty, available] = widths(1440.);
    assert_eq!(empty, available);
    let [empty_wide, available_wide] = widths(2160.);
    assert_eq!(empty_wide, empty);
    assert!(available_wide > available);
}

#[gpui::test]
fn narrow_status_bar_keeps_the_workspace_buttons_and_scrolls_extra_actions(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui::init);
    let (_, cx) = cx.add_window_view(|_, _| TestBar);
    for width in [960., 640., 480.] {
        cx.simulate_resize(size(px(width), px(420.)));
        draw(cx);
        let awake = cx.debug_bounds("awake").unwrap();
        let settings = cx.debug_bounds("settings").unwrap();
        let refresh = cx.debug_bounds("refresh").unwrap();
        let toggle = cx.debug_bounds("pipelines").unwrap();
        assert!(toggle.left() >= px(0.) && toggle.right() <= refresh.left());
        assert!(awake.right() <= settings.left() && settings.right() <= px(width));
        assert!(awake.top() >= px(360.) && awake.bottom() <= px(420.));
        let trigger = cx.debug_bounds("usage-trigger-3").unwrap();
        assert!(refresh.right() <= trigger.left() && trigger.right() <= awake.left());
        if width == 480. {
            assert!(cx.debug_bounds("sources").unwrap().right() > awake.left());
            cx.simulate_event(ScrollEvent {
                position: refresh.center(),
                delta: ScrollDelta::Pixels(point(px(-900.), px(0.))),
                ..Default::default()
            });
            draw(cx);
            assert_eq!(cx.debug_bounds("settings").unwrap(), settings);
            assert_eq!(cx.debug_bounds("awake").unwrap(), awake);
        }
        let sources = cx.debug_bounds("sources").unwrap();
        assert!(
            sources.right() <= awake.left(),
            "{width}: {sources:?} {awake:?}"
        );
    }
}

#[gpui::test]
fn a_short_window_can_scroll_to_the_last_reset_in_the_hover_card(cx: &mut gpui::TestAppContext) {
    cx.update(gpui::init);
    let (_, cx) = cx.add_window_view(|_, _| TestBar);
    cx.simulate_resize(size(px(960.), px(420.)));
    draw(cx);
    let trigger = cx.debug_bounds("usage-trigger-3").unwrap();
    cx.simulate_mouse_move(trigger.center(), None, Default::default());
    draw(cx);
    for _ in 0..3 {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(250));
        draw(cx);
    }
    let card = cx.debug_bounds("usage-card").unwrap();
    assert!(
        card.top() >= px(0.) && card.bottom() <= trigger.top(),
        "{card:?} {trigger:?}"
    );
    assert!(cx.debug_bounds("usage-reset-0").unwrap().bottom() <= card.bottom());
    assert!(cx.debug_bounds("usage-reset-3").unwrap().bottom() > card.bottom());
    cx.simulate_mouse_move(card.center(), None, Default::default());
    cx.simulate_event(ScrollEvent {
        position: card.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-900.))),
        ..Default::default()
    });
    draw(cx);
    let last = cx.debug_bounds("usage-reset-3").unwrap();
    assert!(
        last.top() >= card.top() && last.bottom() <= card.bottom(),
        "{card:?} {last:?}"
    );
}
