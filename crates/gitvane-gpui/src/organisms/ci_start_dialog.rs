use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, SharedString, div};
use shared_types::ci_runs::{CI_FALSE_VALUE, CI_TRUE_VALUE, CiInput, CiInputKind};

use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, action_click, button, muted_text, press, press_if,
    secondary_button, section_title, text_input,
};
use crate::copy;
use crate::element_ids::*;
use crate::model::{CiStartForm, CiViewAction, short_oid};
use crate::molecules::content_layout as layout;
use crate::organisms::{ModalSections, ModalShell, modal_bar, modal_footer, modal_shell};
use crate::theme;

fn choice(
    slot: usize,
    name: &str,
    value: &str,
    current: &str,
    on_action: &ActionHandler<CiViewAction>,
) -> impl IntoElement {
    let kind = if value == current { ButtonKind::Pressed } else { ButtonKind::Ghost };
    button(
        kind,
        SharedString::from(format!("{CI_CHOICE_PREFIX}-{slot}-{value}")),
        SharedString::from(value.to_owned()),
        press(action_click(on_action, CiViewAction::SetInput(name.to_owned(), value.to_owned()))),
    )
}

fn input_row(
    slot: usize,
    input: &CiInput,
    form: &CiStartForm,
    on_action: &ActionHandler<CiViewAction>,
) -> Div {
    let value = form.value(input);
    let label = if input.required {
        format!("{} ({})", input.name, copy::CI_REQUIRED_MARK)
    } else {
        input.name.clone()
    };
    let control = match &input.kind {
        CiInputKind::Text | CiInputKind::Number | CiInputKind::Array => {
            let on_action = on_action.clone();
            let name = input.name.clone();
            div().child(text_input(
                SharedString::from(format!("{CI_INPUT_PREFIX}-{slot}")),
                &value,
                copy::CI_INPUT_PLACEHOLDER,
                move |value, _, cx| on_action(CiViewAction::SetInput(name.clone(), value), cx),
            ))
        }
        CiInputKind::Boolean => layout::wrap(layout::COMPACT).children(
            [CI_TRUE_VALUE, CI_FALSE_VALUE]
                .map(|option| choice(slot, &input.name, option, &value, on_action)),
        ),
        CiInputKind::Choice(options) => layout::wrap(layout::COMPACT).children(
            options.iter().map(|option| choice(slot, &input.name, option, &value, on_action)),
        ),
    };
    layout::column(layout::COMPACT)
        .child(div().child(SharedString::from(label)))
        .children(input.description.clone().map(muted_text))
        .child(control)
}

pub fn ci_start_dialog(
    form: &CiStartForm,
    focus: &FocusHandle,
    on_action: &ActionHandler<CiViewAction>,
) -> AnyElement {
    let edit = on_action.clone();
    let workflows = form.listed.iter().flat_map(|listed| &listed.workflows);
    let choices = workflows.enumerate().map(|(position, workflow)| {
        let kind =
            if form.chosen == Some(position) { ButtonKind::Pressed } else { ButtonKind::Ghost };
        button(
            kind,
            SharedString::from(format!("{CI_WORKFLOW_PREFIX}-{position}")),
            SharedString::from(workflow.name.clone()),
            press(action_click(on_action, CiViewAction::ChooseWorkflow(position))),
        )
    });
    let note = match &form.listed {
        Some(listed) if listed.workflows.is_empty() => Some(copy::CI_NO_WORKFLOWS),
        Some(_) if form.chosen.is_none() => Some(copy::CI_PICK_WORKFLOW),
        Some(_) | None => None,
    };
    let inputs = form
        .workflow()
        .into_iter()
        .flat_map(|workflow| &workflow.inputs)
        .enumerate()
        .map(|(slot, input)| input_row(slot, input, form, on_action));
    let close = on_action.clone();
    modal_shell(
        &ModalShell {
            selector: CI_DIALOG_SELECTOR,
            width_px: theme::CI_DIALOG_WIDTH_PX,
            height_px: theme::CI_DIALOG_HEIGHT_PX,
            focus,
        },
        ModalSections {
            header: modal_bar().child(section_title(copy::CI_START)),
            toolbar: modal_bar()
                .child(div().flex_1().child(text_input(
                    CI_REFERENCE_ID,
                    &form.reference,
                    copy::CI_REFERENCE,
                    move |value, _, cx| edit(CiViewAction::EditReference(value), cx),
                )))
                .child(button(
                    ButtonKind::Secondary,
                    CI_LOAD_WORKFLOWS_ID,
                    copy::CI_LOAD_WORKFLOWS,
                    press_if(
                        !form.loading && !form.reference.is_empty(),
                        action_click(on_action, CiViewAction::LoadWorkflows),
                    ),
                )),
            body: div().flex_1().min_h_0().child(
                layout::column(layout::LOOSE)
                    .p_3()
                    .h_full()
                    .children(form.listed.as_ref().map(|listed| {
                        muted_text(format!("{}  {}", form.reference, short_oid(&listed.commit)))
                    }))
                    .child(layout::wrap(layout::COMPACT).children(choices))
                    .children(note.map(muted_text))
                    .children(inputs)
                    .scroll_y(CI_DIALOG_BODY_ID),
            ),
            footer: modal_footer()
                .child(button(
                    ButtonKind::Primary,
                    CI_SUBMIT_ID,
                    copy::CI_START,
                    press_if(form.complete(), action_click(on_action, CiViewAction::SubmitStart)),
                ))
                .child(secondary_button(
                    CI_DIALOG_CLOSE_ID,
                    copy::CI_DIALOG_CLOSE,
                    action_click(on_action, CiViewAction::Dismiss),
                )),
        },
        move |_, _, cx| close(CiViewAction::Dismiss, cx),
    )
}
