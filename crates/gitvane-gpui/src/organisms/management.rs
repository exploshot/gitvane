use gpui::prelude::*;
use gpui::{Div, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, ClickHandler, SurfaceVariant, action_button, action_click, heading,
    section_title, surface, text_action,
};
use crate::copy;
use crate::element_ids::{
    DISCARD_CONFIRMATION, MANAGEMENT_BAR_SELECTOR, MANAGEMENT_CLOSE_ID, MANAGEMENT_INPUT_ID,
    MANAGEMENT_NOTICE_SELECTOR, MANAGEMENT_PANEL_SELECTOR, MANAGEMENT_SUBMIT_ID,
    management_action_id, management_row_id, management_tab_id,
};
use crate::model::{
    ManagementAction, ManagementBody, ManagementConfirmation, ManagementInput, ManagementTab,
};
use crate::molecules::{action_row, empty_state, stacked_action_row};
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

pub fn management_panel(
    tab: ManagementTab,
    body: &ManagementBody,
    input: Option<(ManagementInput, Stateful<Div>)>,
    confirmation: Option<ManagementConfirmation>,
    on_action: &ManagementHandler,
) -> Div {
    let list = management_list(tab, body, on_action);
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
        .children(input.map(|(spec, field)| management_input(spec, field, on_action)))
        .children(confirmation.map(|text| management_confirmation(text, on_action)))
        .child(list)
}

fn management_list(
    tab: ManagementTab,
    body: &ManagementBody,
    on_action: &ManagementHandler,
) -> Div {
    match body {
        ManagementBody::Loading => {
            div().child(empty_state(copy::MANAGEMENT_PLACEHOLDER, None, MANAGEMENT_NOTICE_SELECTOR))
        }
        ManagementBody::Notice(line) => {
            div().child(empty_state(line, None, MANAGEMENT_NOTICE_SELECTOR))
        }
        ManagementBody::Rows(rows) => div().flex().flex_col().gap_1().children(
            rows.iter().enumerate().map(|(index, entry)| {
                let selector = management_row_id(index);
                let action_id = |label| management_action_id(index, label);
                if matches!(tab, ManagementTab::BranchHealth) {
                    stacked_action_row(
                        selector,
                        &entry.label,
                        &entry.detail,
                        &entry.actions,
                        action_id,
                        on_action,
                    )
                } else {
                    action_row(
                        selector,
                        &entry.label,
                        &entry.detail,
                        &entry.actions,
                        action_id,
                        on_action,
                    )
                }
            }),
        ),
    }
}

fn management_input(
    spec: ManagementInput,
    field: Stateful<Div>,
    on_action: &ManagementHandler,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div().debug_selector(|| MANAGEMENT_INPUT_ID.to_owned()).flex_1().min_w_0().child(field),
        )
        .child(div().debug_selector(|| MANAGEMENT_SUBMIT_ID.to_owned()).flex_shrink_0().child(
            action_button(
                MANAGEMENT_SUBMIT_ID,
                spec.submit_label,
                true,
                action_click(on_action, spec.submit),
            ),
        ))
}

pub fn confirmation_card(
    text: ManagementConfirmation,
    on_confirm: ClickHandler,
    on_cancel: ClickHandler,
) -> Div {
    discard_confirmation(
        DISCARD_CONFIRMATION,
        text.title,
        &text.subject,
        text.warning,
        text.confirm,
        on_confirm,
        on_cancel,
    )
}

fn management_confirmation(text: ManagementConfirmation, on_action: &ManagementHandler) -> Div {
    confirmation_card(
        text,
        Box::new(action_click(on_action, ManagementAction::Confirm)),
        Box::new(action_click(on_action, ManagementAction::Cancel)),
    )
}

pub fn management_section(
    tab: ManagementTab,
    body: &ManagementBody,
    input: Option<(ManagementInput, Stateful<Div>)>,
    on_action: &ManagementHandler,
) -> Div {
    surface(SurfaceVariant::Standard)
        .p_4()
        .gap_2()
        .child(heading(tab.label()))
        .children(input.map(|(spec, field)| management_input(spec, field, on_action)))
        .child(management_list(tab, body, on_action))
}

pub fn management_sections(
    sections: impl IntoIterator<Item = Div>,
    confirmation: Option<ManagementConfirmation>,
    on_action: &ManagementHandler,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .children(confirmation.map(|text| management_confirmation(text, on_action)))
        .children(sections)
}
