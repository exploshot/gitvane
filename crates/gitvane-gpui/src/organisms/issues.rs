use gpui::prelude::*;
use gpui::{Div, Stateful, div, px, rgb};

use crate::atoms::{ActionHandler, action_button, action_click, section_title, text_action};
use crate::copy;
use crate::element_ids::{
    ISSUES_BUTTON_ID, ISSUES_CLOSE_ID, ISSUES_LIST_ID, ISSUES_MORE_ID, ISSUES_NOTICE_SELECTOR,
    ISSUES_PANEL_SELECTOR, ISSUES_REFRESH_ID, ISSUES_SORT_ID, ISSUES_STATE_ID, issue_action_id,
    issue_row_id,
};
use crate::model::{IssueRow, IssueSort, IssueStateFilter, IssuesAction, IssuesBody};
use crate::molecules::{action_row, empty_state};
use crate::theme;

pub type IssuesHandler = ActionHandler<IssuesAction>;

pub fn issues_toolbar(active: bool, enabled: bool, on_action: &IssuesHandler) -> Div {
    let label = if active {
        copy::marked(copy::MARK_DONE, copy::ISSUES_TITLE)
    } else {
        copy::ISSUES_TITLE.to_owned()
    };
    div().child(action_button(
        ISSUES_BUTTON_ID,
        label,
        enabled,
        action_click(on_action, IssuesAction::Open),
    ))
}

fn issue_rows(rows: &[IssueRow], on_action: &IssuesHandler) -> Div {
    div().child(
        div()
            .id(ISSUES_LIST_ID)
            .flex()
            .flex_col()
            .gap_1()
            .max_h(px(theme::MANAGEMENT_LIST_MAX_HEIGHT_PX))
            .overflow_y_scroll()
            .children(rows.iter().enumerate().map(|(index, entry)| {
                action_row(
                    issue_row_id(index),
                    &entry.label,
                    &entry.detail,
                    &entry.actions,
                    |label| issue_action_id(index, label),
                    on_action,
                )
            })),
    )
}

pub fn issues_panel(
    body: &IssuesBody,
    state: IssueStateFilter,
    sort: IssueSort,
    input: Stateful<Div>,
    more: bool,
    on_action: &IssuesHandler,
) -> Div {
    let list = match body {
        IssuesBody::Loading => {
            div().child(empty_state(copy::ISSUES_LOADING, None, ISSUES_NOTICE_SELECTOR))
        }
        IssuesBody::Notice(line) => div().child(empty_state(line, None, ISSUES_NOTICE_SELECTOR)),
        IssuesBody::Rows(rows) => issue_rows(rows, on_action),
        IssuesBody::Unlinked(rows) => div()
            .child(empty_state(copy::ISSUES_LINK_HINT, None, ISSUES_NOTICE_SELECTOR))
            .child(issue_rows(rows, on_action)),
    };
    div()
        .debug_selector(|| ISSUES_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(copy::ISSUES_TITLE))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(text_action(
                            ISSUES_STATE_ID,
                            state.label(),
                            true,
                            action_click(on_action, IssuesAction::CycleState),
                        ))
                        .child(text_action(
                            ISSUES_SORT_ID,
                            sort.label(),
                            true,
                            action_click(on_action, IssuesAction::CycleSort),
                        ))
                        .child(text_action(
                            ISSUES_REFRESH_ID,
                            copy::ISSUES_REFRESH,
                            true,
                            action_click(on_action, IssuesAction::Refresh),
                        ))
                        .child(text_action(
                            ISSUES_CLOSE_ID,
                            copy::MANAGE_CLOSE,
                            true,
                            action_click(on_action, IssuesAction::Close),
                        )),
                ),
        )
        .child(input)
        .child(list)
        .children(more.then(|| {
            text_action(
                ISSUES_MORE_ID,
                copy::ISSUES_LOAD_MORE,
                true,
                action_click(on_action, IssuesAction::LoadMore),
            )
        }))
}
