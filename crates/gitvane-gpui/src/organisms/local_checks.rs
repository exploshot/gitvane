use crate::organisms::modal;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, SharedString};
use gpui_base::v_flex;

use super::repository_rules::{entry_row, listed};
use crate::atoms::{
    ActionHandler, ButtonKind, action_click, action_press, action_press_if, button, edit_action,
    info_hint, muted_text, scroll_column, secondary_button, text_action, text_input,
};
use crate::copy::{self, About};
use crate::element_ids::{
    CHECK_COMMAND_ID, CHECK_MINUTES_ID, CHECK_NAME_ID, CHECK_SAVE_ID, CHECKS_ABOUT_ID,
    CHECKS_CLOSE_ID, CHECKS_DIALOG_SELECTOR, CHECKS_EMPTY_SELECTOR, CHECKS_LIST_ID, CHECKS_OPEN_ID,
    CHECKS_SETUP_SELECTOR, check_entry_id,
};
use crate::messages::escape_control;
use crate::model::{AgentRunAction, ChecksAction, ChecksField, ChecksForm, check_line};
use crate::molecules::content_layout as layout;
use crate::molecules::{
    RowHeading, explained_group, explained_input, settings_row_frame, settings_rows,
};
use crate::theme;

type Handler = ActionHandler<ChecksAction>;

pub fn checks_setup_row(remote: bool, on_action: &ActionHandler<AgentRunAction>) -> AnyElement {
    let state = remote.then(|| muted_text(copy::CHECKS_REMOTE).into_any_element());
    let open = (!remote).then(|| {
        secondary_button(
            CHECKS_OPEN_ID,
            copy::CHECKS_OPEN,
            action_click(on_action, AgentRunAction::OpenChecks),
        )
        .into_any_element()
    });
    let row = settings_row_frame(
        CHECKS_SETUP_SELECTOR.to_owned(),
        RowHeading::new(copy::CHECKS_TITLE, &copy::CHECKS_ABOUT),
        state,
        open,
    );
    settings_rows([row.into_any_element()]).into_any_element()
}

fn explained_field(
    (id, field): (&'static str, ChecksField),
    (label, about): (&'static str, &'static About),
    text: &str,
    on_action: &Handler,
) -> Div {
    let typed = move |text| ChecksAction::Type(field, text);
    let input = text_input(id, text, "", edit_action(on_action, typed))
        .on_enter_action(on_action, ChecksAction::Save);
    explained_input(id, label, about, input)
}

fn check_rows(form: &ChecksForm, on_action: &Handler) -> Vec<AnyElement> {
    let Some(checks) = &form.checks else {
        return Vec::new();
    };
    let rows = checks.iter().map(|check| {
        let remove = ChecksAction::Remove(check.name.clone());
        entry_row(
            &escape_control(&check.name),
            copy::CHECKS_TITLE,
            SharedString::from(check_line(check)),
            (check_entry_id(&check.name, "row"), &copy::CHECK_ROW_ABOUT),
            [text_action(
                SharedString::from(check_entry_id(&check.name, "remove")),
                copy::CHECK_REMOVE,
                action_press(on_action, remove),
            )
            .into_any_element()],
        )
    });
    listed(rows.collect(), copy::CHECKS_EMPTY, CHECKS_EMPTY_SELECTOR)
}

fn check_form(form: &ChecksForm, on_action: &Handler) -> Div {
    let savable = !form.pending && form.definition().is_some();
    layout::column(layout::NORMAL)
        .child(explained_field(
            (CHECK_NAME_ID, ChecksField::Name),
            (copy::CHECK_NAME, &copy::CHECK_NAME_ABOUT),
            &form.name,
            on_action,
        ))
        .child(explained_field(
            (CHECK_COMMAND_ID, ChecksField::Command),
            (copy::CHECK_COMMAND, &copy::CHECK_COMMAND_ABOUT),
            &form.command,
            on_action,
        ))
        .child(explained_field(
            (CHECK_MINUTES_ID, ChecksField::Minutes),
            (copy::CHECK_MINUTES, &copy::CHECK_MINUTES_ABOUT),
            &form.minutes,
            on_action,
        ))
        .child(layout::inline(layout::NORMAL).justify_end().child(button(
            ButtonKind::Secondary,
            CHECK_SAVE_ID,
            copy::CHECK_SAVE,
            action_press_if(savable, on_action, ChecksAction::Save),
        )))
}

pub fn checks_modal(form: &ChecksForm, focus: &FocusHandle, on_action: &Handler) -> AnyElement {
    let about = info_hint(CHECKS_ABOUT_ID, copy::CHECKS_TITLE, &copy::CHECKS_ABOUT);
    let list = scroll_column(CHECKS_LIST_ID).child(explained_group(
        copy::CHECKS_TITLE,
        Some(about.into_any_element()),
        None,
        check_rows(form, on_action),
    ));
    let body = v_flex().flex_1().min_h_0().gap_4().child(list).child(check_form(form, on_action));
    modal(CHECKS_DIALOG_SELECTOR, focus)
        .size(theme::AGENT_WINDOW_WIDTH_PX, theme::AGENT_WINDOW_HEIGHT_PX)
        .title(copy::CHECKS_TITLE)
        .close(on_action, [CHECKS_CLOSE_ID, copy::CHECKS_CLOSE], ChecksAction::Close)
        .body(body)
        .show()
}
