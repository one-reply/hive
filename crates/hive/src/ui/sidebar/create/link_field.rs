//! Starting from an issue or a pull / merge request: its address, and what reading it fills
//! in. Nothing is sent anywhere until the user presses Create & Start.
use super::*;
use hive_core::git::pull_request::task::Link;

const BAD_LINK: &str =
    "Enter the https address of a GitHub or GitLab issue, pull request or merge request.";

/// The Task field once `loaded` arrives. What Hive put there before is replaced; what the
/// user wrote stays in front of it.
pub(super) fn merged_task(current: &str, inserted: &str, loaded: &str) -> String {
    let current = current.trim_end();
    if current.is_empty() || current == inserted.trim_end() {
        return loaded.to_owned();
    }
    if current.contains(loaded) {
        return current.to_owned();
    }
    format!("{current}\n\n{loaded}")
}

impl CreateWorktree {
    /// The address changed: what was read, or is being read, no longer belongs to it.
    pub(super) fn link_edited(&mut self, cx: &mut Context<Self>) {
        self.source = None;
        self.reading = None;
        self.error = None;
        cx.notify();
    }

    pub(super) fn read_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.link.read(cx).value();
        if self.busy || self.reading.is_some() || url.trim().is_empty() {
            return;
        }
        let Some(link) = Link::parse(&url) else {
            self.error = Some(BAD_LINK.into());
            cx.notify();
            return;
        };
        self.source = None;
        self.error = None;
        let read = self
            .projects
            .read(cx)
            .task_source(&self.host, &self.project, link, cx);
        self.reading = Some(cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.reading = None;
                match result {
                    Ok(source) => this.fill_from(source, window, cx),
                    Err(error) => {
                        tracing::warn!(%error, "could not read the linked issue or request");
                        this.error = Some(error);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn fill_from(
        &mut self,
        source: Source,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let loaded = source.task();
        let text = merged_task(&self.task.read(cx).value(), &self.inserted_task, &loaded);
        self.task
            .update(cx, |task, cx| task.set_value(text, window, cx));
        self.inserted_task = loaded;
        // A name the user typed stays.
        let current = self.name.read(cx).value();
        if current.is_empty() || *current == self.suggested_name {
            self.suggested_name = source.issue_name().unwrap_or_default();
            let suggested = self.suggested_name.clone();
            self.name
                .update(cx, |name, cx| name.set_value(suggested, window, cx));
        }
        self.source = Some(source);
    }

    pub(super) fn render_link(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let hover = Hover::new("load-link", window, cx);
        let empty = self.link.read(cx).value().trim().is_empty();
        let reading = self.reading.is_some();
        let input = TextField::input(Input::new(&self.link).disabled(self.busy), &self.link, cx);
        let load = Button::new("load-link")
            .cursor_pointer()
            .label("Load")
            .loading(reading)
            .disabled(self.busy || reading || empty)
            .on_click(cx.listener(|this, _, window, cx| this.read_link(window, cx)))
            .smooth_hover(ButtonLook::Outline, &hover, cx);
        v_flex()
            .gap_1()
            .child(field(
                "Issue or pull request (optional)",
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(input))
                    .child(load),
                cx,
            ))
            .children(self.source.as_ref().map(|source| {
                note(
                    format!(
                        "Loaded {}. Others wrote this text, so read it before starting.",
                        source.link().label()
                    ),
                    cx,
                )
            }))
    }
}
