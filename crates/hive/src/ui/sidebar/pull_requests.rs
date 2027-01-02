use super::*;
use crate::state::pull_requests::{Feedback, Status, can_connect};
use crate::ui::entrance::entering;
use gpui_kit::component::Disableable as _;
use hive_core::git::pull_request::{Provider, PullRequest};
use hive_core::projects::Target;
pub(super) const HEIGHT: Pixels = px(24.);
/// gpui-component's disabled button text: the muted color at this strength.
const DISABLED_TEXT_OPACITY: f32 = 0.5;

/// The request number's prefix, its link's tooltip and the text shown without a request.
struct RequestLabels {
    prefix: &'static str,
    tooltip: &'static str,
    empty: &'static str,
}

fn request_labels(provider: Provider) -> RequestLabels {
    let (prefix, tooltip, empty) = match provider {
        Provider::GitHub => ("#", "Open pull request", "No pull request"),
        Provider::GitLab => ("!", "Open merge request", "No merge request"),
    };
    RequestLabels {
        prefix,
        tooltip,
        empty,
    }
}

/// Only an actual request gets a second line. Selection changes the controls,
/// never the height of this card or the position of the next project.
pub(super) fn branch(
    project: &Project,
    worktree: &Worktree,
    selected: bool,
    color: Hsla,
    window: &mut Window,
    cx: &mut App,
) -> (AnyElement, Option<Div>) {
    if worktree.branch().is_none() {
        // Detached heads are never polled.
        return (branch_icon(color), None);
    }
    let host = &project.host;
    let requests = AppState::get(cx).pull_requests.read(cx);
    let status = requests.status(host, &worktree.path, &worktree.head);
    let reading = requests.is_reading_feedback(host, &worktree.path);
    let detail = match status {
        Some(Status::Ready(snapshot)) => {
            BranchDetail::ready(snapshot.provider(), snapshot.request().cloned())
        }
        Some(failure @ Status::Unavailable { message, .. }) => BranchDetail::Unavailable {
            message: message.clone(),
            connect: can_connect(host, failure).is_some(),
        },
        None => BranchDetail::Info("Loading PR/MR…"),
    };
    let target = Target {
        host: host.clone(),
        project: project.path.clone(),
        path: worktree.path.clone(),
    };
    let (icon, row) = detail.render(selected, color, &target, reading, window, cx);
    let shown = entering(row_slot(host, &worktree.path), row.is_some(), window, cx);
    (icon, row.map(|row| row.opacity(shown)))
}

/// The same path on two hosts is two worktrees.
fn row_slot(host: &Host, path: &Path) -> SharedString {
    format!("pr-row:{host:?}:{}", path.display()).into()
}

fn branch_icon(color: Hsla) -> AnyElement {
    Icon::new(Lucide::GitBranch)
        .size(BRANCH_ICON)
        .text_color(color)
        .into_any_element()
}

enum BranchDetail {
    Request(Provider, PullRequest),
    Info(&'static str),
    Unavailable { message: String, connect: bool },
}

impl BranchDetail {
    fn ready(provider: Provider, request: Option<PullRequest>) -> Self {
        match request {
            Some(request) => Self::Request(provider, request),
            None => Self::Info(request_labels(provider).empty),
        }
    }

    fn render(
        &self,
        selected: bool,
        color: Hsla,
        target: &Target,
        reading: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> (AnyElement, Option<Div>) {
        let (host, path) = (&target.host, target.path.as_path());
        let branch = branch_icon(color);
        let warning = || Icon::new(Lucide::CircleAlert).text_color(cx.theme().warning);
        let (icon, hint): (_, SharedString) = match self {
            Self::Request(provider, pr) => {
                let row = request_row(
                    pr,
                    &request_labels(*provider),
                    host,
                    path,
                    selected,
                    window,
                    cx,
                );
                let row = row.when(selected && pr.is_open(), |row| {
                    row.children(feedback_menu(pr, target, reading))
                });
                return (branch, Some(row));
            }
            _ if !selected => return (branch, None),
            Self::Info(message) => (branch, (*message).into()),
            Self::Unavailable {
                message,
                connect: false,
            } => (
                warning().size(BRANCH_ICON).into_any_element(),
                format!("PR/MR unavailable\n{message}").into(),
            ),
            Self::Unavailable {
                message,
                connect: true,
            } => {
                let button = Button::new("pr-unavailable")
                    .cursor_pointer()
                    .xsmall()
                    .icon(warning())
                    .accessibility_label("PR/MR unavailable. Open Git settings")
                    .tooltip(format!(
                        "{message}\nOpen Git settings to connect your account."
                    ))
                    .on_click(|_, _, cx| {
                        cx.stop_propagation();
                        crate::ui::settings::open_git(cx);
                    });
                let hover = request_hover(host, path, window, cx);
                return (
                    button
                        .smooth_hover(ButtonLook::Ghost, &hover, cx)
                        .flex_none()
                        .into_any_element(),
                    None,
                );
            }
        };
        let icon = div()
            .id("branch-status")
            .aria_label(hint.clone())
            .child(icon)
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(hint.clone()).build(window, cx)
            })
            .into_any_element();
        (icon, None)
    }
}

fn row(cx: &App) -> Div {
    h_flex()
        .h(HEIGHT)
        .gap_1()
        .items_center()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
}

fn hover_slot(kind: &str, host: &hive_core::host::Host, worktree: &Path) -> SharedString {
    format!("{kind}:{host:?}:{}", worktree.display()).into()
}

fn request_hover(
    host: &hive_core::host::Host,
    worktree: &Path,
    window: &mut Window,
    cx: &mut App,
) -> Hover {
    Hover::new(hover_slot("pr", host, worktree), window, cx)
}

/// A request's number and checks. On the selected card they open the request and its
/// failing CI run; on another card they are text, so a click on them selects the card as a
/// click anywhere else on it does. A button there would take the click for itself, and a
/// disabled one would swallow it.
fn request_row(
    pr: &PullRequest,
    labels: &RequestLabels,
    host: &hive_core::host::Host,
    worktree: &Path,
    selected: bool,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let label = format!(
        "{}{} · {}",
        labels.prefix,
        pr.number,
        pr.state.to_lowercase()
    );
    let url = pr.web_url().map(str::to_owned);
    let check_url = pr.failed_check_url().map(str::to_owned);
    if !selected {
        let nothing_to_open = cx.theme().muted_foreground.opacity(DISABLED_TEXT_OPACITY);
        return row(cx)
            .child(passive_label(label).debug_selector(|| "pr-request".into()))
            .child(
                passive_label(pr.checks())
                    // Dimmed like the disabled button it becomes on the selected card, so
                    // selection does not swap which of the two labels stands out.
                    .when(check_url.is_none(), |label| {
                        label.text_color(nothing_to_open)
                    })
                    .debug_selector(|| "pr-checks".into()),
            );
    }
    let hover = request_hover(host, worktree, window, cx);
    let check_hover = Hover::new(hover_slot("ci", host, worktree), window, cx);
    row(cx)
        .child(
            Button::new("open-pr")
                .cursor_pointer()
                .xsmall()
                .label(label)
                .tooltip(labels.tooltip)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    if let Some(url) = &url {
                        cx.open_url(url);
                    }
                })
                .smooth_hover(ButtonLook::Ghost, &hover, cx)
                .flex_none()
                .debug_selector(|| "pr-request".into()),
        )
        .child(
            Button::new("open-check")
                .cursor_pointer()
                .xsmall()
                .label(pr.checks())
                .tooltip("Open failing CI run")
                .disabled(check_url.is_none())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    if let Some(url) = &check_url {
                        cx.open_url(url);
                    }
                })
                .smooth_hover(ButtonLook::Ghost, &check_hover, cx)
                // In a narrow sidebar this text gives way, not the button after it.
                .overflow_hidden()
                .debug_selector(|| "pr-checks".into()),
        )
}

/// What an agent can take over from an open request. The text is read on demand and shown for
/// editing; nothing reaches an agent from here.
fn feedback_menu(pr: &PullRequest, target: &Target, reading: bool) -> Option<impl IntoElement> {
    let url = pr.web_url()?.to_owned();
    let (target, failing) = (target.clone(), pr.has_failed_checks());
    let menu = Button::new("pr-feedback")
        .cursor_pointer()
        .ghost()
        .xsmall()
        .icon(Lucide::Bot)
        .loading(reading)
        .accessibility_label("Hand to an agent")
        .tooltip("Hand to an agent")
        .dropdown_menu(move |menu, _, _| {
            let item = |label: &'static str, icon, kind| {
                let (target, url) = (target.clone(), url.clone());
                PopupMenuItem::new(label)
                    .icon(icon)
                    .on_click(move |_, _, cx| {
                        let requests = AppState::get(cx).pull_requests.clone();
                        let (target, url) = (target.clone(), url.clone());
                        requests.update(cx, |requests, cx| {
                            requests.read_feedback(target, url, kind, cx)
                        });
                    })
            };
            menu.item(
                item(
                    "Fix Failing Checks…",
                    Lucide::Wrench,
                    Feedback::FailingChecks,
                )
                .disabled(!failing),
            )
            .item(item(
                "Address Review Comments…",
                Lucide::MessageSquareText,
                Feedback::ReviewComments,
            ))
        });
    Some(
        div()
            .flex_none()
            .debug_selector(|| "pr-feedback".into())
            .child(menu),
    )
}

/// Text in the box of an extra-small button, so it stays in place when the card is
/// selected and the text becomes a button.
fn passive_label(text: impl Into<SharedString>) -> Div {
    div().h_5().px_1().flex().items_center().child(text.into())
}

#[cfg(test)]
mod tests {
    use super::{BranchDetail, Provider, PullRequest, hover_slot, request_labels, row_slot};
    use gpui_kit as gpui;
    use gpui_kit::prelude::*;
    use gpui_kit::{Context, Modifiers, Render, TestAppContext, Window, div, px};
    use hive_core::{host::Host, projects::Target};
    use std::path::Path;

    #[test]
    fn the_same_path_on_two_hosts_has_its_own_row_and_hover_slots() {
        let path = Path::new("/srv/app");
        let ssh = |target: &str| Host::Ssh {
            target: target.into(),
        };
        let (first, second) = (ssh("first"), ssh("second"));
        assert_ne!(row_slot(&first, path), row_slot(&second, path));
        assert_eq!(row_slot(&first, path), row_slot(&first, path));
        for kind in ["pr", "ci"] {
            assert_ne!(
                hover_slot(kind, &first, path),
                hover_slot(kind, &second, path)
            );
            assert_eq!(
                hover_slot(kind, &first, path),
                hover_slot(kind, &first, path)
            );
        }
    }

    const REQUEST_URL: &str = "https://github.com/one-reply/hive/pull/121";
    const CHECK_URL: &str = "https://github.com/one-reply/hive/actions/runs/7";

    #[test]
    fn github_and_gitlab_have_distinct_request_labels() {
        for (provider, expected) in [
            (
                Provider::GitHub,
                ("#", "Open pull request", "No pull request"),
            ),
            (
                Provider::GitLab,
                ("!", "Open merge request", "No merge request"),
            ),
        ] {
            let labels = request_labels(provider);
            assert_eq!((labels.prefix, labels.tooltip, labels.empty), expected);
        }
    }

    /// A worktree card that, like the sidebar's, selects itself on a click.
    struct Card {
        detail: BranchDetail,
        width: gpui::Pixels,
        selected: bool,
        selections: usize,
    }

    impl Render for Card {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let (icon, row) = self.detail.render(
                self.selected,
                gpui::white(),
                &Target {
                    host: Host::Local,
                    project: "/project".into(),
                    path: "/project".into(),
                },
                false,
                window,
                cx,
            );
            let card = gpui::component::v_flex()
                .id("card")
                .w(self.width)
                .debug_selector(|| "worktree".into())
                .child(
                    gpui::component::h_flex().h(super::CARD_HEIGHT).child(
                        gpui::component::h_flex()
                            .size(super::BRANCH_ICON)
                            .flex_none()
                            .justify_center()
                            .debug_selector(|| "branch-icon".into())
                            .child(icon),
                    ),
                )
                .children(row)
                .on_click(cx.listener(|card, _, _, cx| {
                    card.selections += 1;
                    card.selected = true;
                    cx.notify();
                }));
            div().child(card)
        }
    }

    #[gpui::test]
    fn only_a_real_request_takes_a_second_line_on_selection(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (card, cx) = cx.add_window_view(|_, _| Card {
            width: px(300.),
            detail: BranchDetail::Info("Loading PR/MR…"),
            selected: false,
            selections: 0,
        });
        for detail in [
            BranchDetail::Info("Loading PR/MR…"),
            BranchDetail::ready(Provider::GitHub, None),
            BranchDetail::ready(Provider::GitLab, None),
            BranchDetail::Unavailable {
                message: "no remote".into(),
                connect: false,
            },
            BranchDetail::Unavailable {
                message: "sign in".into(),
                connect: true,
            },
        ] {
            card.update(cx, |card, cx| {
                card.detail = detail;
                card.selected = false;
                cx.notify();
            });
            cx.update(|window, cx| {
                window.activate_window();
                window.draw(cx).clear(cx);
            });
            let before = cx.debug_bounds("worktree").unwrap();
            assert_eq!(before.size.height, super::CARD_HEIGHT);
            let icon = cx.debug_bounds("branch-icon").unwrap();
            cx.simulate_click(icon.center(), Modifiers::default());
            cx.run_until_parked();
            cx.read(|cx| assert!(card.read(cx).selected));
            assert_eq!(before, cx.debug_bounds("worktree").unwrap());
            assert_eq!(icon, cx.debug_bounds("branch-icon").unwrap());
        }
    }

    #[gpui::test]
    fn only_an_open_request_on_the_selected_card_is_handed_to_an_agent(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let request = |state: &str| {
            let request = serde_json::json!({"number": 121, "url": REQUEST_URL, "state": state});
            serde_json::from_value::<PullRequest>(request).unwrap()
        };
        let (card, cx) = cx.add_window_view(|_, _| Card {
            width: px(300.),
            detail: BranchDetail::Info("Loading PR/MR…"),
            selected: false,
            selections: 0,
        });
        for (state, selected, offered) in [
            ("OPEN", true, true),
            ("opened", true, true),
            ("OPEN", false, false),
            ("MERGED", true, false),
            ("CLOSED", true, false),
        ] {
            card.update(cx, |card, cx| {
                card.detail = BranchDetail::ready(Provider::GitHub, Some(request(state)));
                card.selected = selected;
                cx.notify();
            });
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let shown = cx.debug_bounds("pr-feedback").is_some();
            assert_eq!(shown, offered, "{state}, selected: {selected}");
        }
    }

    #[gpui::test]
    fn a_narrow_card_still_shows_the_whole_agent_button(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let request = serde_json::json!({
            "number": 15249,
            "url": REQUEST_URL,
            "state": "OPEN",
            "statusCheckRollup": [{"status": "IN_PROGRESS"}],
        });
        let request = serde_json::from_value::<PullRequest>(request).unwrap();
        let (_, cx) = cx.add_window_view(|_, _| Card {
            // What the narrowest sidebar leaves for the row.
            width: px(130.),
            detail: BranchDetail::ready(Provider::GitHub, Some(request)),
            selected: true,
            selections: 0,
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let [card, number, checks, button] = ["worktree", "pr-request", "pr-checks", "pr-feedback"]
            .map(|name| cx.debug_bounds(name).unwrap());
        assert!(button.right() <= card.right(), "{button:?} in {card:?}");
        assert!(number.right() <= checks.left() && checks.right() <= button.left());
    }

    #[gpui::test]
    fn request_links_open_only_once_their_card_is_selected(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let request: PullRequest = serde_json::from_value(serde_json::json!({
            "number": 121,
            "url": REQUEST_URL,
            "state": "MERGED",
            "statusCheckRollup": [{ "conclusion": "FAILURE", "detailsUrl": CHECK_URL }],
        }))
        .unwrap();
        let (card, cx) = cx.add_window_view(|_, _| Card {
            width: px(300.),
            detail: BranchDetail::ready(Provider::GitHub, Some(request)),
            selected: false,
            selections: 0,
        });
        for (selector, url) in [("pr-request", REQUEST_URL), ("pr-checks", CHECK_URL)] {
            card.update(cx, |card, cx| {
                card.selected = false;
                card.selections = 0;
                cx.notify();
            });
            // The first click only selects the card; the second opens the link.
            for (selections, opened) in [(1, cx.opened_url()), (1, Some(url.to_owned()))] {
                cx.update(|window, cx| {
                    window.activate_window();
                    window.draw(cx).clear(cx);
                });
                assert_eq!(
                    cx.debug_bounds("worktree").unwrap().size.height,
                    super::CARD_HEIGHT + super::HEIGHT
                );
                let bounds = cx.debug_bounds(selector).unwrap();
                cx.simulate_click(bounds.center(), Modifiers::default());
                cx.run_until_parked();
                cx.read(|cx| {
                    assert_eq!(card.read(cx).selections, selections, "{selector}");
                    assert!(card.read(cx).selected, "{selector}");
                });
                assert_eq!(cx.opened_url(), opened, "{selector}");
            }
        }
    }
}
