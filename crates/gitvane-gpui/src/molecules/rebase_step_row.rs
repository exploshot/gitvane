use gpui::prelude::*;
use gpui::{App, Context, Div, IntoElement, Render, SharedString, Stateful, Window, div};

use crate::atoms::{
    ClickHandler, compact_button, muted_text, section_title, text_action, text_input,
};
use crate::copy;
use crate::element_ids::{
    rebase_down_id, rebase_message_id, rebase_row_id, rebase_step_id, rebase_up_id,
};
use crate::model::{RebaseDrag, RebaseRow};
use crate::theme;

pub type DropHandler = Box<dyn Fn(&RebaseDrag, &mut Window, &mut App)>;

pub struct RebaseStepHandlers {
    pub on_cycle: ClickHandler,
    pub on_up: ClickHandler,
    pub on_down: ClickHandler,
    pub on_edit: ClickHandler,
    pub on_select: ClickHandler,
    pub on_drop: DropHandler,
}

struct RebaseDragPreview {
    label: SharedString,
}

impl Render for RebaseDragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        muted_text(self.label.clone())
    }
}

pub fn rebase_step_row(row: &RebaseRow, handlers: RebaseStepHandlers) -> Stateful<Div> {
    let RebaseStepHandlers { on_cycle, on_up, on_down, on_edit, on_select, on_drop } = handlers;
    let note = if row.dropped {
        Some(copy::REBASE_DROPPED_NOTE)
    } else if row.folds {
        Some(copy::REBASE_FOLDS_NOTE)
    } else {
        None
    };
    let label = SharedString::from(row.short.clone());
    let preview = SharedString::from(row.preview.clone());
    div()
        .id(rebase_row_id(row.index))
        .flex()
        .flex_col()
        .when(row.selected, |element| element.bg(theme::palette().accent_bg.rgba()))
        .on_click(move |event, window, cx| on_select(event, window, cx))
        .on_drag(RebaseDrag { index: row.index }, move |_, _, _, cx| {
            cx.new(|_| RebaseDragPreview { label: preview.clone() })
        })
        .on_drop::<RebaseDrag>(on_drop)
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .h(gpui::px(theme::REBASE_STEP_ROW_HEIGHT_PX))
                .child(div().w(gpui::px(theme::REBASE_ACTION_WIDTH_PX)).flex_shrink_0().child(
                    compact_button(
                        rebase_step_id(row.index),
                        row.label,
                        true,
                        move |event, window, cx| {
                            cx.stop_propagation();
                            on_cycle(event, window, cx)
                        },
                    ),
                ))
                .child(muted_text(label))
                .children(row.subject.clone().map(|subject| {
                    div().flex_1().min_w_0().truncate().child(section_title(subject))
                }))
                .children(row.author.clone().map(|author| muted_text(SharedString::from(author))))
                .children(row.when.clone().map(|when| muted_text(SharedString::from(when))))
                .children(note.map(muted_text))
                .child(text_action(
                    rebase_up_id(row.index),
                    copy::REBASE_MOVE_UP,
                    row.can_up,
                    move |event, window, cx| {
                        cx.stop_propagation();
                        on_up(event, window, cx)
                    },
                ))
                .child(text_action(
                    rebase_down_id(row.index),
                    copy::REBASE_MOVE_DOWN,
                    row.can_down,
                    move |event, window, cx| {
                        cx.stop_propagation();
                        on_down(event, window, cx)
                    },
                )),
        )
        .children(row.message.as_deref().map(|message| {
            text_input(
                rebase_message_id(row.index),
                message,
                copy::REBASE_MESSAGE_PLACEHOLDER,
                row.editing,
                theme::REBASE_MESSAGE_MIN_HEIGHT_PX,
            )
            .cursor_text()
            .on_click(move |event, window, cx| {
                cx.stop_propagation();
                on_edit(event, window, cx)
            })
        }))
}
