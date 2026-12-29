//! The one global: registries of state entities. Views pull what they need from here
//! and `observe`/`subscribe` to the specific entity, so unrelated updates don't repaint them.

use gpui_kit::*;

use crate::state::agents::Agents;
use crate::state::ai_providers::AiProviders;
use crate::state::git::Git;
use crate::state::local_hosts::{LocalHosts, Startup};
use crate::state::terminals::Terminals;
use crate::state::updates::Updates;
use crate::state::{projects::Projects, store::Store, usage::Usage};
use hive_core::state::{Access, LoadedState, StateError};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct AppState {
    pub store: Entity<Store>,
    pub projects: Entity<Projects>,
    pub usage: Entity<Usage>,
    pub(crate) ai_providers: Entity<AiProviders>,
    pub(crate) git_hosting: Entity<crate::state::git_hosting::GitHosting>,
    pub(crate) agents: Entity<Agents>,
    pub(crate) pipelines: Entity<crate::state::pipelines::Pipelines>,
    pub(crate) attention: Entity<crate::state::attention_queue::AttentionQueue>,
    pub(crate) git: Entity<Git>,
    pub(crate) ports: Entity<crate::state::ports::Ports>,
    pub(crate) remote_changes: Entity<crate::state::remote_changes::RemoteChanges>,
    pub(crate) documents: Entity<crate::state::documents::Documents>,
    pub(crate) pull_requests: Entity<crate::state::pull_requests::PullRequests>,
    pub(crate) terminals: Arc<Terminals>,
    /// The PTY owners of local panes; absent unless the user asked for them or one still runs.
    pub(crate) local_hosts: Option<Entity<LocalHosts>>,
    pub(crate) updates: Entity<Updates>,
    pub(crate) notifications: Entity<crate::state::notifications::Notifications>,
    pub(crate) keep_awake: Entity<crate::state::keep_awake::KeepAwake>,
    pub(crate) global_dictation: Entity<crate::state::global_dictation::GlobalDictation>,
    _quit: Subscription,
    _quit_requests: Task<()>,
    _frame_recovery: Task<()>,
    _status_menu: (Task<()>, [Subscription; 2]),
    _dictation_overlay: Subscription,
    _dock_badge: Subscription,
}

impl Global for AppState {}

impl AppState {
    pub fn init(
        loaded: Result<LoadedState, StateError>,
        access: Access,
        recovery: (Vec<hive_core::files::recovery::Record>, Vec<String>),
        endpoint: Option<crate::state::agents::Endpoint>,
        hosting: Option<Startup>,
        cx: &mut App,
    ) {
        let store = cx.new(|cx| Store::new(loaded, access, cx));
        // Before any terminal is restored.
        hive_core::terminal::set_scrollback(store.read(cx).state.settings.terminal_scrollback());
        let local_hosts =
            hosting.map(|hosting| cx.new(|cx| LocalHosts::new(hosting, store.clone(), cx)));
        let projects = cx.new(|cx| Projects::new(&store, cx));
        let usage = cx.new(Usage::new);
        let ai_providers = cx.new(AiProviders::new);
        let hosting_servers = store.read(cx).state.settings.hosting_servers.clone();
        let git_hosting =
            cx.new(|cx| crate::state::git_hosting::GitHosting::new(hosting_servers, cx));
        let agents = cx.new(|cx| Agents::new(endpoint, cx));
        let pipelines =
            cx.new(|cx| crate::state::pipelines::Pipelines::new(store.clone(), &agents, cx));
        let attention = cx.new(|cx| {
            crate::state::attention_queue::AttentionQueue::new(&agents, &pipelines, &projects, cx)
        });
        // The Dock icon says how many wait while Hive is behind other windows.
        let dock_badge = cx.observe(&attention, |queue, cx| {
            crate::notify::set_dock_badge(queue.read(cx).count())
        });
        let git = cx.new(|cx| Git::new(projects.clone(), cx));
        let documents =
            cx.new(|cx| crate::state::documents::Documents::new(store.clone(), recovery, cx));
        let updates = cx.new(Updates::new);
        let notifications = cx.new(crate::state::notifications::Notifications::new);
        let keep_awake = cx.new(|cx| crate::state::keep_awake::KeepAwake::new(&agents, &store, cx));
        let pull_requests = cx.new(|cx| {
            crate::state::pull_requests::PullRequests::new(projects.clone(), git.clone(), cx)
        });
        let quit = cx.on_app_quit(|cx| {
            let deadline = Instant::now() + Duration::from_secs(3);
            let app = Self::get(cx);
            let store = app.store.clone();
            let terminals = app.terminals.clone();
            let agents = app.agents.clone();
            let local_hosts = app.local_hosts.clone();
            app.git.read(cx).stop_generations();
            let pipelines = app.pipelines.clone();
            let hosting = app.git_hosting.clone();
            let documents = app.documents.clone();
            let global_dictation = app.global_dictation.clone();
            global_dictation.update(cx, |global, cx| global.cancel(cx));
            pipelines.update(cx, |pipelines, cx| pipelines.stop(cx));
            hosting.update(cx, |hosting, _| hosting.stop());
            documents.update(cx, |documents, cx| documents.flush(cx));
            store.update(cx, |store, _| store.stop());
            terminals.stop();
            // GPUI allows its returned quit futures only 200 ms and stops foreground tasks.
            // This user-approved barrier waits solely for independent background work.
            let terminals_done = terminals.wait_until(deadline)
                && local_hosts.is_none_or(|hosts| hosts.read(cx).finish_quit(deadline));
            agents.update(cx, |agents, _| agents.stop());
            let saved = store.read(cx).wait_until(deadline);
            if !terminals_done || !saved {
                tracing::error!(terminals_done, saved, "shutdown deadline exceeded");
            }
            async {}
        });
        let quit_requests = crate::quit::init(cx).unwrap_or_else(|error| {
            tracing::error!(%error, "native quit guard unavailable");
            store.update(cx, |store, _| {
                let message = format!(
                    "System quit protection unavailable: {error}. Unsaved edits will use recovery."
                );
                store.notice = Some(match store.notice.take() {
                    Some(previous) => format!("{previous}\n{message}"),
                    None => message,
                });
            });
            Task::ready(())
        });
        let frame_recovery = crate::frame_recovery::init(cx).unwrap_or_else(|error| {
            tracing::error!(%error, "frame recovery after display changes unavailable");
            Task::ready(())
        });
        let global_dictation = cx.new(|cx| {
            let mut global =
                crate::state::global_dictation::GlobalDictation::new(store.clone(), cx);
            global.listen(cx);
            global
        });
        let dictation_overlay = crate::ui::dictation_overlay::init(&global_dictation, cx);
        let status_menu = crate::ui::status_menu::init(&global_dictation, &store, cx)
            .unwrap_or_else(|error| {
                tracing::error!(%error, "menu bar item unavailable");
                (
                    Task::ready(()),
                    [Subscription::new(|| {}), Subscription::new(|| {})],
                )
            });
        let ports = cx.new(|cx| crate::state::ports::Ports::new(store.clone(), cx));
        let remote_changes = cx.new(|_| Default::default());
        cx.set_global(AppState {
            remote_changes,
            ports,
            store,
            projects,
            usage,
            ai_providers,
            git_hosting,
            agents,
            pipelines,
            attention,
            git,
            documents,
            terminals: Arc::default(),
            local_hosts,
            updates,
            notifications,
            keep_awake,
            pull_requests,
            global_dictation,
            _quit: quit,
            _quit_requests: quit_requests,
            _frame_recovery: frame_recovery,
            _status_menu: status_menu,
            _dictation_overlay: dictation_overlay,
            _dock_badge: dock_badge,
        });
    }

    pub fn get(cx: &App) -> &AppState {
        cx.global::<AppState>()
    }
}
