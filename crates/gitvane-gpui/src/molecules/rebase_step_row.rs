use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, IntoElement, Render, SharedString, Stateful, Window, div, px,
};
use shared_types::RebaseAction;

use crate::atoms::{
    ActionHandler, BadgeTone, ClickHandler, IconButtonKind, IconName, MouseDownHandler, badge,
    edit_action, icon_button, muted_text, press, press_if, secondary_button, text_input,
};
use crate::copy;
use crate::element_ids::{
    rebase_action_item_id, rebase_down_id, rebase_message_id, rebase_row_id, rebase_step_id,
    rebase_up_id,
};
use crate::model::{
    GraphColumn, GraphColumns, REBASE_ACTIONS, RebaseDrag, RebasePreviewRow, RebaseRow,
    action_label,
};
use crate::molecules::{
    DropdownAlign, author_text, dropdown_host, graph_cell, menu_row, open_on_arrows, sha_text,
    subject_text, when_text,
};
use crate::theme;
use gpui_base::v_flex;

pub type DropHandler<T = RebaseDrag> = Box<dyn Fn(&T, &mut Window, &mut App)>;

pub struct RebaseStepHandlers {
    pub on_menu: ClickHandler,
    pub on_dismiss: MouseDownHandler,
    pub on_pick: ActionHandler<RebaseAction>,
    pub on_up: ClickHandler,
    pub on_down: ClickHandler,
    pub on_edit: ActionHandler<String>,
    pub on_select: ClickHandler,
    pub on_drop: DropHandler,
}

pub struct DragPreview {
    pub label: SharedString,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        muted_text(self.label.clone())
    }
}

fn action_menu(index: usize, on_pick: &ActionHandler<RebaseAction>) -> AnyElement {
    v_flex()
        .p(px(theme::MENU_PADDING_PX))
        .children(REBASE_ACTIONS.into_iter().map(|action| {
            let pick = Rc::clone(on_pick);
            let id = rebase_action_item_id(index, action);
            div()
                .debug_selector({
                    let id = id.clone();
                    move || id.to_string()
                })
                .child(menu_row(
                    id,
                    action_label(action),
                    false,
                    press(move |_, _, cx| {
                        cx.stop_propagation();
                        pick(action, cx)
                    }),
                ))
        }))
        .into_any_element()
}

pub fn rebase_step_row(row: &RebaseRow, handlers: RebaseStepHandlers) -> Stateful<Div> {
    let RebaseStepHandlers {
        on_menu,
        on_dismiss,
        on_pick,
        on_up,
        on_down,
        on_edit,
        on_select,
        on_drop,
    } = handlers;
    let columns = GraphColumns::default();
    let on_menu = Rc::new(on_menu);
    let opener = Rc::clone(&on_menu);
    let trigger =
        secondary_button(rebase_step_id(row.index), row.label, move |event, window, cx| {
            cx.stop_propagation();
            on_menu(event, window, cx)
        });
    let trigger =
        open_on_arrows(trigger, row.menu_open, move |event, window, cx| opener(event, window, cx));
    let menu = row.menu_open.then(|| action_menu(row.index, &on_pick));
    let note = if row.dropped {
        Some(copy::REBASE_DROPPED_NOTE)
    } else if row.folds {
        Some(copy::REBASE_FOLDS_NOTE)
    } else {
        None
    };
    let preview = SharedString::from(row.preview.clone());
    div()
        .id(rebase_row_id(row.index))
        .flex()
        .flex_col()
        .when(row.selected, |element| element.bg(theme::palette().accent_bg.rgba()))
        .on_click(move |event, window, cx| on_select(event, window, cx))
        .on_drag(RebaseDrag { index: row.index }, move |_, _, _, cx| {
            cx.new(|_| DragPreview { label: preview.clone() })
        })
        .on_drop::<RebaseDrag>(on_drop)
        .child(
            layout::inline(layout::LOOSE)
                .h(gpui::px(theme::sized(theme::ROW_H_PX)))
                .child(div().w(px(theme::REBASE_ACTION_WIDTH_PX)).flex_shrink_0().child(
                    dropdown_host(
                        rebase_step_id(row.index),
                        trigger,
                        menu,
                        theme::REBASE_ACTION_WIDTH_PX,
                        DropdownAlign::Start,
                        move |event, window, cx| on_dismiss(event, window, cx),
                    ),
                ))
                .child(sha_text(
                    graph_cell(&columns, GraphColumn::Sha, true),
                    row.short.clone(),
                    row.selected,
                ))
                .children(row.subject.clone().map(|subject| {
                    subject_text(
                        graph_cell(&columns, GraphColumn::Message, true),
                        subject,
                        row.selected,
                    )
                }))
                .children(row.author.clone().map(|author| {
                    author_text(graph_cell(&columns, GraphColumn::Author, true), author)
                }))
                .children(row.when.clone().map(|when| {
                    when_text(
                        graph_cell(&columns, GraphColumn::When, true)
                            .w(px(theme::REBASE_WHEN_WIDTH_PX)),
                        when,
                    )
                }))
                .children(note.map(muted_text))
                .child(icon_button(
                    rebase_up_id(row.index),
                    IconName::ChevronUp,
                    copy::REBASE_MOVE_UP.as_str(),
                    IconButtonKind::Compact,
                    press_if(row.can_up, move |event, window, cx| {
                        cx.stop_propagation();
                        on_up(event, window, cx)
                    }),
                ))
                .child(icon_button(
                    rebase_down_id(row.index),
                    IconName::ChevronDown,
                    copy::REBASE_MOVE_DOWN.as_str(),
                    IconButtonKind::Compact,
                    press_if(row.can_down, move |event, window, cx| {
                        cx.stop_propagation();
                        on_down(event, window, cx)
                    }),
                )),
        )
        .children(row.message.as_deref().map(|message| {
            text_input(
                rebase_message_id(row.index),
                message,
                copy::REBASE_MESSAGE_PLACEHOLDER.as_str(),
                edit_action(&on_edit, |text| text),
            )
            .multiline(theme::REBASE_MESSAGE_MIN_HEIGHT_PX)
        }))
}

pub fn rebase_preview_row(row: &RebasePreviewRow) -> Div {
    let columns = GraphColumns::default();
    layout::inline(layout::LOOSE)
        .child(
            div()
                .w(px(theme::REBASE_ACTION_WIDTH_PX))
                .flex_shrink_0()
                .child(badge(row.label, BadgeTone::Neutral)),
        )
        .child(sha_text(graph_cell(&columns, GraphColumn::Sha, true), row.short.clone(), false))
        .child(subject_text(
            graph_cell(&columns, GraphColumn::Message, true),
            SharedString::from(row.message.clone()),
            false,
        ))
}
