use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px, rgb};

use crate::atoms::{caps_title, muted_text, section_title};
use crate::theme;

fn group_card(
    border: u32,
    title: Div,
    description: Option<SharedString>,
    action: Option<AnyElement>,
    rows: impl IntoIterator<Item = AnyElement>,
) -> Div {
    let palette = theme::palette();
    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .py_3()
        .child(div().flex().flex_col().min_w_0().child(title).children(description.map(muted_text)))
        .children(action);
    div()
        .flex()
        .flex_col()
        .px(px(theme::SETTINGS_GROUP_PADDING_X_PX))
        .rounded_md()
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(palette.panel_background))
        .child(header)
        .children(
            rows.into_iter()
                .map(|row| div().border_t_1().border_color(rgb(palette.border)).child(row)),
        )
}

pub fn settings_rows(rows: impl IntoIterator<Item = AnyElement>) -> Div {
    let border = theme::palette().border;
    div().flex().flex_col().children(
        rows.into_iter().map(|row| div().border_t_1().border_color(rgb(border)).child(row)),
    )
}

pub fn settings_group(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    action: Option<AnyElement>,
    rows: impl IntoIterator<Item = AnyElement>,
) -> Div {
    let title: SharedString = title.into();
    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .h(px(theme::ROW_H_PX))
        .child(caps_title(&title))
        .children(action);
    div()
        .flex()
        .flex_col()
        .child(header)
        .children(description.map(muted_text))
        .child(settings_rows(rows))
}

pub fn danger_group(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    rows: impl IntoIterator<Item = AnyElement>,
) -> Div {
    let danger = theme::palette().danger;
    group_card(danger, section_title(title).text_color(rgb(danger)), description, None, rows)
}

pub fn settings_groups(groups: impl IntoIterator<Item = AnyElement>) -> Div {
    div().flex().flex_col().gap(px(theme::SETTINGS_GROUP_GAP_PX)).children(groups)
}
