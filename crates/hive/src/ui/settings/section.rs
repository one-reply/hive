//! The layout every settings page is built from: a page header, then titled groups whose
//! rows sit on a card, divided by hairlines.

use gpui_kit::component::switch::Switch;
use gpui_kit::component::theme::Theme;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

const CARD_RADIUS: Pixels = px(12.);
const DIVIDER_OPACITY: f32 = 0.55;
/// Below this width a row's control moves under its title instead of squeezing it.
const ROW_TITLE_MIN_WIDTH: Rems = rems(12.);

/// What a setting is called and what it does, as its row shows them, and other words the
/// settings search finds it by.
#[derive(Clone, Copy)]
pub(super) struct Item {
    pub(super) title: &'static str,
    pub(super) description: &'static str,
    pub(super) keywords: &'static [&'static str],
}

impl Item {
    pub(super) const fn new(title: &'static str, description: &'static str) -> Self {
        Self {
            title,
            description,
            keywords: &[],
        }
    }

    /// Words a person may search for that the title and description do not use.
    pub(super) const fn keywords(mut self, keywords: &'static [&'static str]) -> Self {
        self.keywords = keywords;
        self
    }

    /// The setting's name with its description under it.
    pub(super) fn label(&self, cx: &App) -> Div {
        label(self.title, self.description, cx)
    }
}

/// The same caption also appears on palette swatches under their hover tint.
pub(super) fn caption_color(theme: &Theme) -> Hsla {
    crate::ui::theme::readable(theme.muted_foreground, theme.group_box.blend(theme.button))
}

/// A name with a muted line under it; an empty description leaves the line out.
pub(super) fn label(
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    cx: &App,
) -> Div {
    let description: SharedString = description.into();
    v_flex()
        .gap_0p5()
        .min_w_0()
        .child(div().text_sm().child(title.into()))
        .when(!description.is_empty(), |label| {
            label.child(
                div()
                    .text_xs()
                    .text_color(caption_color(cx.theme()))
                    .child(description),
            )
        })
}

/// The switch of an on/off setting, named after it for assistive technology.
pub(super) fn switch(item: &Item, checked: bool, set: impl Fn(bool, &mut App) + 'static) -> Switch {
    Switch::new(item.title)
        .accessibility_label(item.title)
        .checked(checked)
        .on_click(move |checked, _, cx| set(*checked, cx))
}

/// One setting: its label on the left, its control on the right. Flex wrapping keeps the
/// control usable at the window's minimum width and at large UI font sizes.
pub(super) fn row(label: Div, control: impl IntoElement) -> Div {
    h_flex()
        .flex_wrap()
        .justify_between()
        .items_center()
        .gap_x_6()
        .gap_y_2()
        .px_4()
        .py_2p5()
        .child(label.flex_1().min_w(ROW_TITLE_MIN_WIDTH))
        .child(div().flex_none().max_w_full().child(control))
}

/// A setting whose content needs the card's whole width, under its label.
pub(super) fn stacked(label: Div, content: impl IntoElement) -> Div {
    v_flex().gap_1p5().px_4().py_2().child(label).child(content)
}

/// The title and description at the top of a page, with the page's own actions beside them.
pub(super) fn page_header(
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    actions: Option<AnyElement>,
    cx: &App,
) -> Div {
    h_flex()
        .justify_between()
        .items_start()
        .gap_4()
        .child(
            v_flex()
                .gap_1()
                .min_w_0()
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::MEDIUM)
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(caption_color(cx.theme()))
                        .child(description.into()),
                ),
        )
        .children(actions.map(|actions| div().flex_none().child(actions)))
}

/// A titled group of rows on one card, with an optional note under the card.
#[derive(IntoElement, Default)]
pub(super) struct Section {
    title: Option<SharedString>,
    description: Option<SharedString>,
    actions: Vec<AnyElement>,
    rows: Vec<AnyElement>,
    footer: Option<SharedString>,
}

impl Section {
    /// A card without a title, for a page that has a single group.
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn titled(title: impl Into<SharedString>) -> Self {
        Self {
            title: Some(title.into()),
            ..Self::default()
        }
    }

    pub(super) fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// A control beside the title, such as a reset.
    pub(super) fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    pub(super) fn row(mut self, row: impl IntoElement) -> Self {
        self.rows.push(row.into_any_element());
        self
    }

    pub(super) fn rows<E: IntoElement>(mut self, rows: impl IntoIterator<Item = E>) -> Self {
        self.rows
            .extend(rows.into_iter().map(IntoElement::into_any_element));
        self
    }

    pub(super) fn footer(mut self, footer: impl Into<SharedString>) -> Self {
        self.footer = Some(footer.into());
        self
    }
}

impl RenderOnce for Section {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, divider) = (caption_color(theme), theme.border.opacity(DIVIDER_OPACITY));
        let has_header = self.title.is_some() || !self.actions.is_empty();
        let header = has_header.then(|| {
            h_flex()
                .justify_between()
                .items_end()
                .gap_4()
                .px_1()
                .child(
                    v_flex()
                        .gap_0p5()
                        .min_w_0()
                        .when_some(self.title, |title, text| {
                            title.child(div().text_sm().font_weight(FontWeight::MEDIUM).child(text))
                        })
                        .when_some(self.description, |title, text| {
                            title.child(div().text_xs().text_color(muted).child(text))
                        }),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .gap_2()
                        .items_center()
                        .children(self.actions),
                )
        });
        let card = v_flex()
            .w_full()
            .rounded(CARD_RADIUS)
            .bg(theme.group_box)
            .children(self.rows.into_iter().enumerate().map(|(ix, row)| {
                div()
                    .when(ix > 0, |row| row.border_t_1().border_color(divider))
                    .child(row)
            }));
        v_flex()
            .gap_2()
            .children(header)
            .child(card)
            .when_some(self.footer, |section, footer| {
                section.child(div().px_1().text_xs().text_color(muted).child(footer))
            })
    }
}

#[cfg(test)]
mod tests {
    use crate::ui::theme::catalog::{contrast, resolved};

    #[test]
    fn cards_stand_out_from_the_page_in_every_palette() {
        for (name, theme) in resolved() {
            assert!(
                contrast(theme.group_box, theme.background) >= 1.05,
                "{name}: card fill"
            );
            let divider = theme
                .group_box
                .blend(theme.border.opacity(super::DIVIDER_OPACITY));
            assert!(
                contrast(divider, theme.group_box) >= 1.05,
                "{name}: row divider"
            );
        }
    }

    #[test]
    fn captions_are_readable_on_the_page_card_and_hovered_swatch() {
        for (name, theme) in resolved() {
            let ink = super::caption_color(&theme);
            for background in [
                theme.background,
                theme.group_box,
                theme.group_box.blend(theme.button),
            ] {
                assert!(contrast(background, background.blend(ink)) >= 4.5, "{name}");
            }
        }
    }
}
