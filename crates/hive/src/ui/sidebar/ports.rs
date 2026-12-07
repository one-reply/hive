//! Forwarded localhost ports for the SSH project in the sidebar.
use super::*;
use crate::state::ports::Ports;
use crate::ui::{copied::Copied, loading};
use gpui_kit::component::Disableable as _;
use std::num::NonZeroU16;

pub(super) fn open(target: String, window: &mut Window, cx: &mut App) {
    let ports = AppState::get(cx).ports.clone();
    let form = cx.new(|cx| {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Remote port, e.g. 3000"));
        let subscriptions = vec![
            cx.observe(&ports, |_, _, cx| cx.notify()),
            cx.observe(&input, |_, _, cx| cx.notify()),
        ];
        Form {
            target,
            input,
            ports,
            _subscriptions: subscriptions,
        }
    });
    window.open_dialog(cx, move |d, _, _| {
        d.title("Forwarded ports").child(form.clone())
    });
}

struct Form {
    target: String,
    input: Entity<InputState>,
    ports: Entity<Ports>,
    _subscriptions: Vec<Subscription>,
}
impl Render for Form {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let number = self
            .input
            .read(cx)
            .value()
            .trim()
            .parse::<NonZeroU16>()
            .ok();
        let hover = Hover::new("forward-port", window, cx);
        let ports = self.ports.read(cx);
        let taken = ports
            .items
            .iter()
            .any(|p| p.target == self.target && Some(p.remote) == number);
        let mut form = v_flex().gap_2().child(
            h_flex().gap_2().child(Input::new(&self.input)).child(
                Button::new("forward-port")
                    .small()
                    .cursor_pointer()
                    .label("Forward")
                    .disabled(number.is_none() || taken)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(n) = number {
                            this.ports
                                .update(cx, |p, cx| p.start(&this.target, n, n, cx));
                        }
                    }))
                    .smooth_hover(ButtonLook::Ghost, &hover, cx),
            ),
        );
        // Plain values, so the rows can build their copy confirmations.
        let rows: Vec<_> = ports
            .items
            .iter()
            .filter(|p| p.target == self.target)
            .map(|p| (p.remote, p.local(), p.error.clone()))
            .collect();
        for (n, local, error) in rows {
            let mut row = h_flex().gap_1p5().child(format!("{} →", n));
            if let Some(port) = local {
                let url = format!("http://127.0.0.1:{port}");
                let copy = url.clone();
                let copied = Copied::new(("port-copy", port as usize), window, cx);
                row = row
                    .child(div().flex_1().child(format!("localhost:{port}")))
                    .child(
                        Button::new(("port-open", port as usize))
                            .small()
                            .cursor_pointer()
                            .label("Open")
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    )
                    .child(
                        Button::new(("port-copy", port as usize))
                            .small()
                            .cursor_pointer()
                            .icon(copied.icon())
                            .label("Copy")
                            .on_click(move |_, _, cx| copied.copy(copy.clone(), cx)),
                    );
            } else if error.is_none() {
                let shown = loading::placeholder(("port-connecting", n.get() as usize), window, cx);
                row = row.child(div().opacity(shown).child("Connecting…"));
            }
            row = row.child(
                Button::new(("port-stop", n.get() as usize))
                    .small()
                    .cursor_pointer()
                    .label("Stop")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ports.update(cx, |p, cx| p.stop(&this.target, n, cx));
                    })),
            );
            form = form.child(row);
            if let Some(error) = error {
                form = form.child(div().text_sm().text_color(cx.theme().danger).child(error));
            }
        }
        form
    }
}
