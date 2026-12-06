//! Starting or discarding the run: a bar pinned under the form, so the action and what
//! still blocks it stay in view however long the form grows.
use super::*;
use crate::ui::disclosure::{lingering, reveal};
use crate::ui::key_hint;
use gpui_kit::component::input::Enter;

/// How much of the button's text color the shortcut keeps, so the label stays the loudest.
const SHORTCUT_OPACITY: f32 = 0.7;

impl LaunchForm {
    /// The text fields bind secondary Enter themselves and a multi-line one would add a
    /// line, so a run that can start takes the key before they see it.
    pub(super) fn start_on_secondary_enter(
        &mut self,
        enter: &Enter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let blocked = self.blocked_by(cx).is_some();
        let branch_menu_open = self.bindings.iter().any(Binding::branch_menu_open);
        if start::starts_run(enter.secondary, blocked, branch_menu_open) {
            cx.stop_propagation();
            self.request_start(window, cx);
        }
    }

    /// A changed form holds what the user typed, so discarding it asks first, as replacing it
    /// does; a form left as it opened has nothing to lose and just closes.
    fn request_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_modified(cx) {
            self.discard(window, cx);
            return;
        }
        let form = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let form = form.clone();
            let alert = alert
                .confirm()
                .title("Discard this run draft?")
                .description("The task, criteria and repositories you entered are removed.");
            crate::ui::destructive::confirmation(alert, "Discard draft", move |window, cx| {
                let _ = form.update(cx, |form, cx| form.discard(window, cx));
                true
            })
        });
    }

    fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.abandon();
        let _ = self.parent.update(cx, |p, cx| {
            p.discard_draft(cx);
            p.home(window, cx);
        });
    }

    /// Leaves the form for later: writes what the delayed save still holds back, then
    /// returns to the library, where **Resume draft** reopens it.
    fn save_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.draft_save = None;
        self.save_draft(cx);
        let _ = self.parent.update(cx, |p, cx| p.home(window, cx));
    }

    pub(super) fn action_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        // The error stands above the row, so the space between them folds away with it.
        let error =
            lingering("launch-error", self.error.clone(), window, cx).map(|(error, amount)| {
                let line = div()
                    .pb_2()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(error);
                reveal("launch-error", amount, line)
            });
        let blocked = self.blocked_by(cx);
        let starting = self.is_starting();
        let direct = self.is_direct();
        let shortcut = Keystroke::parse_with_os("secondary-enter", cx.platform_info().os)
            .inspect_err(|err| tracing::error!(%err, "start shortcut does not parse"))
            .ok()
            .map(|key| div().opacity(SHORTCUT_OPACITY).child(key_hint::label(&key)));
        let hover =
            Hover::new("start-planning", window, cx).enabled(blocked.is_none() && !starting);
        let submit = Button::new("start-planning")
            .cursor_pointer()
            .with_size(ButtonSize::Medium)
            .icon(Lucide::Play)
            .label(start_label(self.is_test(), direct))
            .children(shortcut)
            .loading(starting)
            .disabled(blocked.is_some() || starting)
            .on_click(cx.listener(|this, _, window, cx| this.request_start(window, cx)))
            .smooth_hover(ButtonLook::Primary, &hover, cx);
        let discard = bar_icon(
            "discard-launch-draft",
            "Discard draft",
            Lucide::Trash,
            true,
            window,
            cx,
            |form, w, cx| form.request_discard(w, cx),
        );
        // A form left as it opened is not a draft, so there is nothing to save.
        let save = bar_icon(
            "save-launch-draft",
            "Save draft and close",
            Lucide::Save,
            self.is_modified(cx),
            window,
            cx,
            |form, w, cx| form.save_and_close(w, cx),
        );
        let status: SharedString = match blocked {
            Some(blocker) => self.blocker_message(blocker, cx),
            None if starting => "Reading the repositories again before the run starts…".into(),
            None => ready_status(self.is_test(), direct).into(),
        };
        let row = h_flex()
            .w_full()
            .gap_2()
            .child(div().flex_1().min_w_0().child(subtle(status, cx)))
            .child(discard)
            .child(save)
            .child(submit);
        h_flex()
            .flex_none()
            .justify_center()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                v_flex()
                    .w_full()
                    .max_w(COMPOSER_WIDTH)
                    .children(error)
                    .child(row),
            )
    }
}

/// An icon-only action of the bar, as tall as the Start button beside it.
fn bar_icon(
    id: &'static str,
    label: &'static str,
    icon: Lucide,
    enabled: bool,
    window: &mut Window,
    cx: &mut Context<LaunchForm>,
    click: impl Fn(&mut LaunchForm, &mut Window, &mut Context<LaunchForm>) + 'static,
) -> Stateful<Div> {
    let hover = Hover::new(id, window, cx).enabled(enabled);
    Button::new(id)
        .cursor_pointer()
        .with_size(ButtonSize::Medium)
        .icon(icon)
        .accessibility_label(label)
        .tooltip(label)
        .disabled(!enabled)
        .on_click(cx.listener(move |form, _, w, cx| click(form, w, cx)))
        .smooth_hover(ButtonLook::Ghost, &hover, cx)
}

/// The start button: a quick start skips the planner and goes straight to the work.
fn start_label(test: bool, direct: bool) -> &'static str {
    match (test, direct) {
        (_, false) => "Start planning",
        (false, true) => "Start development",
        (true, true) => "Start testing",
    }
}

/// What follows the start of a run that can start, said beside the button.
fn ready_status(test: bool, direct: bool) -> &'static str {
    match (test, direct) {
        (false, false) => "You approve the plan before development.",
        (false, true) => "QA and your final acceptance follow development.",
        (true, false) => "You approve the test plan before testing.",
        (true, true) => "You read the results when testing ends.",
    }
}

#[cfg(test)]
mod tests {
    use super::{ready_status, start_label};

    #[test]
    fn a_test_run_speaks_of_testing_where_a_code_run_speaks_of_development() {
        assert_eq!(start_label(false, false), "Start planning");
        assert_eq!(start_label(true, false), "Start planning");
        assert_eq!(start_label(false, true), "Start development");
        assert_eq!(start_label(true, true), "Start testing");
        for direct in [false, true] {
            assert!(ready_status(false, direct).contains("development"));
            assert!(!ready_status(true, direct).contains("development"));
        }
    }
}
