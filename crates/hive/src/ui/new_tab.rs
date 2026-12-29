//! Agent choices shared by the terminal tab bar and the project sidebar.
use crate::app::AppState;
use crate::ui::agent_logo;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::{App, Context, Window};
use hive_core::agent::{
    AgentKind,
    launch::{AGENTS, Launch},
};
use hive_core::projects::Target;

pub(crate) fn agents(menu: PopupMenu, _: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let app = AppState::get(cx);
    let Some(target) = app.projects.read(cx).target() else {
        return menu.label("Select a project first");
    };
    let agents = app.agents.clone();
    let choices = if target.host.is_local() {
        agents.update(cx, |agents, cx| agents.refresh_installed(cx));
        agents.read(cx).installed()
    } else {
        &AGENTS
    };
    if choices.is_empty() && menu.is_empty() {
        return menu.label("No agent CLI found");
    }
    choices.iter().fold(menu, |menu, &kind| {
        let target = target.clone();
        menu.item(
            PopupMenuItem::new(kind.name())
                .icon(agent_logo::icon(kind, cx))
                .on_click(move |_, window, cx| {
                    let target = target.clone();
                    window.defer(cx, move |_, cx| launch(target, kind, cx));
                }),
        )
    })
}

fn launch(target: Target, kind: AgentKind, cx: &mut App) {
    let app = AppState::get(cx);
    if app.projects.read(cx).target().as_ref() == Some(&target) {
        app.agents.clone().update(cx, |agents, cx| {
            agents.start(target.host, target.path, Some(Launch::New(kind)), cx)
        });
    }
}
