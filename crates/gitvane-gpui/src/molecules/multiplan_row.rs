use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb, transparent_black};

use crate::atoms::{
    ButtonKind, ClickHandler, TooltipExt, avatar, button, meta_text, pressable, selected_wash,
    status_dot,
};
use crate::copy;
use crate::element_ids::{MULTIPLAN_ROW_ID_SUFFIX, multiplan_row_selector};
use crate::model::MultiplanRowView;
use crate::molecules::inline_row;
use crate::theme;

pub fn multiplan_queue_row(
    row: &MultiplanRowView,
    step: Option<usize>,
    action: Option<&'static str>,
    (id, selected): (SharedString, bool),
    on_open: ClickHandler,
) -> Stateful<Div> {
    let shared = Rc::new(on_open);
    let on_row = Rc::clone(&shared);
    let row_id = SharedString::from(format!("{id}{MULTIPLAN_ROW_ID_SUFFIX}"));
    let selector = multiplan_row_selector(&row.key);
    let palette = theme::palette();
    let meta = if row.key == row.title {
        row.repository.name.clone()
    } else {
        copy::multiplan_dotted(&row.key, &row.repository.name)
    };
    let content = div()
        .debug_selector(move || selector.clone())
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_2()
        .children(step.map(|number| {
            avatar(number.to_string(), theme::MULTIPLAN_STEP_CIRCLE_PX)
                .bg(transparent_black())
                .border_1()
                .border_color(rgb(palette.control_border))
                .text_color(rgb(palette.text_muted))
        }))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(SharedString::from(row.title.clone()))
                .child(meta_text(meta)),
        )
        .children(row.pills.first().map(|pill| {
            inline_row()
                .flex_none()
                .child(status_dot(pill.tone.color()))
                .child(meta_text(pill.label.clone()))
        }));
    pressable(
        selected_wash(
            div().min_h(px(theme::MULTIPLAN_QUEUE_ROW_HEIGHT_PX)).flex().items_center().gap_2(),
            selected,
        ),
        row_id,
        true,
        move |event, window, cx| on_row(event, window, cx),
    )
    .when_some(row.repository.path.clone(), |host, path| host.hint(path))
    .child(content)
    .children(action.map(|label| {
        button(
            ButtonKind::Secondary,
            id,
            SharedString::from(label),
            true,
            move |event: &ClickEvent, window: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                shared(event, window, cx);
            },
        )
    }))
}
