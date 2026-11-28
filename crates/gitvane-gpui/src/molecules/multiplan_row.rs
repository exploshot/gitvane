use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{ButtonKind, ClickHandler, badge, badge_scaled, button, meta_text, pressable};
use crate::element_ids::{MULTIPLAN_ROW_ID_SUFFIX, multiplan_row_selector};
use crate::model::{MultiplanRepositoryLabel, MultiplanRowView};
use crate::theme;

pub(crate) fn multiplan_meta_text(text: impl Into<SharedString>, scale: f32) -> Div {
    div()
        .text_size(px(theme::TYPE_META_PX * scale))
        .text_color(rgb(theme::palette().text_muted))
        .child(text.into())
}

pub fn multiplan_repository_label(label: &MultiplanRepositoryLabel, scale: f32) -> Div {
    div()
        .flex()
        .min_w_0()
        .items_baseline()
        .gap(px(theme::MULTIPLAN_ROW_INLINE_GAP_PX * scale))
        .child(
            div()
                .text_size(px(theme::TYPE_ROW_SECONDARY_PX * scale))
                .text_color(rgb(theme::palette().text_secondary))
                .min_w_0()
                .truncate()
                .child(SharedString::from(label.name.clone())),
        )
        .children(label.path.clone().map(|path| {
            multiplan_meta_text(path, scale)
                .font_family(theme::MONO_FONT_FAMILY)
                .min_w_0()
                .truncate()
        }))
}

pub fn multiplan_row(row: &MultiplanRowView, scale: f32) -> Div {
    let selector = multiplan_row_selector(&row.key);
    let meta = |text: &String| multiplan_meta_text(text.clone(), scale);
    div()
        .debug_selector(move || selector.clone())
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(theme::MULTIPLAN_ROW_GAP_PX * scale))
        .py(px(theme::MULTIPLAN_ROW_GAP_PX * scale))
        .text_size(px(theme::TYPE_ROW_PRIMARY_PX * scale))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(theme::MULTIPLAN_ROW_INLINE_GAP_PX * scale))
                .children((row.key != row.title).then(|| meta(&row.key).min_w_0().truncate()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(row.title.clone())),
                ),
        )
        .child(
            div()
                .flex()
                .gap(px(theme::MULTIPLAN_ROW_INLINE_GAP_PX * scale))
                .child(multiplan_repository_label(&row.repository, scale).flex_1())
                .child(meta(&row.group).flex_none()),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(theme::MULTIPLAN_ROW_INLINE_GAP_PX * scale))
                .children(
                    row.pills.iter().map(|pill| badge_scaled(pill.label.clone(), pill.tone, scale)),
                ),
        )
}

pub fn multiplan_queue_row(
    row: &MultiplanRowView,
    action: (&'static str, ButtonKind),
    id: SharedString,
    on_open: ClickHandler,
) -> Stateful<Div> {
    let (label, kind) = action;
    let on_open = Rc::new(on_open);
    let on_row = Rc::clone(&on_open);
    let row_id = SharedString::from(format!("{id}{MULTIPLAN_ROW_ID_SUFFIX}"));
    let selector = multiplan_row_selector(&row.key);
    let content = div()
        .debug_selector(move || selector.clone())
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_2()
        .children((row.key != row.title).then(|| meta_text(row.key.clone())))
        .child(div().flex_1().min_w_0().child(SharedString::from(row.title.clone())))
        .child(multiplan_repository_label(&row.repository, 1.0).flex_none())
        .children(row.pills.first().map(|pill| badge(pill.label.clone(), pill.tone)));
    pressable(
        div().h(px(theme::MULTIPLAN_QUEUE_ROW_HEIGHT_PX)).flex().items_center().gap_2(),
        row_id,
        true,
        move |event, window, cx| on_row(event, window, cx),
    )
    .child(content)
    .child(button(
        kind,
        id,
        SharedString::from(label),
        true,
        move |event: &ClickEvent, window: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            on_open(event, window, cx);
        },
    ))
}
