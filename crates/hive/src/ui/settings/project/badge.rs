//! The badge before a project's name: an initial or a portrait, an icon, or an emoji.

use super::*;
use crate::ui::hover::SmoothHoverBg as _;
use crate::ui::settings::section::stacked;
use crate::ui::settings::segmented::segmented;
use gpui_kit::component::{Icon, Selectable as _};
use hive_core::identity::{Portrait, ProjectIcon};

pub(super) const ICON_TILE: Pixels = px(32.);
pub(super) const ICON_SIZE: Pixels = px(18.);
const ICONS_PER_ROW: usize = 10;
const AVATAR_TILE: Pixels = px(32.);
const TILE_HOVER_OPACITY: f32 = 0.06;
const TILE_CHOSEN_OPACITY: f32 = 0.12;

const BADGE: Item = Item::new("Badge", "Shown before the name in the sidebar.");

/// The badge picker's tabs, in order.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BadgeTab {
    Avatar,
    Icon,
    Emoji,
}

impl BadgeTab {
    const ALL: [BadgeTab; 3] = [BadgeTab::Avatar, BadgeTab::Icon, BadgeTab::Emoji];

    fn label(self) -> &'static str {
        match self {
            BadgeTab::Avatar => "Avatar",
            BadgeTab::Icon => "Icon",
            BadgeTab::Emoji => "Emoji",
        }
    }
}

impl From<&Badge> for BadgeTab {
    fn from(badge: &Badge) -> Self {
        match badge {
            Badge::Avatar | Badge::Portrait(_) => BadgeTab::Avatar,
            Badge::Icon(_) => BadgeTab::Icon,
            Badge::Emoji(_) => BadgeTab::Emoji,
        }
    }
}

impl ProjectPage {
    pub(super) fn render_badge_picker(
        &self,
        snapshot: &Snapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let page = cx.entity().downgrade();
        let tabs = segmented(
            "badge-tabs",
            BadgeTab::ALL.map(|tab| (tab, tab.label())),
            self.tab,
            move |tab, _, cx| {
                // The page is gone only when the window swapped it out; nothing to show then.
                let _ = page.update(cx, |page, cx| {
                    page.tab = tab;
                    cx.notify();
                });
            },
            window,
            cx,
        );
        let body = match self.tab {
            BadgeTab::Avatar => self.render_avatar(snapshot, window, cx),
            BadgeTab::Icon => self.render_icons(snapshot, window, cx),
            BadgeTab::Emoji => self.render_emojis(snapshot, window, cx),
        };
        let label = h_flex()
            .flex_wrap()
            .justify_between()
            .items_center()
            .gap_4()
            .child(BADGE.label(cx))
            .child(tabs);
        stacked(label, body)
    }

    fn render_avatar(
        &self,
        snapshot: &Snapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let color = project_badge::color(&snapshot.identity, snapshot.ix);
        let presets = [
            ("Initial", None),
            ("Fox", Some(Portrait::Fox)),
            ("Owl", Some(Portrait::Owl)),
            ("Frog", Some(Portrait::Frog)),
            ("Cat", Some(Portrait::Cat)),
            ("Panda", Some(Portrait::Panda)),
            ("Robot", Some(Portrait::Robot)),
            ("Bear", Some(Portrait::Bear)),
            ("Penguin", Some(Portrait::Penguin)),
            ("Rabbit", Some(Portrait::Rabbit)),
            ("Octopus", Some(Portrait::Octopus)),
        ];
        let mut row = h_flex().flex_wrap().gap_1();
        for (name, preset) in presets {
            let badge = preset.map_or(Badge::Avatar, Badge::Portrait);
            let chosen = snapshot.identity.badge() == &badge;
            let size = AVATAR_TILE * 0.7;
            let content = match preset {
                Some(portrait) => project_badge::portrait(portrait, size).into_any_element(),
                None => project_badge::avatar(&snapshot.name, color, size).into_any_element(),
            };
            let hover = Hover::new(name, window, cx);
            row = row.child(
                badge_button(name, name, AVATAR_TILE, chosen)
                    .child(content)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_identity(cx, |identity| identity.set_badge(badge.clone()));
                    }))
                    .smooth_hover(badge_look(chosen), &hover, cx),
            );
        }
        row
    }

    fn render_icons(
        &self,
        snapshot: &Snapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let rows = ProjectIcon::ALL
            .chunks(ICONS_PER_ROW)
            .enumerate()
            .map(|(row, icons)| {
                h_flex()
                    .gap_2()
                    .children(icons.iter().enumerate().map(|(col, &icon)| {
                        let chosen = *snapshot.identity.badge() == Badge::Icon(icon);
                        tile(
                            ("project-icon", row * ICONS_PER_ROW + col),
                            chosen,
                            window,
                            cx,
                        )
                        .child(Icon::new(project_badge::lucide(icon)).size(ICON_SIZE))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.update_identity(cx, |identity| {
                                identity.set_badge(Badge::Icon(icon))
                            });
                        }))
                    }))
            });
        v_flex().gap_2().children(rows)
    }
}

/// A square picker cell, highlighted when `chosen`.
pub(super) fn badge_button(
    id: &'static str,
    name: &'static str,
    size: Pixels,
    chosen: bool,
) -> Button {
    Button::new(id)
        .size(size)
        .px_0()
        .cursor_pointer()
        .accessibility_label(name)
        .selected(chosen)
        .toggled(chosen)
}

pub(super) fn badge_look(chosen: bool) -> ButtonLook {
    if chosen {
        ButtonLook::Outline
    } else {
        ButtonLook::Ghost
    }
}

fn tile(
    id: impl Into<ElementId>,
    chosen: bool,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let hover = Hover::new(id.clone(), window, cx);
    let fg = cx.theme().foreground;
    let idle = fg.opacity(if chosen { TILE_CHOSEN_OPACITY } else { 0. });
    div()
        .id(id)
        .size(ICON_TILE)
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .hover_bg(&hover, idle, fg.opacity(TILE_HOVER_OPACITY))
}
