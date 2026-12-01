//! Mac-side listeners belong to the SSH host and survive worktree switches.
use super::store::Store;
use gpui_kit::*;
use hive_core::host::{Host, port::Forward};
use std::num::NonZeroU16;

pub(crate) struct Port {
    pub target: String,
    pub remote: NonZeroU16,
    pub error: Option<String>,
    listener: Option<Forward>,
    _start: Task<()>,
}
impl Port {
    pub fn local(&self) -> Option<u16> {
        self.listener.as_ref().map(Forward::local)
    }
}

pub(crate) struct Ports {
    pub items: Vec<Port>,
    store: Entity<Store>,
    _projects: Subscription,
}

impl Ports {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let projects = cx.observe(&store, |this: &mut Self, store, cx| {
            let count = this.items.len();
            this.items.retain(|p| {
                store.read(cx).state.projects.iter().any(
                    |project| matches!(&project.host, Host::Ssh { target } if target == &p.target),
                )
            });
            if count != this.items.len() {
                cx.notify();
            }
        });
        let saved = store.read(cx).state.workspace.forwarded_ports.clone();
        let mut ports = Self {
            items: Vec::new(),
            store,
            _projects: projects,
        };
        for p in saved {
            if ports
                .store
                .read(cx)
                .state
                .projects
                .iter()
                .any(|project| matches!(&project.host, Host::Ssh { target } if target == &p.target))
            {
                ports.start(&p.target, p.remote, p.local, cx);
            }
        }
        ports
    }

    pub fn start(
        &mut self,
        target: &str,
        remote: NonZeroU16,
        preferred: NonZeroU16,
        cx: &mut Context<Self>,
    ) {
        if self
            .items
            .iter()
            .any(|p| p.target == target && p.remote == remote)
        {
            return;
        }
        let host = Host::Ssh {
            target: target.into(),
        };
        let key = target.to_owned();
        let start = cx.spawn(async move |this, cx| {
            let (send, errors) = async_channel::bounded(1);
            let result = cx
                .background_executor()
                .spawn(async move {
                    Forward::start(&host, remote, preferred, move |error| {
                        let _ = send.try_send(error);
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(p) = this
                    .items
                    .iter_mut()
                    .find(|p| p.target == key && p.remote == remote)
                else {
                    return;
                };
                match result {
                    Ok(forward) => {
                        let local = NonZeroU16::new(forward.local());
                        p.listener = Some(forward);
                        this.store
                            .update(cx, |s, cx| s.set_forward(&key, remote, local, cx));
                    }
                    Err(error) => p.error = Some(error.to_string()),
                }
                cx.notify();
            });
            while let Ok(message) = errors.recv().await {
                if this
                    .update(cx, |this, cx| {
                        if let Some(p) = this
                            .items
                            .iter_mut()
                            .find(|p| p.target == key && p.remote == remote)
                            && p.error != message
                        {
                            p.error = message;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        self.items.push(Port {
            target: target.into(),
            remote,
            listener: None,
            error: None,
            _start: start,
        });
        cx.notify();
    }

    pub fn stop(&mut self, target: &str, remote: NonZeroU16, cx: &mut Context<Self>) {
        self.items
            .retain(|p| p.target != target || p.remote != remote);
        self.store
            .update(cx, |s, cx| s.set_forward(target, remote, None, cx));
        cx.notify();
    }
}
