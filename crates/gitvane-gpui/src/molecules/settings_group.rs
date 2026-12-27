use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px, rgb};

use crate::atoms::{caps_title, muted_text, section_title};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

fn group_card(
    border: u32,
    title: Div,
    description: Option<SharedString>,
    action: Option<AnyElement>,
    rows: impl IntoIterator<Item = AnyElement>,
) -> Div {
    let palette = theme::palette();
    let header = layout::inline(layout::LOOSE)
        .justify_between()
        .py_3()
        .child(v_flex().min_w_0().child(title).children(description.map(muted_text)))
        .children(action);
    v_flex()
        .px(px(theme::SPACE_16_PX))
        .radius_md()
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
    v_flex().children(
        rows.into_iter().map(|row| div().border_t_1().border_color(rgb(border)).child(row)),
    )
}

pub fn settings_group(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    action: Option<AnyElement>,
    rows: impl IntoIterator<Item = AnyElement>,
) -> Div {
    explained_group(title, None, description, action, rows)
}

pub fn explained_group(
    title: impl Into<SharedString>,
    about: Option<AnyElement>,
    description: Option<SharedString>,
    action: Option<AnyElement>,
    rows: impl IntoIterator<Item = AnyElement>,
) -> Div {
    let title: SharedString = title.into();
    let header = layout::inline(layout::LOOSE)
        .justify_between()
        .h(px(theme::sized(theme::ROW_H_PX)))
        .child(layout::inline(layout::COMPACT).child(caps_title(&title)).children(about))
        .children(action);
    v_flex().child(header).children(description.map(muted_text)).child(settings_rows(rows))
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
    layout::column(px(theme::SPACE_16_PX)).children(groups)
}
