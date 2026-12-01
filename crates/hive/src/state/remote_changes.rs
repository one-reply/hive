//! One live watch for the selected SSH worktree. A failed watch leaves existing polls in charge.
use crate::app::AppState;
use gpui_kit::*;
use hive_core::projects::Target;
use std::time::Duration;

#[derive(Default)]
pub(crate) struct RemoteChanges {
    target: Option<Target>,
    ready: bool,
    worker: Option<Task<()>>,
    updates: Option<Task<()>>,
}

pub(crate) struct Changed(pub Target, pub hive_core::remote::watch::Changes);
impl EventEmitter<Changed> for RemoteChanges {}

pub(crate) fn watching(target: &Target, cx: &App) -> bool {
    if target.host.is_local() {
        return false;
    }
    cx.try_global::<AppState>().is_some_and(|app| {
        let changes = app.remote_changes.read(cx);
        changes.ready && changes.target.as_ref() == Some(target)
    })
}

impl RemoteChanges {
    pub(crate) fn select(&mut self, target: Option<Target>, cx: &mut Context<Self>) {
        let target = target.filter(|t| !t.host.is_local());
        if self.target == target {
            return;
        }
        self.worker = None;
        self.updates = None;
        self.ready = false;
        self.target = target.clone();
        let Some(target) = target else { return };
        let (sender, receiver) = async_channel::bounded(1);
        let worktree = target.clone();
        self.worker = Some(cx.spawn(async move |_, cx| {
            let mut delay = 1;
            loop {
                let (t, changed) = (worktree.clone(), sender.clone());
                let (result, connected) =
                    crate::state::file_io::run(cx.background_executor().clone(), move |cancel| {
                        let mut connected = false;
                        let result = hive_core::remote::watch::subscribe(
                            &t.host,
                            &t.path,
                            cancel,
                            |delta| {
                                connected = true;
                                let _ = changed.send_blocking(Some(delta));
                            },
                        );
                        (result, connected)
                    })
                    .await;
                if let Err(error) = result {
                    tracing::warn!(%error, host = ?worktree.host, "remote file watch interrupted");
                }
                if sender.send(None).await.is_err() {
                    break;
                }
                if connected {
                    delay = 1;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(delay))
                    .await;
                delay = (delay * 2).min(60);
            }
        }));
        self.updates = Some(cx.spawn(async move |this, cx| {
            while let Ok(delta) = receiver.recv().await {
                if this
                    .update(cx, |this, cx| {
                        if this.target.as_ref() == Some(&target) {
                            this.ready = delta.is_some();
                            if let Some(delta) = delta {
                                cx.emit(Changed(target.clone(), delta));
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }
}
