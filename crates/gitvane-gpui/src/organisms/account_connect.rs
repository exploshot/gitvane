use gpui::prelude::*;
use gpui::{AnyElement, Div, div};
use shared_types::provider::ProviderSignInStatus;

use crate::atoms::{ActionHandler, action_click, muted_text, section_title, text_action};
use crate::copy;
use crate::element_ids::{
    ACCOUNT_CONNECT_SELECTOR, ACCOUNT_DEPLOYMENT_ID, ACCOUNT_KIND_ID, ACCOUNT_SCOPE_ID,
    ACCOUNT_SIGN_IN_CANCEL_ID, ACCOUNT_SIGN_IN_CODE_SELECTOR, ACCOUNT_SIGN_IN_COPY_ID,
    ACCOUNT_SIGN_IN_ID, ACCOUNT_SIGN_IN_NOTE_SELECTOR, ACCOUNT_SIGN_IN_OPEN_ID,
    ACCOUNT_SIGN_IN_SELECTOR, ACCOUNT_SUBMIT_ID, ACCOUNT_TOGGLE_ID, ACCOUNT_TOKEN_KIND_ID,
    account_field_id,
};
use crate::model::{AccountAction, AccountField, AccountForm, SignInAvailability, sign_in_line};
use crate::molecules::{FIELD_MIN_HEIGHT_PX, cycle_row, label_actions_row, labeled_input};

const TRUSTED_ROOT_MIN_HEIGHT_PX: f32 = 72.0;

fn shown(form: &AccountForm, field: AccountField) -> String {
    let text = form.text(field);
    if field.masked() {
        text.chars().map(|_| copy::ACCOUNT_FIELD_MASK).collect()
    } else {
        text.to_owned()
    }
}

fn field_row(
    form: &AccountForm,
    field: AccountField,
    on_action: &ActionHandler<AccountAction>,
) -> Div {
    let height = if field.multiline() { TRUSTED_ROOT_MIN_HEIGHT_PX } else { FIELD_MIN_HEIGHT_PX };
    labeled_input(
        account_field_id(field.label()),
        field.label(),
        &shown(form, field),
        field.placeholder(),
        form.focused() == Some(field),
        height,
        action_click(on_action, AccountAction::Focus(field)),
    )
}

fn sign_in_panel(
    form: &AccountForm,
    status: Option<&ProviderSignInStatus>,
    availability: SignInAvailability,
    on_action: &ActionHandler<AccountAction>,
) -> Div {
    let panel = div()
        .debug_selector(|| ACCOUNT_SIGN_IN_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .child(section_title(copy::ACCOUNT_SIGN_IN_TITLE))
        .child(muted_text(copy::ACCOUNT_SIGN_IN_HELP));
    let Some(status) = status else {
        let note = (availability == SignInAvailability::NotConfigured)
            .then(|| muted_text(copy::ACCOUNT_SIGN_IN_NOT_CONFIGURED));
        return panel
            .child(cycle_row(
                ACCOUNT_SCOPE_ID,
                copy::ACCOUNT_SCOPE,
                form.scope_label(),
                action_click(on_action, AccountAction::CycleScope),
            ))
            .children(note)
            .child(text_action(
                ACCOUNT_SIGN_IN_ID,
                copy::ACCOUNT_SIGN_IN_GITHUB,
                availability.startable(),
                action_click(on_action, AccountAction::SignIn),
            ));
    };
    let code = status.user_code.as_ref().map(|code| {
        div()
            .debug_selector(|| ACCOUNT_SIGN_IN_CODE_SELECTOR.to_owned())
            .flex()
            .flex_col()
            .gap_1()
            .child(muted_text(copy::ACCOUNT_SIGN_IN_CODE))
            .child(section_title(code.clone()))
            .child(muted_text(copy::ACCOUNT_SIGN_IN_CODE_HELP))
    });
    let expires =
        status.expires_in_seconds.map(|seconds| muted_text(copy::account_expires(seconds)));
    let verification = status.verification_url.is_some().then(|| {
        text_action(
            ACCOUNT_SIGN_IN_OPEN_ID,
            copy::ACCOUNT_SIGN_IN_OPEN_VERIFICATION,
            true,
            action_click(on_action, AccountAction::OpenVerification),
        )
    });
    let copy_code = status.user_code.is_some().then(|| {
        text_action(
            ACCOUNT_SIGN_IN_COPY_ID,
            copy::ACCOUNT_SIGN_IN_COPY_CODE,
            true,
            action_click(on_action, AccountAction::CopyCode),
        )
    });
    panel
        .children(sign_in_line(status.state).map(|line| {
            div()
                .debug_selector(|| ACCOUNT_SIGN_IN_NOTE_SELECTOR.to_owned())
                .child(muted_text(line))
        }))
        .children(code)
        .children(expires)
        .child(div().flex().gap_3().children(copy_code).children(verification).child(text_action(
            ACCOUNT_SIGN_IN_CANCEL_ID,
            copy::ACCOUNT_SIGN_IN_CANCEL,
            true,
            action_click(on_action, AccountAction::CancelSignIn),
        )))
}

pub fn account_connect(
    form: &AccountForm,
    visible: bool,
    sign_in: Option<(Option<&ProviderSignInStatus>, SignInAvailability)>,
    on_action: &ActionHandler<AccountAction>,
) -> Div {
    let panel =
        sign_in.map(|(status, availability)| sign_in_panel(form, status, availability, on_action));
    let toggle = text_action(
        ACCOUNT_TOGGLE_ID,
        if visible { copy::ACCOUNT_CLOSE_FORM } else { copy::ACCOUNT_ADD },
        true,
        action_click(on_action, AccountAction::Toggle),
    );
    let header = label_actions_row(copy::ACCOUNT_ADVANCED, [toggle.into_any_element()]);
    let body = visible.then(|| -> AnyElement {
        let provider = !form.integration().is_tracker();
        let hosting = provider.then(|| {
            cycle_row(
                ACCOUNT_DEPLOYMENT_ID,
                copy::ACCOUNT_HOSTING,
                form.deployment_label(),
                action_click(on_action, AccountAction::CycleDeployment),
            )
        });
        let token_kind = provider.then(|| {
            cycle_row(
                ACCOUNT_TOKEN_KIND_ID,
                copy::ACCOUNT_TOKEN_KIND,
                form.token_kind_label(),
                action_click(on_action, AccountAction::CycleTokenKind),
            )
        });
        div()
            .debug_selector(|| ACCOUNT_CONNECT_SELECTOR.to_owned())
            .flex()
            .flex_col()
            .gap_3()
            .child(cycle_row(
                ACCOUNT_KIND_ID,
                copy::ACCOUNT_PROVIDER,
                form.kind_label(),
                action_click(on_action, AccountAction::CycleKind),
            ))
            .children(hosting)
            .children(token_kind)
            .children(
                form.integration().fields().iter().map(|field| field_row(form, *field, on_action)),
            )
            .child(muted_text(copy::ACCOUNT_TOKEN_HELP))
            .child(text_action(
                ACCOUNT_SUBMIT_ID,
                copy::ACCOUNT_CONNECT,
                true,
                action_click(on_action, AccountAction::Submit),
            ))
            .into_any_element()
    });
    div().flex().flex_col().gap_3().pb_4().children(panel).child(header).children(body)
}
