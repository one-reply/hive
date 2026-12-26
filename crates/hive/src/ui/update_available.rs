//! The card about updates: a gentle reminder that one is available, or that Hive waits for
//! the agents to install it. Sparkle still owns download and installation.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::Button;
use gpui_kit::component::{Sizable as _, WindowExt as _, notification::Notification};
use gpui_kit::*;

use crate::app::AppState;
use crate::state::updates::Updates;
use crate::ui::app_menu::CheckForUpdates;
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _};

const NOTIFICATION_ID: &str = "update-available";

pub(crate) fn sync(window: &mut Window, cx: &mut App) {
    let updates = AppState::get(cx).updates.clone();
    let state = updates.read(cx);
    let card = if let Some(busy) = state.waiting_for() {
        waiting(busy)
    } else if let Some(version) = state.reminder() {
        available(version)
    } else {
        window.remove_notification1::<Updates>(NOTIFICATION_ID, cx);
        return;
    };
    window.push_notification(
        card.id1::<Updates>(NOTIFICATION_ID)
            .placement(Anchor::BottomRight)
            .autohide(false),
        cx,
    );
}

fn available(version: &SharedString) -> Notification {
    Notification::new()
        .title(format!("Hive {version} is available"))
        .message("Update when you're ready. You choose when to install and restart.")
        .content(|_, window, cx| {
            let hover = Hover::new("install-update-hover", window, cx);
            actions(
                Button::new("install-update")
                    .label("Update")
                    .icon(Lucide::Download)
                    .small()
                    .cursor_pointer()
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(CheckForUpdates), cx))
                    .smooth_hover(ButtonLook::Primary, &hover, cx),
            )
        })
}

/// Stays while the wait lasts: closing it, by its button or the card's cross, ends the wait,
/// so Hive never restarts with nothing on screen saying it will.
fn waiting(busy: usize) -> Notification {
    Notification::new()
        .title("Update installs when agents finish")
        .message(waiting_message(busy))
        .on_close(|_, cx| stop_waiting(cx))
        .content(|_, window, cx| {
            let hover = Hover::new("cancel-update-hover", window, cx);
            actions(
                Button::new("cancel-update")
                    .label("Cancel")
                    .small()
                    .cursor_pointer()
                    .on_click(|_, _, cx| stop_waiting(cx))
                    .smooth_hover(ButtonLook::Outline, &hover, cx),
            )
        })
}

fn waiting_message(busy: usize) -> String {
    match busy {
        0 => "No agent is busy. Hive restarts in a few seconds.".into(),
        1 => "Waiting for 1 agent. Hive then restarts by itself.".into(),
        count => format!("Waiting for {count} agents. Hive then restarts by itself."),
    }
}

fn stop_waiting(cx: &mut App) {
    let updates = AppState::get(cx).updates.clone();
    updates.update(cx, |updates, cx| updates.stop_waiting(cx));
}

/// The card's button row.
fn actions(button: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .justify_end()
        .pt_3()
        .child(button)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::waiting_message;

    #[test]
    fn the_waiting_card_says_what_hive_waits_for() {
        assert!(waiting_message(0).starts_with("No agent is busy."));
        assert!(waiting_message(1).starts_with("Waiting for 1 agent."));
        assert!(waiting_message(4).starts_with("Waiting for 4 agents."));
    }
}
