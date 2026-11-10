use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, action_button, action_click, muted_text, section_title, text_action,
};
use crate::copy;
use crate::element_ids::{
    DISCARD_CONFIRMATION, MANAGEMENT_BAR_SELECTOR, MANAGEMENT_CLOSE_ID, MANAGEMENT_LIST_ID,
    MANAGEMENT_NOTICE_SELECTOR, MANAGEMENT_PANEL_SELECTOR, MANAGEMENT_SUBMIT_ID,
    management_action_id, management_row_id, management_tab_id,
};
use crate::model::{
    ManagementAction, ManagementBody, ManagementConfirmation, ManagementInput, ManagementRow,
    ManagementTab,
};
use crate::molecules::{empty_state, name_column};
use crate::organisms::discard_confirmation;
use crate::theme;

pub type ManagementHandler = ActionHandler<ManagementAction>;

pub fn management_toolbar(
    active: Option<ManagementTab>,
    enabled: bool,
    on_action: &ManagementHandler,
) -> Div {
    div()
        .debug_selector(|| MANAGEMENT_BAR_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_1()
        .children(ManagementTab::ALL.map(|tab| {
            let label = if active == Some(tab) {
                copy::marked(copy::MARK_DONE, tab.label())
            } else {
                tab.label().to_owned()
            };
            div().debug_selector(|| management_tab_id(tab.slug()).to_string()).child(action_button(
                management_tab_id(tab.slug()),
                label,
                enabled,
                action_click(on_action, ManagementAction::Open(tab)),
            ))
        }))
}

fn row(index: usize, row: &ManagementRow, on_action: &ManagementHandler) -> Div {
    div()
        .debug_selector(move || management_row_id(index))
        .flex()
        .items_center()
        .gap_3()
        .text_sm()
        .child(name_column().truncate().child(SharedString::from(row.label.clone())))
        .child(div().flex_1().min_w_0().truncate().child(muted_text(row.detail.clone())))
        .children(row.actions.iter().map(|(action, label)| {
            text_action(
                management_action_id(index, label),
                *label,
                true,
                action_click(on_action, *action),
            )
        }))
}

pub fn management_panel(
    tab: ManagementTab,
    body: &ManagementBody,
    input: Option<(ManagementInput, Stateful<Div>)>,
    confirmation: Option<ManagementConfirmation>,
    on_action: &ManagementHandler,
) -> Div {
    let list = match body {
        ManagementBody::Loading => {
            div().child(empty_state(copy::MANAGEMENT_LOADING, None, MANAGEMENT_NOTICE_SELECTOR))
        }
        ManagementBody::Notice(line) => {
            div().child(empty_state(line, None, MANAGEMENT_NOTICE_SELECTOR))
        }
        ManagementBody::Rows(rows) => div().child(
            div()
                .id(MANAGEMENT_LIST_ID)
                .flex()
                .flex_col()
                .gap_1()
                .max_h(px(theme::MANAGEMENT_LIST_MAX_HEIGHT_PX))
                .overflow_y_scroll()
                .children(
                    rows.iter().enumerate().map(|(index, entry)| row(index, entry, on_action)),
                ),
        ),
    };
    div()
        .debug_selector(|| MANAGEMENT_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div().flex().items_center().justify_between().child(section_title(tab.label())).child(
                text_action(
                    MANAGEMENT_CLOSE_ID,
                    copy::MANAGE_CLOSE,
                    true,
                    action_click(on_action, ManagementAction::Close),
                ),
            ),
        )
        .children(input.map(|(spec, field)| {
            div().flex().items_center().gap_2().child(div().flex_1().child(field)).child(
                action_button(
                    MANAGEMENT_SUBMIT_ID,
                    spec.submit_label,
                    true,
                    action_click(on_action, spec.submit),
                ),
            )
        }))
        .children(confirmation.map(|text| {
            discard_confirmation(
                DISCARD_CONFIRMATION,
                text.title,
                &text.subject,
                text.warning,
                text.confirm,
                Box::new(action_click(on_action, ManagementAction::Confirm)),
                Box::new(action_click(on_action, ManagementAction::Cancel)),
            )
        }))
        .child(list)
}
