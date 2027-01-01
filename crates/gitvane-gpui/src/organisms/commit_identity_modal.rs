use gpui::prelude::*;
use gpui::{AnyElement, FocusHandle, SharedString};

use crate::atoms::{
    ActionHandler, ButtonKind, action_click, action_press_if, button, press, text_action,
    text_input,
};
use crate::copy;
use crate::element_ids::{
    IDENTITY_CANCEL_ID, IDENTITY_EMAIL_ID, IDENTITY_MODAL_ID, IDENTITY_NAME_ID, IDENTITY_SAVE_ID,
    identity_scope_id,
};
use crate::model::{IdentityAction, IdentityForm, IdentityScope};
use crate::molecules::content_layout as layout;
use crate::molecules::{choice_segments, labeled_input};
use crate::organisms::modal;
use crate::theme;

fn scope_label(scope: IdentityScope) -> &'static str {
    match scope {
        IdentityScope::Everywhere => copy::IDENTITY_SCOPE_EVERYWHERE.as_str(),
        IdentityScope::Repository => copy::COMMON_THIS_REPOSITORY.as_str(),
        IdentityScope::Commit => copy::IDENTITY_SCOPE_COMMIT.as_str(),
    }
}

pub fn commit_identity_modal(
    form: &IdentityForm,
    on_action: &ActionHandler<IdentityAction>,
    focus: &FocusHandle,
) -> AnyElement {
    let field = |id: &'static str, text: &str, action: fn(String) -> IdentityAction| {
        let handler = on_action.clone();
        text_input(id, text, SharedString::default(), move |text, _, cx| handler(action(text), cx))
            .on_enter_action(on_action, IdentityAction::Save)
    };
    let addresses = form.addresses.iter().map(|address| {
        text_action(
            SharedString::from(address.clone()),
            copy::settings_use_address(address),
            press(action_click(on_action, IdentityAction::Email(address.clone()))),
        )
    });
    let scopes = (form.scopes != [IdentityScope::Everywhere]).then(|| {
        choice_segments(
            form.scopes.iter().copied(),
            form.scope,
            identity_scope_id,
            scope_label,
            IdentityAction::Scope,
            on_action,
        )
    });
    let save = action_press_if(form.identity().is_some(), on_action, IdentityAction::Save);
    modal(IDENTITY_MODAL_ID, focus)
        .title(copy::IDENTITY_TITLE.as_str())
        .body(
            layout::column(layout::NORMAL)
                .child(labeled_input(
                    copy::COMMON_NAME.as_str(),
                    field(IDENTITY_NAME_ID, &form.name, IdentityAction::Name).autofocus(true),
                ))
                .child(labeled_input(
                    copy::SETTINGS_COMMIT_EMAIL.as_str(),
                    field(IDENTITY_EMAIL_ID, &form.email, IdentityAction::Email),
                ))
                .children(addresses)
                .children(scopes),
        )
        .cancel(
            on_action,
            [IDENTITY_CANCEL_ID, copy::COMMON_CANCEL.as_str()],
            IdentityAction::Cancel,
            button(ButtonKind::Primary, IDENTITY_SAVE_ID, copy::COMMON_SAVE, save),
        )
        .held()
        .width(theme::CONFIRM_MODAL_WIDTH_PX)
        .show()
}
