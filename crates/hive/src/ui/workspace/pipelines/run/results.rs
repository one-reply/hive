//! The gate a test run ends at: its results are read, not accepted, so the user closes them,
//! has the testers run again, or turns what they found into a code run.
use super::*;

impl RunView {
    /// Done, Test again, Fix in a new run and the folder with the testers' evidence.
    pub(super) fn test_result_actions(
        &self,
        run: &Run,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut row = h_flex()
            .gap_2()
            .flex_wrap()
            .child(button_with_icon(
                "close-test-results",
                "Done",
                Lucide::Check,
                ButtonLook::Primary,
                w,
                cx,
                |v, _, cx| {
                    v.error = AppState::get(cx)
                        .pipelines
                        .clone()
                        .update(cx, |p, cx| p.accept(v.id, cx))
                        .err();
                    cx.notify();
                },
            ))
            .child(button_with_icon(
                "test-again",
                "Test again",
                Lucide::RotateCcw,
                ButtonLook::Outline,
                w,
                cx,
                |v, _, cx| {
                    v.error = AppState::get(cx)
                        .pipelines
                        .clone()
                        .update(cx, |p, cx| p.test_again(v.id, cx))
                        .err();
                    cx.notify();
                },
            ))
            .child(button_with_icon(
                "fix-in-new-run",
                "Fix in a new run",
                Lucide::Wrench,
                ButtonLook::Outline,
                w,
                cx,
                |v, w, cx| {
                    let id = v.id;
                    let _ = v
                        .parent
                        .update(cx, |panel, cx| panel.fix_in_new_run(id, w, cx));
                },
            ));
        // Hive creates the folder before the first agent starts, so at the results it is there.
        if let Some(folder) = run.test_folder() {
            let folder = folder.to_path_buf();
            row = row.child(button_with_icon(
                "open-test-evidence",
                "Open evidence folder",
                Lucide::FolderOpen,
                ButtonLook::Outline,
                w,
                cx,
                move |_, _, cx| cx.reveal_path(&folder),
            ));
        }
        row
    }
}
