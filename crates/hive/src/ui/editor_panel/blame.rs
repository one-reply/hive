//! Inline Git blame: who last changed the caret line, drawn after the end of that line, and a
//! card with the full commit when the pointer rests on it.
//!
//! gpui-component's editor has no end-of-line decorations, so a canvas painted after the editor
//! reads the line's bounds from the layout the editor has just painted. A div positioned during
//! layout would lag a frame behind scrolling.
//!
//! The label's mouse handlers are window-wide, so they act only where the canvas's own hitbox is
//! hovered: anything drawn over the editor later (the hover card, menus, notifications) keeps its
//! clicks.
use super::fade::Fade;
use super::*;
use crate::ui::workspace::ShowGitPanel;
use gpui_kit::component::{WindowExt as _, notification::Notification};
use hive_core::git::blame::{Commit, Origin};
use hive_core::git::history::{age, calendar_date};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Space between the end of the line's text and the label.
const LABEL_GAP: Pixels = px(32.);
/// Space between the branch icon and the text.
const ICON_GAP: Pixels = px(6.);
/// The icon's size relative to the editor font size.
const ICON_SCALE: f32 = 0.9;
/// How much of the theme's success hue tints the muted label: visible, yet quieter than code.
const LABEL_TINT: f32 = 0.35;
/// gpui-component's scrollbar track width (private there): the label stays out of the track so a
/// long caret line does not take the scrollbar's clicks.
const SCROLLBAR_WIDTH: Pixels = px(16.);
/// Uninterrupted dwell on the label before its card opens.
const SHOW_DELAY: Duration = Duration::from_secs(1);
/// Pointer travel time from the label into the card before the card closes.
const HIDE_DELAY: Duration = Duration::from_millis(250);
const CARD_WIDTH: Pixels = px(420.);
const CARD_MESSAGE_MAX_HEIGHT: Pixels = px(240.);
const SHORT_OID: usize = 7;
const CARD_FADE_IN: Duration = Duration::from_millis(160);
const CARD_FADE_OUT: Duration = Duration::from_millis(120);
/// How far below its place the card starts while it fades in.
const CARD_RISE: Pixels = px(4.);

/// The hover card for the label under the pointer.
#[derive(Default)]
pub(super) struct BlameCard {
    pending: Option<PendingHover>,
    shown: Option<Shown>,
    card_hovered: bool,
    /// Fading out; `shown` is dropped when the fade ends.
    closing: bool,
    /// Bumped on every fade so the card's animation restarts.
    generation: usize,
    /// The pointer's grace period after leaving, then the fade-out.
    _hide: Option<Task<()>>,
}

#[derive(Clone, PartialEq)]
struct Shown {
    commit: Commit,
    bounds: Bounds<Pixels>,
}

struct PendingHover {
    label: Shown,
    hitbox: HitboxId,
    _timer: Task<()>,
}

impl Shown {
    fn hovered_at(&self, position: Point<Pixels>, hitbox: HitboxId, window: &Window) -> bool {
        self.bounds.contains(&position) && hitbox.is_hovered(window)
    }
}

/// The label for one line's origin: who and when; the subject waits for the hover card.
fn label(origin: &Origin) -> String {
    match origin {
        Origin::Uncommitted => "You, uncommitted changes".into(),
        Origin::Commit(commit) => format!("{}, {}", commit.author, age(&commit.date)),
    }
}

fn short_oid(oid: &str) -> &str {
    oid.get(..SHORT_OID).unwrap_or(oid)
}

/// Where a label is painted: after the end of its line.
#[derive(Clone)]
pub(super) struct Placed {
    origin: Origin,
    line_end: Bounds<Pixels>,
    line: usize,
    text: gpui_kit::component::input::Rope,
}

/// The label's fade, shared between the panel and the canvas that paints it every frame.
pub(super) type LabelFade = Rc<RefCell<Fade<(usize, Origin), Placed>>>;

/// The canvas that paints the label; it must follow the editor so it paints after it.
pub(super) fn overlay(
    panel: WeakEntity<EditorPanel>,
    document: Entity<Document>,
    editor: Entity<EditorState>,
    fade: LabelFade,
) -> impl IntoElement {
    let overlay = Overlay {
        panel,
        document,
        editor,
        fade,
    };
    canvas(
        // `Normal` leaves the editor below hovered; only elements drawn later occlude it.
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, cx| overlay.paint(bounds, hitbox, window, cx),
    )
    // Without insets an absolute element keeps its in-flow spot, below the editor.
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Where a label may show and take the pointer: the canvas minus the editor's scrollbar track.
pub(super) fn label_area(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    let width = (bounds.size.width - SCROLLBAR_WIDTH).max(Pixels::ZERO);
    Bounds::new(bounds.origin, size(width, bounds.size.height))
}

/// What the canvas reads each frame to paint the caret line's label.
struct Overlay {
    panel: WeakEntity<EditorPanel>,
    document: Entity<Document>,
    editor: Entity<EditorState>,
    fade: LabelFade,
}

impl Overlay {
    fn paint(self, bounds: Bounds<Pixels>, hitbox: Hitbox, window: &mut Window, cx: &mut App) {
        let next =
            caret_line(&self.document, &self.editor, window, cx).map(|(line, origin, line_end)| {
                (
                    (line, origin.clone()),
                    Placed {
                        origin,
                        line_end,
                        line,
                        text: self.editor.read(cx).text().clone(),
                    },
                )
            });
        let area = label_area(bounds);
        let frame = self.fade.borrow_mut().advance(next, Instant::now());
        if frame.is_animating() {
            window.request_animation_frame();
        }
        if let Some((place, opacity)) = frame.leaving
            && self.editor.read(cx).text() == &place.text
            && visible_line_end(self.editor.read(cx), place.line) == Some(place.line_end)
        {
            paint_label(&place, opacity, area, window, cx);
        }
        let target = frame.current.and_then(|(_, place, opacity)| {
            let bounds = paint_label(&place, opacity, area, window, cx)?;
            let Origin::Commit(commit) = place.origin else {
                return None;
            };
            Some(Shown { commit, bounds })
        });
        let hitbox = hitbox.id;
        // A fresh paint replaces the hitbox, even when the pointer stays on the same label.
        if let Some(panel) = self.panel.upgrade()
            && panel.read(cx).blame_card.pending.is_some()
        {
            panel.update(cx, |panel, _| {
                if let Some(pending) = &mut panel.blame_card.pending {
                    if target.as_ref() == Some(&pending.label)
                        && pending
                            .label
                            .hovered_at(window.mouse_position(), hitbox, window)
                    {
                        pending.hitbox = hitbox;
                    } else {
                        panel.blame_card.pending = None;
                    }
                }
            });
        }
        let Some(shown) = target else {
            return;
        };
        // Capture runs before the editor's own handler, so the click opens the commit instead of
        // moving the caret to the end of the line.
        let (click_panel, click_label) = (self.panel.clone(), shown.clone());
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture
                || event.button != MouseButton::Left
                || !click_label.hovered_at(event.position, hitbox, window)
            {
                return;
            }
            cx.stop_propagation();
            let commit = click_label.commit.clone();
            let _ = click_panel.update(cx, |panel, cx| panel.open_blame_commit(commit, window, cx));
        });
        let exit_panel = self.panel.clone();
        window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble {
                let _ = exit_panel.update(cx, |panel, cx| panel.leave_blame(cx));
            }
        });
        let panel = self.panel;
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            let shown = shown
                .hovered_at(event.position, hitbox, window)
                .then(|| shown.clone());
            let _ = panel.update(cx, |panel, cx| {
                panel.point_at_blame(shown, hitbox, window, cx)
            });
        });
    }
}

/// Paint the icon and text of one label, clipped to the editor; returns its bounds.
fn paint_label(
    place: &Placed,
    opacity: f32,
    clip: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Bounds<Pixels>> {
    let text = SharedString::from(label(&place.origin));
    let theme = cx.theme();
    let color = theme
        .muted_foreground
        .blend(theme.success.opacity(LABEL_TINT))
        .opacity(opacity);
    let run = TextRun {
        len: text.len(),
        font: font(theme.mono_font_family.clone()),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let font_size = theme.mono_font_size;
    let shaped = window
        .text_system()
        .shape_line(text, font_size, &[run], None);
    let line_end = place.line_end;
    let line_height = line_end.size.height;
    let icon_size = font_size * ICON_SCALE;
    let icon = Bounds::new(
        point(
            line_end.right() + LABEL_GAP,
            line_end.top() + (line_height - icon_size) / 2.,
        ),
        size(icon_size, icon_size),
    );
    let position = point(icon.right() + ICON_GAP, line_end.top());
    let label_bounds = Bounds::from_corners(
        point(icon.left(), line_end.top()),
        point(position.x + shaped.width, line_end.bottom()),
    );
    if !fits_label(label_bounds, clip) {
        return None;
    }
    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
        let painted = window
            .paint_svg(
                icon,
                Lucide::GitBranch.path(),
                None,
                TransformationMatrix::unit(),
                color,
                cx,
            )
            .and_then(|_| shaped.paint(position, line_height, TextAlign::Left, None, window, cx));
        if let Err(error) = painted {
            tracing::warn!(%error, "blame label paint failed");
        }
    });
    Some(label_bounds)
}

fn fits_label(label: Bounds<Pixels>, area: Bounds<Pixels>) -> bool {
    label.left() >= area.left()
        && label.right() <= area.right()
        && label.top() >= area.top()
        && label.bottom() <= area.bottom()
}

pub(super) fn visible_line_end(editor: &EditorState, line: usize) -> Option<Bounds<Pixels>> {
    let rows = editor
        .display_map()
        .buffer_line_to_display_row_range(line)?;
    let text_bounds = editor.text_bounds()?;
    let top = row_top(
        text_bounds,
        editor.scroll_offset().y,
        editor.line_height()?,
        rows.end - 1,
    )?;
    let end = editor.text().line_end_offset(line);
    let bounds = editor.range_to_bounds(&(end..end))?;
    // Upstream saturates offsets before the viewport to its first laid-out row.
    ((bounds.top() - top).abs() < px(1.)).then_some(bounds)
}

/// Where display `row` is painted, when all of it is inside the viewport. `text` is the laid-out
/// text, which the editor has already moved by `scroll` (negative once scrolled down), so a
/// row's position needs no second offset; only the viewport edges do.
fn row_top(
    text: Bounds<Pixels>,
    scroll: Pixels,
    line_height: Pixels,
    row: usize,
) -> Option<Pixels> {
    let top = text.top() + line_height * row as f32;
    let viewport_top = text.top() - scroll;
    (top >= viewport_top && top + line_height <= viewport_top + text.size.height).then_some(top)
}

/// The caret line, its origin and the bounds of its end, when the label should show.
fn caret_line(
    document: &Entity<Document>,
    editor: &Entity<EditorState>,
    window: &Window,
    cx: &App,
) -> Option<(usize, Origin, Bounds<Pixels>)> {
    let document = document.read(cx);
    let editor = editor.read(cx);
    if !document.shows_blame(cx)
        || !editor.focus_handle(cx).is_focused(window)
        || !editor.selected_range().is_empty()
    {
        return None;
    }
    let line = editor.cursor_position().line as usize;
    if document
        .packages
        .rows()
        .iter()
        .any(|row| row.dependency().line == line)
    {
        return None;
    }
    let origin = document.blame().line(line)?.clone();
    Some((line, origin, visible_line_end(editor, line)?))
}

impl EditorPanel {
    /// The pointer is on a label (`Some`) or elsewhere; leaving lets it reach the card first.
    fn point_at_blame(
        &mut self,
        shown: Option<Shown>,
        hitbox: HitboxId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(shown) = shown else {
            self.leave_blame(cx);
            return;
        };
        let card = &mut self.blame_card;
        if card.shown.as_ref() == Some(&shown) {
            card.pending = None;
            card._hide = None;
            if std::mem::take(&mut card.closing) {
                card.generation += 1;
                cx.notify();
            }
            return;
        }
        if card
            .pending
            .as_ref()
            .is_some_and(|pending| pending.label == shown)
        {
            return;
        }
        self.close_blame_card(cx);
        let task = cx.spawn_in(window, async |this, cx| {
            cx.background_executor().timer(SHOW_DELAY).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let card = &mut this.blame_card;
                let Some(pending) = card.pending.take() else {
                    return;
                };
                let shown = pending.label;
                // Another view can cover the cached editor without repainting its canvas.
                if !shown.hovered_at(window.mouse_position(), pending.hitbox, window) {
                    return;
                }
                let oid = shown.commit.oid.clone();
                card._hide = None;
                card.closing = false;
                card.generation += 1;
                card.shown = Some(shown);
                this.document
                    .update(cx, |document, cx| document.load_commit_message(&oid, cx));
                cx.notify();
            });
        });
        self.blame_card.pending = Some(PendingHover {
            label: shown,
            hitbox,
            _timer: task,
        });
    }

    fn leave_blame(&mut self, cx: &mut Context<Self>) {
        let card = &mut self.blame_card;
        card.pending = None;
        if card.shown.is_none() || card.closing || card.card_hovered || card._hide.is_some() {
            return;
        }
        card._hide = Some(cx.spawn(async |this, cx| {
            cx.background_executor().timer(HIDE_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                this.blame_card._hide = None;
                if !this.blame_card.card_hovered {
                    this.close_blame_card(cx);
                }
            });
        }));
    }

    /// Show the commit in Git → History, like a click on it in the commit list.
    fn open_blame_commit(&mut self, commit: Commit, window: &mut Window, cx: &mut Context<Self>) {
        self.close_blame_card(cx);
        let git = AppState::get(cx).git.clone();
        // History lists the repository Git shows; a file of another worktree would open a
        // commit that list cannot load.
        if git.read(cx).target.as_ref() != Some(&self.document.read(cx).target) {
            window.push_notification(
                Notification::info("Select this file's worktree to open its commits."),
                cx,
            );
            return;
        }
        git.update(cx, |git, cx| git.select_commit(commit.into(), cx));
        window.dispatch_action(Box::new(ShowGitPanel), cx);
    }

    /// Fade the card out; also when the caret moves, since the card describes a line the label
    /// no longer shows.
    pub(super) fn close_blame_card(&mut self, cx: &mut Context<Self>) {
        let card = &mut self.blame_card;
        card.pending = None;
        card.card_hovered = false;
        if card.shown.is_none() || card.closing {
            return;
        }
        card.closing = true;
        card.generation += 1;
        card._hide = Some(cx.spawn(async |this, cx| {
            cx.background_executor().timer(CARD_FADE_OUT).await;
            let _ = this.update(cx, |this, cx| {
                let card = &mut this.blame_card;
                card._hide = None;
                card.closing = false;
                card.shown = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn render_blame_card(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Shown { commit, bounds } = self.blame_card.shown.clone()?;
        let closing = self.blame_card.closing;
        let fade = if closing { CARD_FADE_OUT } else { CARD_FADE_IN };
        let message = self
            .document
            .read(cx)
            .blame()
            .message(&commit.oid)
            .cloned()
            .unwrap_or_else(|| commit.summary.clone().into());
        let copy_hover = Hover::new("blame-copy-sha", window, cx);
        let open_hover = Hover::new("blame-open-commit", window, cx);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let oid = commit.oid.clone();
        let open = commit.clone();
        let card = v_flex()
            .id("blame-card")
            .occlude()
            .w(CARD_WIDTH)
            .p_3()
            .gap_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.tokens.popover)
            .text_color(theme.popover_foreground)
            .text_sm()
            .shadow_md()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                let card = &mut this.blame_card;
                card.card_hovered = *hovered;
                if *hovered {
                    card.pending = None;
                    card._hide = None;
                    // Caught while fading out: bring it back.
                    if std::mem::take(&mut card.closing) {
                        card.generation += 1;
                        cx.notify();
                    }
                } else {
                    this.leave_blame(cx);
                }
            }))
            .child(
                h_flex()
                    .gap_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(commit.author),
                    )
                    .when(!commit.email.is_empty(), |row| {
                        row.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(muted)
                                .child(format!("<{}>", commit.email)),
                        )
                    }),
            )
            .child(
                div()
                    .id("blame-message")
                    .max_h(CARD_MESSAGE_MAX_HEIGHT)
                    .overflow_y_scroll()
                    .child(message),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .pt_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .text_color(muted)
                    .child(div().flex_1().child(calendar_date(&commit.date)))
                    .child(
                        Button::new("blame-open-commit")
                            .small()
                            .cursor_pointer()
                            .icon(Lucide::GitCommitHorizontal)
                            .label(short_oid(&commit.oid).to_owned())
                            .tooltip("Open commit in History")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_blame_commit(open.clone(), window, cx)
                            }))
                            .smooth_hover(ButtonLook::Ghost, &open_hover, cx),
                    )
                    .child(
                        Button::new("blame-copy-sha")
                            .small()
                            .cursor_pointer()
                            .icon(Lucide::Copy)
                            .accessibility_label("Copy commit SHA")
                            .tooltip("Copy commit SHA")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(oid.clone()))
                            })
                            .smooth_hover(ButtonLook::Ghost, &copy_hover, cx),
                    ),
            );
        Some(
            deferred(
                anchored()
                    .position(bounds.bottom_left())
                    .snap_to_window_with_margin(px(8.))
                    .child(card.with_animation(
                        ("blame-card", self.blame_card.generation),
                        Animation::new(fade).with_easing(ease_out_quint()),
                        move |card, t| {
                            let shown = if closing { 1. - t } else { t };
                            card.opacity(shown).mt(CARD_RISE * (1. - shown))
                        },
                    )),
            )
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod hover_tests;

#[cfg(test)]
mod tests {
    use super::{SCROLLBAR_WIDTH, fits_label, label, label_area, row_top, short_oid};
    use gpui_kit::{Bounds, point, px, size};
    use hive_core::git::blame::{Commit, Origin};

    #[test]
    fn a_scrolled_row_is_found_where_the_editor_paints_it() {
        let (line, viewport) = (px(20.), size(px(300.), px(200.)));
        // Unscrolled: the text starts at the viewport top.
        let text = Bounds::new(point(px(10.), px(50.)), viewport);
        assert_eq!(row_top(text, px(0.), line, 0), Some(px(50.)));
        assert_eq!(row_top(text, px(0.), line, 9), Some(px(230.)));
        assert_eq!(row_top(text, px(0.), line, 10), None);
        // Scrolled down five rows: the editor reports the text 100px higher, and row 7 is
        // painted at `text.top() + 7 rows`, the third row of the viewport.
        let scroll = px(-100.);
        let text = Bounds::new(point(px(10.), px(50.) + scroll), viewport);
        assert_eq!(row_top(text, scroll, line, 7), Some(px(90.)));
        assert_eq!(row_top(text, scroll, line, 5), Some(px(50.)));
        assert_eq!(row_top(text, scroll, line, 4), None);
        assert_eq!(row_top(text, scroll, line, 14), Some(px(230.)));
        assert_eq!(row_top(text, scroll, line, 15), None);
    }

    #[test]
    fn labels_stay_out_of_the_scrollbar_track() {
        let editor = Bounds::new(point(px(10.), px(20.)), size(px(300.), px(200.)));
        let area = label_area(editor);
        assert_eq!(area.origin, editor.origin);
        assert_eq!(area.size, size(px(300.) - SCROLLBAR_WIDTH, px(200.)));
        assert!(!area.contains(&point(px(305.), px(100.))));
        let narrow = Bounds::new(point(px(0.), px(0.)), size(px(8.), px(10.)));
        assert_eq!(label_area(narrow).size.width, px(0.));
    }

    #[test]
    fn labels_are_hidden_instead_of_clipped_into_the_viewport() {
        let area = Bounds::new(point(px(20.), px(40.)), size(px(100.), px(60.)));
        let label = |x, y, width| Bounds::new(point(px(x), px(y)), size(px(width), px(20.)));
        assert!(fits_label(label(30., 50., 80.), area));
        assert!(!fits_label(label(30., 50., 100.), area));
        assert!(!fits_label(label(10., 50., 80.), area));
        assert!(!fits_label(label(30., 30., 80.), area));
        assert!(!fits_label(label(30., 90., 80.), area));
    }

    #[test]
    fn labels_name_author_and_age_only() {
        let commit = Commit {
            oid: "b4eb94f00ec0aaa2554e0307c2d8f85833458738".into(),
            author: "Ada Lovelace".into(),
            // Unparseable, so the age is the date itself and the test is clock-independent.
            date: "yesterday".into(),
            summary: "Add numbers".into(),
            ..Commit::default()
        };
        assert_eq!(label(&Origin::Commit(commit)), "Ada Lovelace, yesterday");
        assert_eq!(label(&Origin::Uncommitted), "You, uncommitted changes");
    }

    #[test]
    fn short_oid_tolerates_short_input() {
        assert_eq!(short_oid("b4eb94f00ec0aaa"), "b4eb94f");
        assert_eq!(short_oid("abc"), "abc");
    }
}
