mod banner;
mod centre;
mod common;
mod rail;
mod sections;
mod side;
mod table;

use gpui::prelude::*;
use gpui::{Div, Stateful, div, px, rgb};

use self::centre::centre_column;
use self::common::loading_body;
use self::rail::stack_rail;
use self::side::side_body;
use crate::atoms::{
    ActionHandler, ButtonKind, action_click, button, muted_text, section_title, split_gutter,
    text_action,
};
use crate::copy;
use crate::element_ids::{
    STACK_CONFIRMATION, STACK_FORM_CANCEL_ID, STACK_FORM_SELECTOR, STACK_FORM_SUBMIT_ID,
    STACK_INITIAL_SELECT_ID, STACK_PANEL_SELECTOR, STACK_REFRESH_ID, STACK_RENAME_ID,
    STACK_TRUNK_SELECT_ID, STACK_UNAVAILABLE_SELECTOR,
};
use crate::model::{
    ManagementConfirmation, SplitLayout, StackAction, StackBody, StackField, StackFormKind,
    StackSelect,
};
use crate::molecules::{SelectState, empty_state, select_row};
use crate::organisms::{IntentAction, discard_confirmation, inspector_panel};
use crate::theme;

pub type StackHandler = ActionHandler<StackAction>;

pub struct StackFormView {
    pub kind: StackFormKind,
    pub subject: Option<String>,
    pub inputs: Vec<Stateful<Div>>,
    pub selects: Vec<StackSelect>,
}

pub struct StackSide<'a> {
    pub layout: &'a SplitLayout,
    pub on_intent: IntentAction,
    pub handle: Option<Stateful<Div>>,
}

fn stack_select(select: StackSelect, on_action: &StackHandler) -> Div {
    let field = select.field;
    let (selector, label) = match field {
        StackField::Trunk => (STACK_TRUNK_SELECT_ID, copy::STACK_TRUNK_LABEL),
        StackField::Initial | StackField::Name => {
            (STACK_INITIAL_SELECT_ID, copy::STACK_INITIAL_LABEL)
        }
    };
    let enabled = !select.choices.is_empty();
    select_row(
        selector,
        label,
        select.value,
        SelectState { open: select.open, enabled },
        move |open| StackAction::SetSelectOpen(field, open),
        select
            .choices
            .into_iter()
            .enumerate()
            .map(|(index, branch)| (branch, StackAction::ChooseBranch(field, index)))
            .collect(),
        on_action,
    )
}

fn body_content(body: &StackBody, side: StackSide<'_>, on_action: &StackHandler) -> Div {
    match body {
        StackBody::Idle => loading_body(),
        StackBody::Unavailable(_) => div().child(empty_state(
            copy::STACK_EMPTY_TITLE,
            Some(copy::STACK_REPOSITORY_UNAVAILABLE),
            STACK_UNAVAILABLE_SELECTOR,
        )),
        StackBody::Sections(sections) => div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .gap(px(theme::STACK_CENTRE_GAP_PX))
                    .child(stack_rail(sections, on_action))
                    .child(centre_column(sections, on_action)),
            )
            .child(split_gutter(side.handle))
            .child(inspector_panel(
                side.layout,
                match sections.inspector {
                    Some(_) => copy::STACK_DETAILS_TITLE,
                    None => copy::STACK_OPERATIONS_AND_RESTORE,
                },
                &side.on_intent,
                side_body(sections, on_action).into_any_element(),
            )),
    }
}

fn stack_form(view: StackFormView, on_action: &StackHandler) -> Div {
    let StackFormView { kind: form, subject, inputs, selects } = view;
    let submit = form.submit();
    div()
        .debug_selector(|| STACK_FORM_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .child(section_title(form.title()))
        .children(subject.map(muted_text))
        .children(selects.into_iter().map(|select| stack_select(select, on_action)))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .children(inputs.into_iter().map(|input| div().flex_1().child(input)))
                .child(button(
                    ButtonKind::Secondary,
                    STACK_FORM_SUBMIT_ID,
                    form.submit_label(),
                    true,
                    action_click(on_action, submit),
                ))
                .child(button(
                    ButtonKind::Secondary,
                    STACK_FORM_CANCEL_ID,
                    copy::STACK_FORM_CANCEL,
                    true,
                    action_click(on_action, StackAction::CloseForm),
                )),
        )
}

pub fn stack_panel(
    body: &StackBody,
    form: Option<StackFormView>,
    can_rename: bool,
    confirmation: Option<ManagementConfirmation>,
    side: StackSide<'_>,
    on_action: &StackHandler,
) -> Div {
    div()
        .debug_selector(|| STACK_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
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
                .child(section_title(copy::STACK_TOGGLE))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .children(can_rename.then(|| {
                            text_action(
                                STACK_RENAME_ID,
                                copy::STACK_ACTION_RENAME,
                                true,
                                action_click(on_action, StackAction::OpenRename),
                            )
                        }))
                        .child(text_action(
                            STACK_REFRESH_ID,
                            copy::STACK_REFRESH,
                            true,
                            action_click(on_action, StackAction::Refresh),
                        )),
                ),
        )
        .children(form.map(|view| stack_form(view, on_action)))
        .children(confirmation.map(|text| {
            discard_confirmation(
                STACK_CONFIRMATION,
                text.title,
                &text.subject,
                text.warning,
                text.confirm,
                Box::new(action_click(on_action, StackAction::Confirm)),
                Box::new(action_click(on_action, StackAction::Cancel)),
            )
        }))
        .child(body_content(body, side, on_action))
}
