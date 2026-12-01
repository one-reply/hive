//! Model discovery belongs to the CLI that will run the step, including its local login.
use super::*;
use hive_core::agent::AgentKind;

#[derive(Default)]
pub(crate) struct Models {
    pub(crate) options: HashMap<(Host, AgentKind), Result<Vec<String>, String>>,
    loading: HashSet<(Host, AgentKind)>,
}

impl Pipelines {
    pub(crate) fn load_models(&mut self, host: Host, agent: AgentKind, cx: &mut Context<Self>) {
        let key = (host.clone(), agent);
        if !self.models.loading.insert(key.clone()) {
            return;
        }
        self.models.options.remove(&key);
        let task = cx.background_executor().spawn(async move {
            if host.is_local() {
                hive_core::agent::launch::pipeline_models(agent).map_err(|e| e.to_string())
            } else {
                hive_core::remote::pipelines::models(&host, agent, &Cancellation::default())
                    .map_err(|e| e.to_string())
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |p, cx| {
                p.models.loading.remove(&key);
                p.models.options.insert(key, result);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
