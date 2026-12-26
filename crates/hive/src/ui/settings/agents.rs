//! Agents page: the default CLI agent, what Hive does while agents work (notifications,
//! keeping the Mac awake, asking before closing a running agent), and the skill that teaches
//! agents the user starts in a pane to reach the others.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Side, Sizable as _,
    button::Button,
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use gpui_kit::*;
use hive_core::agent::api::stub::StubAction;
use hive_core::agent::launch::AGENTS;
use hive_core::settings::Settings;

use super::page::Page;
use super::search::Findable;
use super::section::{Item, Section, label, row, switch};
use crate::app::AppState;
use crate::state::notifications::Notifications;
use crate::state::skill_stub::{Phase, SkillStub};
use crate::state::store::Store;
use crate::ui::agent_logo;
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _};

const DEFAULT_AGENT: Item = Item::new(
    "Default CLI agent",
    "Receives Git error drafts in this worktree. Messages are never submitted automatically.",
)
.keywords(&["codex", "claude", "opencode"]);

const SKILL_STUB: Item = Item::new(
    "Skill for agents you start",
    "Lets a claude, codex, opencode or agy you start yourself in a pane list, start and message \
     the other agents. Adds a hive-agents skill to ~/.agents/skills and to the skill folders of \
     Claude Code and Antigravity; it does nothing outside Hive.",
)
.keywords(&["hive agent", "mcp", "skill"]);

/// An on/off agent preference: its row, and how to read and store it.
struct Toggle {
    item: Item,
    get: fn(&Settings) -> bool,
    set: fn(&mut Store, bool, &mut Context<Store>),
}

const NOTIFICATIONS: Toggle = Toggle {
    item: Item::new(
        "Agent notifications",
        "Show a system notification when an agent needs input or approval, or its turn fails. \
         Clicking it opens the agent's pane. A finished turn only joins Needs attention.",
    ),
    get: |settings| settings.agent_notifications,
    set: Store::set_agent_notifications,
};

/// Shown after the notifications, in this order.
const WHILE_WORKING: [Toggle; 3] = [
    Toggle {
        item: Item::new(
            "Sound when an agent needs you",
            "Play the system alert sound when an agent needs input or approval, or its turn \
             fails.",
        )
        .keywords(&["bell", "beep", "alert"]),
        get: |settings| settings.agent_sound,
        set: Store::set_agent_sound,
    },
    Toggle {
        item: Item::new(
            "Keep Mac awake while agents work",
            "Prevents idle sleep while an agent is working. The display can still sleep, and \
             closing the lid still sleeps the Mac.",
        )
        .keywords(&["caffeinate"]),
        get: |settings| settings.keep_awake_while_agents_work,
        set: Store::set_keep_awake_while_agents_work,
    },
    Toggle {
        item: Item::new(
            "Confirm closing running agents",
            "Ask before closing a terminal pane, tab or window, or quitting Hive, while a CLI \
             agent is running there.",
        ),
        get: |settings| settings.confirm_close_running_agent,
        set: Store::set_confirm_close_running_agent,
    },
];

/// The Agents settings for the settings search.
pub(super) fn findables() -> Vec<Findable> {
    let page = Page::Agents;
    [&DEFAULT_AGENT, &NOTIFICATIONS.item]
        .into_iter()
        .chain(WHILE_WORKING.iter().map(|toggle| &toggle.item))
        .chain([&SKILL_STUB])
        .map(|item| Findable::setting(page, item))
        .collect()
}

pub(super) fn render(
    skill_stub: &Entity<SkillStub>,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let store = AppState::get(cx).store.clone();
    let settings = &store.read(cx).state.settings;
    let blocked =
        settings.agent_notifications && AppState::get(cx).notifications.read(cx).is_blocked();
    let picker = agent_picker(settings, &store, cx);
    let notifications = toggle_row(&NOTIFICATIONS, settings, &store, cx);
    let while_working: Vec<_> = WHILE_WORKING
        .iter()
        .map(|toggle| toggle_row(toggle, settings, &store, cx))
        .collect();
    v_flex()
        .gap_6()
        .child(Section::titled("Default agent").row(row(DEFAULT_AGENT.label(cx), picker)))
        .child(
            Section::titled("While agents work")
                .row(notifications)
                .rows(blocked.then(|| blocked_notifications(window, cx)))
                .rows(while_working),
        )
        .child(Section::titled("Agents you start").row(skill_stub_row(skill_stub, window, cx)))
}

fn skill_stub_row(skill_stub: &Entity<SkillStub>, window: &mut Window, cx: &mut App) -> Div {
    let state = skill_stub.read(cx);
    let description = skill_stub_description(state.error(), state.foreign());
    let phase = state.phase();
    let action = match phase {
        Phase::Reading => StubAction::Install,
        Phase::Ready(action) | Phase::Changing(action) => action,
    };
    let hover = Hover::new("skill-stub-hover", window, cx);
    let skill_stub = skill_stub.clone();
    let button = Button::new("skill-stub")
        .label(action_label(action))
        .small()
        .cursor_pointer()
        .loading(!matches!(phase, Phase::Ready(_)))
        .on_click(move |_, _, cx| skill_stub.update(cx, |skill_stub, cx| skill_stub.apply(cx)))
        .smooth_hover(ButtonLook::Outline, &hover, cx);
    let title = match description {
        Some(text) => label(SKILL_STUB.title, text, cx),
        None => SKILL_STUB.label(cx),
    };
    row(title, button)
}

fn action_label(action: StubAction) -> &'static str {
    match action {
        StubAction::Install => "Install",
        StubAction::Update => "Update",
        StubAction::Remove => "Remove",
    }
}

/// The row's description when it has more to say than the item's own.
fn skill_stub_description(error: Option<&SharedString>, foreign: usize) -> Option<SharedString> {
    if let Some(error) = error {
        return Some(error.clone());
    }
    (foreign > 0).then(|| {
        format!(
            "{} {foreign} skill folder{} already {} {} own hive-agents skill; Hive leaves {} \
             alone.",
            SKILL_STUB.description,
            if foreign == 1 { "" } else { "s" },
            if foreign == 1 { "has" } else { "have" },
            if foreign == 1 { "its" } else { "their" },
            if foreign == 1 { "it" } else { "them" },
        )
        .into()
    })
}

fn toggle_row(
    toggle: &'static Toggle,
    settings: &Settings,
    store: &Entity<Store>,
    cx: &App,
) -> Div {
    let store = store.clone();
    row(
        toggle.item.label(cx),
        switch(&toggle.item, (toggle.get)(settings), move |checked, cx| {
            store.update(cx, |store, cx| (toggle.set)(store, checked, cx))
        }),
    )
}

/// A button naming the default agent, with a menu of every agent Hive can start.
fn agent_picker(settings: &Settings, store: &Entity<Store>, cx: &App) -> impl IntoElement + use<> {
    let agent = settings.default_cli_agent();
    let store = store.clone();
    Button::new("default-cli-agent")
        .cursor_pointer()
        .small()
        .icon(agent_logo::icon(agent, cx))
        .label(agent.name())
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, cx| {
            // The check moves right so the left column stays free for logos.
            AGENTS
                .into_iter()
                .fold(menu.check_side(Side::Right), |menu, choice| {
                    let store = store.clone();
                    menu.item(
                        PopupMenuItem::new(choice.name())
                            .icon(agent_logo::icon(choice, cx))
                            .checked(choice == agent)
                            .on_click(move |_, _, cx| {
                                store
                                    .update(cx, |store, cx| store.set_default_cli_agent(choice, cx))
                            }),
                    )
                })
        })
}

/// macOS accepts the posts of an app it blocked and never shows them, so say so here.
fn blocked_notifications(window: &mut Window, cx: &mut App) -> Div {
    let hover = Hover::new("open-notification-settings-hover", window, cx);
    let title = h_flex()
        .gap_2()
        .items_start()
        .min_w_0()
        .child(
            Icon::new(Lucide::CircleAlert)
                .small()
                .text_color(cx.theme().warning),
        )
        .child(label(
            "Blocked by macOS",
            "Agent notifications stay hidden until you allow Hive in System Settings → \
             Notifications.",
            cx,
        ));
    let open = Button::new("open-notification-settings")
        .label("Open System Settings")
        .small()
        .cursor_pointer()
        .on_click(|_, _, cx| Notifications::open_system_settings(cx))
        .smooth_hover(ButtonLook::Outline, &hover, cx);
    row(title, open)
}

#[cfg(test)]
mod tests {
    use super::{SKILL_STUB, skill_stub_description};
    use gpui_kit::SharedString;

    #[test]
    fn the_skill_row_shows_an_error_first_then_folders_hive_leaves_alone() {
        assert_eq!(skill_stub_description(None, 0), None);
        let error = SharedString::from("cannot change /x: denied");
        assert_eq!(skill_stub_description(Some(&error), 2), Some(error));
        let one = skill_stub_description(None, 1).unwrap();
        assert!(one.starts_with(SKILL_STUB.description));
        assert!(one.ends_with(
            "1 skill folder already has its own hive-agents skill; Hive leaves it alone."
        ));
        let two = skill_stub_description(None, 2).unwrap();
        assert!(two.ends_with(
            "2 skill folders already have their own hive-agents skill; Hive leaves them alone."
        ));
    }
}
