use gpui::prelude::*;
use gpui::{AnyElement, Div, div};
use shared_types::provider::{ProviderKind, ProviderSignInStatus};

use crate::atoms::{
    ActionHandler, ButtonKind, action_click, button, edit_action, muted_text, press, press_if,
    provider_descriptor, section_title, text_action, text_input,
};
use crate::copy;
use crate::element_ids::{
    ACCOUNT_BIND_PREFIXES_ID, ACCOUNT_CANCEL_EDIT_ID, ACCOUNT_CLEAR_PREFIXES_ID,
    ACCOUNT_CONNECT_SELECTOR, ACCOUNT_CONNECT_TRACKER_ID, ACCOUNT_DEPLOYMENT_ID, ACCOUNT_KIND_ID,
    ACCOUNT_REMOVE_REMAINING_ID, ACCOUNT_SCOPE_ID, ACCOUNT_SIGN_IN_CANCEL_ID,
    ACCOUNT_SIGN_IN_CODE_SELECTOR, ACCOUNT_SIGN_IN_COPY_ID, ACCOUNT_SIGN_IN_NOTE_SELECTOR,
    ACCOUNT_SIGN_IN_OPEN_ID, ACCOUNT_SIGN_IN_SELECTOR, ACCOUNT_SUBMIT_ID, ACCOUNT_TOGGLE_ID,
    ACCOUNT_TOKEN_KIND_ID, ACCOUNT_TRACKERS_EMPTY_SELECTOR, account_field_id,
};
use crate::model::{
    AccountAction, AccountField, AccountForm, AccountMenu, DEPLOYMENTS, IntegrationKind,
    SIGN_IN_KINDS, SignInAvailability, TOKEN_KINDS, deployment_text, sign_in_line, token_kind_text,
};
use crate::molecules::{
    SelectState, cycle_row, empty_state, labeled_input, select_row, settings_group,
};
use crate::theme;
use gpui_base::v_flex;

fn field_row(
    form: &AccountForm,
    field: AccountField,
    on_action: &ActionHandler<AccountAction>,
) -> Div {
    labeled_input(
        field.label(),
        text_input(
            account_field_id(field.label()),
            form.text(field),
            field_placeholder(form, field),
            edit_action(on_action, move |text| AccountAction::Edit(field, text)),
        )
        .multiline_when(field.multiline(), theme::TRUSTED_ROOT_MIN_HEIGHT_PX)
        .masked(field.masked())
        .autofocus(field == AccountField::Token && form.editing().is_some())
        .readonly(field == AccountField::BaseUrl && form.editing().is_some())
        .on_enter_action(on_action, enter_action(field)),
    )
}

fn field_placeholder(form: &AccountForm, field: AccountField) -> &'static str {
    if form.editing().is_some() && field.keeps_stored_when_empty() {
        copy::ACCOUNT_KEEP_STORED_PLACEHOLDER
    } else {
        field.placeholder()
    }
}

fn enter_action(field: AccountField) -> AccountAction {
    if field == AccountField::Prefixes {
        AccountAction::BindPrefixes
    } else {
        AccountAction::Submit
    }
}

fn menu_action(open: bool, menu: AccountMenu) -> AccountAction {
    AccountAction::SetMenu(open.then_some(menu))
}

fn prefix_panel(form: &AccountForm, on_action: &ActionHandler<AccountAction>) -> Div {
    v_flex()
        .gap_2()
        .child(field_row(form, AccountField::Prefixes, on_action))
        .child(muted_text(copy::ACCOUNT_PREFIXES_HINT))
        .child(
            div()
                .flex()
                .gap_3()
                .child(text_action(
                    ACCOUNT_BIND_PREFIXES_ID,
                    copy::ACCOUNT_BIND_PREFIXES,
                    press(action_click(on_action, AccountAction::BindPrefixes)),
                ))
                .child(text_action(
                    ACCOUNT_CLEAR_PREFIXES_ID,
                    copy::ACCOUNT_CLEAR_PREFIXES,
                    press(action_click(on_action, AccountAction::ClearPrefixes)),
                )),
        )
}

pub type SignInChoices = [(ProviderKind, SignInAvailability); SIGN_IN_KINDS.len()];

fn sign_in_panel(
    form: &AccountForm,
    status: Option<&ProviderSignInStatus>,
    choices: SignInChoices,
    on_action: &ActionHandler<AccountAction>,
) -> Div {
    let panel = div()
        .debug_selector(|| ACCOUNT_SIGN_IN_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .child(section_title(copy::MODEL_ACTION_SIGN_IN))
        .child(muted_text(copy::ACCOUNT_SIGN_IN_HELP));
    let Some(status) = status else {
        let note = choices
            .iter()
            .all(|(_, availability)| *availability == SignInAvailability::NotConfigured)
            .then(|| muted_text(copy::ACCOUNT_SIGN_IN_NOT_CONFIGURED));
        let buttons = choices.into_iter().map(|(kind, availability)| {
            let (_, label, id) = provider_descriptor(kind);
            text_action(
                id,
                label,
                press_if(
                    availability.startable(),
                    action_click(on_action, AccountAction::SignIn(kind)),
                ),
            )
        });
        return panel
            .child(cycle_row(
                ACCOUNT_SCOPE_ID,
                copy::ACCOUNT_SCOPE,
                form.scope_label(),
                action_click(on_action, AccountAction::CycleScope),
            ))
            .children(note)
            .child(div().flex().gap_3().children(buttons));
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
            press(action_click(on_action, AccountAction::OpenVerification)),
        )
    });
    let copy_code = status.user_code.is_some().then(|| {
        text_action(
            ACCOUNT_SIGN_IN_COPY_ID,
            copy::ACCOUNT_SIGN_IN_COPY_CODE,
            press(action_click(on_action, AccountAction::CopyCode)),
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
            copy::MODEL_ACTION_CANCEL,
            press(action_click(on_action, AccountAction::CancelSignIn)),
        )))
}

fn connection_form(
    form: &AccountForm,
    prefix_actions: bool,
    on_action: &ActionHandler<AccountAction>,
) -> AnyElement {
    let tracker = form.integration().is_tracker();
    let provider = !tracker;
    let editing = form.editing().is_some();
    let kind = (!editing).then(|| {
        select_row(
            ACCOUNT_KIND_ID,
            if tracker { copy::ACCOUNT_SOURCE } else { copy::ACCOUNT_PROVIDER },
            form.kind_label(),
            SelectState { open: form.menu() == Some(AccountMenu::Kind), enabled: true },
            |open| menu_action(open, AccountMenu::Kind),
            IntegrationKind::ALL
                .iter()
                .filter(|kind| kind.is_tracker() == tracker)
                .map(|kind| (kind.label(), AccountAction::PickKind(*kind)))
                .collect(),
            on_action,
        )
    });
    let hosting = provider.then(|| {
        select_row(
            ACCOUNT_DEPLOYMENT_ID,
            copy::ACCOUNT_HOSTING,
            form.deployment_label(),
            SelectState { open: form.menu() == Some(AccountMenu::Deployment), enabled: true },
            |open| menu_action(open, AccountMenu::Deployment),
            DEPLOYMENTS
                .iter()
                .map(|deployment| {
                    (deployment_text(*deployment), AccountAction::PickDeployment(*deployment))
                })
                .collect(),
            on_action,
        )
    });
    let token_kind = provider.then(|| {
        select_row(
            ACCOUNT_TOKEN_KIND_ID,
            copy::ACCOUNT_TOKEN_KIND,
            form.token_kind_label(),
            SelectState { open: form.menu() == Some(AccountMenu::TokenKind), enabled: true },
            |open| menu_action(open, AccountMenu::TokenKind),
            TOKEN_KINDS
                .iter()
                .map(|kind| (token_kind_text(*kind), AccountAction::PickTokenKind(*kind)))
                .collect(),
            on_action,
        )
    });
    let prefixes = (prefix_actions && form.prefix_binding()).then(|| prefix_panel(form, on_action));
    let cancel = (editing || tracker).then(|| {
        text_action(
            ACCOUNT_CANCEL_EDIT_ID,
            if editing { copy::ACCOUNT_CANCEL_EDIT } else { copy::ACCOUNT_CLOSE_FORM },
            press(action_click(on_action, AccountAction::CancelEdit)),
        )
    });
    let submit_label = match (editing, tracker) {
        (true, _) if form.text(AccountField::Token).trim().is_empty() => copy::ACCOUNT_SAVE_EDIT,
        (true, _) => copy::ACCOUNT_REPLACE_TOKEN,
        (false, true) => copy::ACCOUNT_CONNECT_TRACKER_SUBMIT,
        (false, false) => copy::ACCOUNT_CONNECT,
    };
    let help = if tracker { copy::ACCOUNT_TRACKER_TOKEN_HELP } else { copy::ACCOUNT_TOKEN_HELP };
    div()
        .debug_selector(|| ACCOUNT_CONNECT_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_3()
        .children(kind)
        .children(hosting)
        .children(token_kind)
        .children(
            form.integration().fields().iter().map(|field| field_row(form, *field, on_action)),
        )
        .child(muted_text(help))
        .child(
            div()
                .flex()
                .gap_3()
                .child(text_action(
                    ACCOUNT_SUBMIT_ID,
                    submit_label,
                    press(action_click(on_action, AccountAction::Submit)),
                ))
                .children(cancel),
        )
        .children(prefixes)
        .into_any_element()
}

fn form_row(content: impl IntoElement) -> AnyElement {
    div().py_3().child(content).into_any_element()
}

pub fn account_connect(
    form: &AccountForm,
    visible: bool,
    sign_in: Option<(Option<&ProviderSignInStatus>, SignInChoices)>,
    connected: impl IntoIterator<Item = AnyElement>,
    on_action: &ActionHandler<AccountAction>,
) -> Div {
    let visible = visible && !form.integration().is_tracker();
    let panel = sign_in.and_then(|(status, choices)| {
        (visible || status.is_some())
            .then(|| form_row(sign_in_panel(form, status, choices, on_action)))
    });
    let body = visible.then(|| form_row(connection_form(form, false, on_action)));
    let add = button(
        ButtonKind::Primary,
        ACCOUNT_TOGGLE_ID,
        if visible { copy::ACCOUNT_CLOSE_FORM } else { copy::ACCOUNT_ADD },
        press(action_click(on_action, AccountAction::Toggle)),
    );
    settings_group(
        copy::ACCOUNT_CONNECTED_TITLE,
        Some(copy::ACCOUNT_CARD_DESCRIPTION.into()),
        Some(add.into_any_element()),
        connected.into_iter().chain(panel).chain(body),
    )
}

pub fn tracker_empty_line() -> Div {
    empty_state(copy::ACCOUNT_TRACKERS_EMPTY, None, ACCOUNT_TRACKERS_EMPTY_SELECTOR)
}

pub fn tracker_connect(
    form: &AccountForm,
    rows: impl IntoIterator<Item = AnyElement>,
    prefix_actions: bool,
    remaining: bool,
    on_action: &ActionHandler<AccountAction>,
) -> Div {
    let add = button(
        ButtonKind::Primary,
        ACCOUNT_CONNECT_TRACKER_ID,
        copy::ACCOUNT_CONNECT_TRACKER,
        press(action_click(on_action, AccountAction::ConnectTracker)),
    );
    let body = (form.integration().is_tracker() && form.visible(false))
        .then(|| form_row(connection_form(form, prefix_actions, on_action)));
    let remaining = remaining.then(|| {
        text_action(
            ACCOUNT_REMOVE_REMAINING_ID,
            copy::ACCOUNT_REMOVE_REMAINING,
            press(action_click(on_action, AccountAction::RemoveRemaining)),
        )
        .into_any_element()
    });
    settings_group(
        copy::ACCOUNT_TRACKERS_TITLE,
        Some(copy::ACCOUNT_TRACKERS_DESCRIPTION.into()),
        Some(add.into_any_element()),
        rows.into_iter().chain(remaining).chain(body),
    )
}
