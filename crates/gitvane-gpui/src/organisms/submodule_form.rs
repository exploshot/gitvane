use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, div, px};

use super::modal_overlay::{FormDialog, form_dialog};
use crate::atoms::{
    ActionHandler, action_click, edit_action, meta_text, secondary_button, text_input,
};
use crate::copy;
use crate::element_ids::{
    SUBMODULE_FORM_ADDRESS_ID, SUBMODULE_FORM_BRANCH_ID, SUBMODULE_FORM_CANCEL_ID,
    SUBMODULE_FORM_FOLDER_ID, SUBMODULE_FORM_SELECTOR, SUBMODULE_FORM_SUBMIT_ID,
};
use crate::model::{DraftEdit, ManagementAction, SubmoduleForm};
use crate::molecules::labeled_input;
use crate::theme;

const FIELDS: [(&str, &str, &str); 3] = [
    (SUBMODULE_FORM_ADDRESS_ID, copy::SUBMODULE_FORM_ADDRESS, copy::REMOTE_URL_PLACEHOLDER),
    (SUBMODULE_FORM_FOLDER_ID, copy::SUBMODULE_FORM_FOLDER, copy::SUBTREE_PREFIX_PLACEHOLDER),
    (SUBMODULE_FORM_BRANCH_ID, copy::SUBMODULE_FORM_BRANCH, copy::SUBMODULE_BRANCH_PLACEHOLDER),
];

pub fn submodule_form_dialog(
    form: &SubmoduleForm,
    drafts: &[String],
    resolved: Option<String>,
    focus: &FocusHandle,
    on_action: &ActionHandler<ManagementAction>,
    on_edit: &ActionHandler<DraftEdit>,
) -> AnyElement {
    let (title, submit_label, shown) = match form {
        SubmoduleForm::Add => (copy::SUBMODULE_ADD, copy::SUBMODULE_ADD_SUBMIT, FIELDS.len()),
        SubmoduleForm::Address { .. } => {
            (copy::SUBMODULE_CHANGE_URL, copy::SUBMODULE_CHANGE_SUBMIT, 1)
        }
    };
    let fields = drafts.iter().zip(FIELDS).take(shown).enumerate().map(
        |(index, (draft, (id, label, placeholder)))| -> Div {
            let input = text_input(
                id,
                draft,
                placeholder,
                edit_action(on_edit, move |text| DraftEdit { index, text }),
            )
            .on_enter_action(on_action, ManagementAction::SubmitSubmoduleForm)
            .autofocus(index == 0);
            labeled_input(label, input).debug_selector(move || id.to_owned())
        },
    );
    form_dialog(
        FormDialog {
            selector: SUBMODULE_FORM_SELECTOR,
            title,
            body: div().flex().flex_col().children(fields).child(
                div().h(px(theme::SUBMODULE_RESOLVED_HEIGHT_PX)).overflow_hidden().children(
                    resolved.map(|address| {
                        meta_text(format!("{}: {address}", copy::SUBMODULE_FIELD_RESOLVED))
                    }),
                ),
            ),
            submit: secondary_button(
                SUBMODULE_FORM_SUBMIT_ID,
                submit_label,
                action_click(on_action, ManagementAction::SubmitSubmoduleForm),
            ),
            cancel: secondary_button(
                SUBMODULE_FORM_CANCEL_ID,
                copy::CANCEL,
                action_click(on_action, ManagementAction::CloseSubmoduleForm),
            ),
        },
        focus,
        on_action,
        ManagementAction::CloseSubmoduleForm,
    )
}
