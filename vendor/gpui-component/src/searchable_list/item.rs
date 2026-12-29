use gpui::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement, ParentElement, RenderOnce,
    StatefulInteractiveElement as _, StyleRefinement, Styled, Window, prelude::FluentBuilder,
};

use crate::{
    ActiveTheme, Disableable, Icon, IconName, Selectable, Sizable, Size, StyleSized, StyledExt,
    h_flex,
};

/// A single row element used inside searchable-list dropdowns (Select, ComboBox, MultiComboBox).
///
/// - `selected` — controls the cursor-highlight background (the `List` overwrites this field via
///   `Selectable::selected` to match the keyboard cursor position).
/// - `checked` — controls the visibility of the trailing check icon; set by the adapter based on
///   the current selection state and NOT overwritten by the `List`.
#[derive(IntoElement)]
pub struct SearchableListItemElement {
    id: ElementId,
    size: Size,
    style: StyleRefinement,
    /// Cursor/highlight background (overridden by `List` to the keyboard cursor row).
    selected: bool,
    /// Whether the trailing check icon is shown.
    checked: bool,
    disabled: bool,
    children: Vec<AnyElement>,
    /// The icon drawn at the trailing edge when `checked` is `true`.
    check_icon: Option<Icon>,
}

impl SearchableListItemElement {
    pub fn new(ix: usize) -> Self {
        Self {
            id: ("searchable-list-item", ix).into(),
            size: Size::default(),
            style: StyleRefinement::default(),
            selected: false,
            checked: false,
            disabled: false,
            children: Vec::new(),
            check_icon: Some(Icon::new(IconName::Check)),
        }
    }

    /// Set whether the trailing check icon is visible.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// Override the default check icon.
    pub fn check_icon(mut self, icon: impl Into<Icon>) -> Self {
        self.check_icon = Some(icon.into());
        self
    }
}

impl ParentElement for SearchableListItemElement {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl Disableable for SearchableListItemElement {
    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Selectable for SearchableListItemElement {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.selected
    }
}

impl Sizable for SearchableListItemElement {
    fn with_size(mut self, size: impl Into<Size>) -> Self {
        self.size = size.into();
        self
    }
}

impl Styled for SearchableListItemElement {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for SearchableListItemElement {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let hovered = (!self.disabled)
            .then(|| window.use_keyed_state((self.id.clone(), "hover"), cx, |_, _| false));
        let hover_t = if let Some(state) = &hovered {
            gpui_base::motion::transition(
                (self.id.clone(), "hover-t"),
                if !self.selected && *state.read(cx) {
                    1.0_f32
                } else {
                    0.
                },
                crate::hover_transition(),
                window,
                cx,
            )
        } else {
            0.
        };
        let hover_bg = crate::mix_hsla(
            cx.theme().transparent,
            cx.theme().accent.opacity(0.7),
            hover_t,
        );
        h_flex()
            .id(self.id)
            .relative()
            .gap_x_1()
            .py_1()
            .px_2()
            .rounded(cx.theme().radius)
            .text_base()
            .text_color(cx.theme().foreground)
            .items_center()
            .justify_between()
            .input_text_size(self.size)
            .list_size(self.size)
            .refine_style(&self.style)
            .when_some(hovered, |this, hovered| {
                this.on_hover(move |is_hovered, _, cx| {
                    hovered.update(cx, |current, cx| {
                        if *current != *is_hovered {
                            *current = *is_hovered;
                            cx.notify();
                        }
                    });
                })
            })
            .when(!self.disabled && !self.selected && hover_t > 0., |this| {
                this.bg(hover_bg)
            })
            .when(!self.disabled, |this| {
                this.when(!self.selected, |this| this.hover(|this| this.bg(hover_bg)))
            })
            .when(self.selected && !self.disabled, |this| {
                this.bg(cx.theme().tokens.accent)
                    .child(crate::list::selection_marker(cx))
            })
            .when(self.disabled, |this| {
                this.cursor_not_allowed()
                    .text_color(cx.theme().muted_foreground)
            })
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap_x_1()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .items_center()
                            .children(self.children),
                    )
                    .when_some(self.check_icon, |this, icon| {
                        this.child(
                            icon.xsmall()
                                .flex_shrink_0()
                                .text_color(cx.theme().foreground)
                                .when(!self.checked, |this| this.invisible()),
                        )
                    }),
            )
    }
}
