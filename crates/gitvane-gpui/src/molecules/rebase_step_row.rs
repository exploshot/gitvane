use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{ClickHandler, muted_text, text_action};
use crate::copy;
use crate::element_ids::{rebase_down_id, rebase_step_id, rebase_up_id};
use crate::model::RebaseRow;
use crate::theme;

pub fn rebase_step_row(
    row: &RebaseRow,
    on_cycle: ClickHandler,
    on_up: ClickHandler,
    on_down: ClickHandler,
) -> Div {
    let note = if row.dropped {
        Some(copy::REBASE_DROPPED_NOTE)
    } else if row.folds {
        Some(copy::REBASE_FOLDS_NOTE)
    } else {
        None
    };
    div()
        .flex()
        .items_center()
        .gap_3()
        .h(gpui::px(theme::REF_ROW_HEIGHT_PX))
        .child(div().w(gpui::px(theme::REBASE_ACTION_WIDTH_PX)).child(text_action(
            rebase_step_id(row.index),
            row.label,
            true,
            move |event, window, cx| on_cycle(event, window, cx),
        )))
        .child(muted_text(SharedString::from(row.short.clone())))
        .children(note.map(muted_text))
        .child(text_action(
            rebase_up_id(row.index),
            copy::REBASE_MOVE_UP,
            row.can_up,
            move |event, window, cx| on_up(event, window, cx),
        ))
        .child(text_action(
            rebase_down_id(row.index),
            copy::REBASE_MOVE_DOWN,
            row.can_down,
            move |event, window, cx| on_down(event, window, cx),
        ))
}
