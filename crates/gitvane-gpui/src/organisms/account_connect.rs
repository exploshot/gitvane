use gpui::prelude::*;
use gpui::{AnyElement, Div, div};
use shared_types::provider::{ProviderKind, ProviderSignInStatus};

use crate::atoms::{ActionHandler, action_click, muted_text, section_title, text_action};
use crate::copy;
use crate::element_ids::{
    ACCOUNT_BIND_PREFIXES_ID, ACCOUNT_CANCEL_EDIT_ID, ACCOUNT_CLEAR_PREFIXES_ID,
    ACCOUNT_CONNECT_SELECTOR, ACCOUNT_CONNECT_TRACKER_ID, ACCOUNT_DEPLOYMENT_ID, ACCOUNT_KIND_ID,
    ACCOUNT_SCOPE_ID, ACCOUNT_SIGN_IN_CANCEL_ID, ACCOUNT_SIGN_IN_CODE_SELECTOR,
    ACCOUNT_SIGN_IN_COPY_ID, ACCOUNT_SIGN_IN_GITHUB_ID, ACCOUNT_SIGN_IN_GITLAB_ID,
    ACCOUNT_SIGN_IN_NOTE_SELECTOR, ACCOUNT_SIGN_IN_OPEN_ID, ACCOUNT_SIGN_IN_SELECTOR,
    ACCOUNT_SUBMIT_ID, ACCOUNT_TOGGLE_ID, ACCOUNT_TOKEN_KIND_ID, ACCOUNT_TRACKERS_EMPTY_SELECTOR,
    account_field_id,
};
use crate::model::{
    AccountAction, AccountField, AccountForm, AccountMenu, DEPLOYMENTS, IntegrationKind,
    SIGN_IN_KINDS, SignInAvailability, TOKEN_KINDS, deployment_text, sign_in_label, sign_in_line,
    token_kind_text,
};
use crate::molecules::{
    FIELD_MIN_HEIGHT_PX, SelectState, cycle_row, empty_state, label_actions_row, labeled_input,
    select_row,
};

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

fn menu_action(open: bool, menu: AccountMenu) -> AccountAction {
    AccountAction::SetMenu(open.then_some(menu))
}

fn prefix_panel(form: &AccountForm, on_action: &ActionHandler<AccountAction>) -> Div {
    div()
        .flex()
        .flex_col()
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
                    true,
                    action_click(on_action, AccountAction::BindPrefixes),
                ))
                .child(text_action(
                    ACCOUNT_CLEAR_PREFIXES_ID,
                    copy::ACCOUNT_CLEAR_PREFIXES,
                    true,
                    action_click(on_action, AccountAction::ClearPrefixes),
                )),
        )
}

pub type SignInChoices = [(ProviderKind, SignInAvailability); SIGN_IN_KINDS.len()];

fn sign_in_button_id(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::GitHub => ACCOUNT_SIGN_IN_GITHUB_ID,
        ProviderKind::GitLab => ACCOUNT_SIGN_IN_GITLAB_ID,
    }
}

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
        .child(section_title(copy::ACCOUNT_SIGN_IN_TITLE))
        .child(muted_text(copy::ACCOUNT_SIGN_IN_HELP));
    let Some(status) = status else {
        let note = choices
            .iter()
            .all(|(_, availability)| *availability == SignInAvailability::NotConfigured)
            .then(|| muted_text(copy::ACCOUNT_SIGN_IN_NOT_CONFIGURED));
        let buttons = choices.into_iter().map(|(kind, availability)| {
            text_action(
                sign_in_button_id(kind),
                sign_in_label(kind),
                availability.startable(),
                action_click(on_action, AccountAction::SignIn(kind)),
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

fn connection_form(form: &AccountForm, on_action: &ActionHandler<AccountAction>) -> AnyElement {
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
    let prefixes = form.prefix_binding().then(|| prefix_panel(form, on_action));
    let cancel = (editing || tracker).then(|| {
        text_action(
            ACCOUNT_CANCEL_EDIT_ID,
            if editing { copy::ACCOUNT_CANCEL_EDIT } else { copy::ACCOUNT_CLOSE_FORM },
            true,
            action_click(on_action, AccountAction::CancelEdit),
        )
    });
    let submit_label = if editing { copy::ACCOUNT_REPLACE_TOKEN } else { copy::ACCOUNT_CONNECT };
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
                    true,
                    action_click(on_action, AccountAction::Submit),
                ))
                .children(cancel),
        )
        .children(prefixes)
        .into_any_element()
}

pub fn account_connect(
    form: &AccountForm,
    visible: bool,
    sign_in: Option<(Option<&ProviderSignInStatus>, SignInChoices)>,
    on_action: &ActionHandler<AccountAction>,
) -> Div {
    let panel = sign_in.map(|(status, choices)| sign_in_panel(form, status, choices, on_action));
    let visible = visible && !form.integration().is_tracker();
    let toggle = text_action(
        ACCOUNT_TOGGLE_ID,
        if visible { copy::ACCOUNT_CLOSE_FORM } else { copy::ACCOUNT_ADD },
        true,
        action_click(on_action, AccountAction::Toggle),
    );
    let header = label_actions_row(copy::ACCOUNT_ADVANCED, [toggle.into_any_element()]);
    let body = visible.then(|| connection_form(form, on_action));
    div().flex().flex_col().gap_3().pb_4().children(panel).child(header).children(body)
}

pub fn tracker_empty_line() -> Div {
    empty_state(copy::ACCOUNT_TRACKERS_EMPTY, None, ACCOUNT_TRACKERS_EMPTY_SELECTOR)
}

pub fn tracker_connect(
    form: &AccountForm,
    rows: impl IntoIterator<Item = AnyElement>,
    on_action: &ActionHandler<AccountAction>,
) -> Div {
    let connect = text_action(
        ACCOUNT_CONNECT_TRACKER_ID,
        copy::ACCOUNT_CONNECT_TRACKER,
        true,
        action_click(on_action, AccountAction::ConnectTracker),
    );
    let header = label_actions_row(copy::ACCOUNT_TRACKERS_TITLE, [connect.into_any_element()]);
    let body = (form.integration().is_tracker() && form.visible(false))
        .then(|| connection_form(form, on_action));
    div().flex().flex_col().gap_3().pb_4().child(header).children(rows).children(body)
}
