use gpui::prelude::*;
use gpui::{AnyElement, FocusHandle};
use gpui_base::v_flex;

use super::modal_overlay::{FormDialog, form_dialog};
use crate::atoms::{
    ActionHandler, ButtonKind, action_click, button, edit_action, muted_text, press, press_if,
    text_input,
};
use crate::copy;
use crate::element_ids::{
    SECRET_SAVE_ACCOUNT_ID, SECRET_SAVE_CANCEL_ID, SECRET_SAVE_SELECTOR, SECRET_SAVE_SUBMIT_ID,
    SECRET_SAVE_TITLE_ID, SECRET_SAVE_VAULT_ID,
};
use crate::messages::escape_control;
use crate::model::{SecretSaveAction, SecretSaveDialog, SecretSaveMenu};
use crate::molecules::{SelectState, labeled_input, select_row};

fn shown(name: Option<String>) -> String {
    match name {
        Some(name) => escape_control(&name),
        None => copy::SECRET_SAVE_CHOOSE.to_owned(),
    }
}

fn choices(
    names: impl Iterator<Item = String>,
    choose: fn(usize) -> SecretSaveAction,
) -> Vec<(String, SecretSaveAction)> {
    names.enumerate().map(|(index, name)| (escape_control(&name), choose(index))).collect()
}

pub fn secret_save_dialog(
    dialog: &SecretSaveDialog,
    focus: &FocusHandle,
    on_action: &ActionHandler<SecretSaveAction>,
) -> AnyElement {
    let menu =
        |kind: SecretSaveMenu| move |open: bool| SecretSaveAction::Toggle(open.then_some(kind));
    let state = |kind: SecretSaveMenu, filled: bool| SelectState {
        open: dialog.menu == Some(kind),
        enabled: filled && !dialog.busy,
    };
    let title = labeled_input(
        copy::SECRET_SAVE_ITEM_TITLE,
        text_input(
            SECRET_SAVE_TITLE_ID,
            &dialog.item.title,
            copy::SECRET_SAVE_ITEM_TITLE,
            edit_action(on_action, SecretSaveAction::EditTitle),
        )
        .autofocus(true)
        .on_enter_action(on_action, SecretSaveAction::Submit),
    );
    let account = (dialog.accounts.len() > 1).then(|| {
        select_row(
            SECRET_SAVE_ACCOUNT_ID,
            copy::SECRET_SAVE_ACCOUNT,
            shown(dialog.chosen_account().map(copy::password_account)),
            state(SecretSaveMenu::Account, true),
            menu(SecretSaveMenu::Account),
            choices(
                dialog.accounts.iter().map(copy::password_account),
                SecretSaveAction::ChooseAccount,
            ),
            on_action,
        )
    });
    let vault = select_row(
        SECRET_SAVE_VAULT_ID,
        copy::SECRET_SAVE_VAULT,
        shown(dialog.chosen_vault().map(|vault| vault.name.clone())),
        state(SecretSaveMenu::Vault, !dialog.vaults.is_empty()),
        menu(SecretSaveMenu::Vault),
        choices(
            dialog.vaults.iter().map(|vault| vault.name.clone()),
            SecretSaveAction::ChooseVault,
        ),
        on_action,
    );
    form_dialog(
        FormDialog {
            selector: SECRET_SAVE_SELECTOR,
            title: copy::SECRET_FIELD_SAVE,
            body: v_flex()
                .child(muted_text(copy::SECRET_SAVE_TEXT))
                .child(title)
                .children(account)
                .child(vault),
            cancel: button(
                ButtonKind::Secondary,
                SECRET_SAVE_CANCEL_ID,
                copy::CANCEL,
                press(action_click(on_action, SecretSaveAction::Close)),
            ),
            submit: button(
                ButtonKind::Primary,
                SECRET_SAVE_SUBMIT_ID,
                if dialog.busy { copy::SECRET_SAVE_WAITING } else { copy::SECRET_SAVE_SUBMIT },
                press_if(
                    dialog.target().is_some(),
                    action_click(on_action, SecretSaveAction::Submit),
                ),
            ),
        },
        focus,
        on_action,
        SecretSaveAction::Close,
    )
}
