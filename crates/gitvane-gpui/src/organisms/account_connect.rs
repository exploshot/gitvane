use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, ScrollHandle, Styled, div, px};
use gpui_base::v_flex;
use shared_types::provider::{ProviderKind, ProviderSignInStatus};

use super::modal_overlay::{FormDialog, form_dialog};
use crate::atoms::{
    ActionHandler, ButtonKind, FocusWire, action_press, action_press_if, button, edit_action,
    muted_text, steady_scrollbar_frame, tab_reachable, text_action, text_input,
};
use crate::copy;
use crate::element_ids::{
    ACCOUNT_BIND_PREFIXES_ID, ACCOUNT_CANCEL_ID, ACCOUNT_CLEAR_PREFIXES_ID,
    ACCOUNT_CONNECT_SELECTOR, ACCOUNT_CONNECT_TRACKER_ID, ACCOUNT_DEPLOYMENT_ID, ACCOUNT_KIND_ID,
    ACCOUNT_OPEN_ID, ACCOUNT_PAGE_CONTENT_ID, ACCOUNT_PAGE_ID, ACCOUNT_REMOVE_REMAINING_ID,
    ACCOUNT_SCOPE_ID, ACCOUNT_SIGN_IN_CANCEL_ID, ACCOUNT_SIGN_IN_CODE_SELECTOR,
    ACCOUNT_SIGN_IN_COPY_ID, ACCOUNT_SIGN_IN_NOTE_SELECTOR, ACCOUNT_SIGN_IN_OPEN_ID,
    ACCOUNT_SIGN_IN_SELECTOR, ACCOUNT_SUBMIT_ID, ACCOUNT_TOKEN_KIND_ID,
    ACCOUNT_TRACKERS_EMPTY_SELECTOR, account_field_id, account_tab_id,
};
use crate::model::{
    ACCOUNT_TABS, AccountAction, AccountField, AccountForm, AccountMenu, AccountTab, DEPLOYMENTS,
    IntegrationKind, SCOPES, SIGN_IN_KINDS, SignInAvailability, TOKEN_KINDS, account_tab_text,
    deployment_text, scope_text, sign_in_descriptor, sign_in_line, token_kind_text,
};
use crate::molecules::{
    DeviceCodeActions, DeviceCodeIds, RowHeading, SelectState, device_code_panel, empty_state,
    explained_input, explained_select_row, filter_tabs, settings_group,
};
use crate::theme;

const SIGN_IN_CODE_IDS: DeviceCodeIds = DeviceCodeIds {
    code_selector: ACCOUNT_SIGN_IN_CODE_SELECTOR,
    open: ACCOUNT_SIGN_IN_OPEN_ID,
    copy: ACCOUNT_SIGN_IN_COPY_ID,
    cancel: ACCOUNT_SIGN_IN_CANCEL_ID,
};

fn field_row(
    form: &AccountForm,
    field: AccountField,
    on_action: &ActionHandler<AccountAction>,
) -> Div {
    let initial = if form.editing().is_some() {
        Some(AccountField::Token)
    } else {
        form.asked_fields().next()
    };
    let id = account_field_id(field.label());
    let input = text_input(
        id.clone(),
        form.text(field),
        field_placeholder(form, field),
        edit_action(on_action, move |text| AccountAction::Edit(field, text)),
    )
    .multiline_when(field.multiline(), theme::TRUSTED_ROOT_MIN_HEIGHT_PX)
    .autofocus(initial == Some(field))
    .readonly(field == AccountField::BaseUrl && form.editing().is_some())
    .on_enter_action(on_action, enter_action(field));
    let about = copy::account_field_about(field);
    let key = account_field_id(field.label());
    if field.masked() {
        let secret = crate::molecules::secret_input(id, form.text(field), input);
        explained_input(&key, field.label(), about, secret)
    } else {
        explained_input(&key, field.label(), about, input)
    }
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
    layout::column(layout::NORMAL)
        .child(field_row(form, AccountField::Prefixes, on_action))
        .child(muted_text(copy::ACCOUNT_PREFIXES_HINT))
        .child(
            layout::row(layout::LOOSE)
                .child(text_action(
                    ACCOUNT_BIND_PREFIXES_ID,
                    copy::ACCOUNT_BIND_PREFIXES,
                    action_press(on_action, AccountAction::BindPrefixes),
                ))
                .child(text_action(
                    ACCOUNT_CLEAR_PREFIXES_ID,
                    copy::ACCOUNT_CLEAR_PREFIXES,
                    action_press(on_action, AccountAction::ClearPrefixes),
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
        .gap_3()
        .child(muted_text(copy::ACCOUNT_SIGN_IN_HELP));
    let Some(status) = status else {
        let note = choices
            .iter()
            .all(|(_, availability)| *availability == SignInAvailability::NotConfigured)
            .then(|| muted_text(copy::ACCOUNT_SIGN_IN_NOT_CONFIGURED));
        let buttons = choices.into_iter().filter_map(|(kind, availability)| {
            let (label, id) = sign_in_descriptor(kind)?;
            let press =
                action_press_if(availability.startable(), on_action, AccountAction::SignIn(kind));
            Some(tab_reachable(button(ButtonKind::Secondary, id, label, press)))
        });
        return panel
            .child(explained_select_row(
                ACCOUNT_SCOPE_ID,
                RowHeading::new(copy::ACCOUNT_SCOPE, &copy::ABOUT_ACCOUNT_SCOPE),
                form.scope_label(),
                SelectState { open: form.menu() == Some(AccountMenu::Scope), enabled: true },
                |open| menu_action(open, AccountMenu::Scope),
                SCOPES
                    .iter()
                    .map(|scope| (scope_text(*scope), AccountAction::PickScope(*scope)))
                    .collect(),
                on_action,
            ))
            .children(note)
            .child(layout::row(layout::LOOSE).children(buttons));
    };
    let actions = DeviceCodeActions {
        open: action_press_if(
            status.verification_url.is_some(),
            on_action,
            AccountAction::OpenVerification,
        ),
        copy: action_press_if(status.user_code.is_some(), on_action, AccountAction::CopyCode),
        cancel: action_press(on_action, AccountAction::CancelSignIn),
    };
    panel
        .children(sign_in_line(status.state).map(|line| {
            div()
                .debug_selector(|| ACCOUNT_SIGN_IN_NOTE_SELECTOR.to_owned())
                .child(muted_text(line))
        }))
        .child(device_code_panel(
            &SIGN_IN_CODE_IDS,
            status.user_code.as_deref(),
            status.expires_in_seconds,
            actions,
        ))
}

fn connection_form(
    form: &AccountForm,
    prefix_actions: bool,
    on_action: &ActionHandler<AccountAction>,
) -> Div {
    let tracker = form.integration().is_tracker();
    let provider = !tracker;
    let editing = form.editing().is_some();
    let kind = (!editing).then(|| {
        explained_select_row(
            ACCOUNT_KIND_ID,
            RowHeading::new(
                if tracker { copy::ACCOUNT_SOURCE } else { copy::ACCOUNT_PROVIDER },
                &copy::ABOUT_ACCOUNT_KIND,
            ),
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
        explained_select_row(
            ACCOUNT_DEPLOYMENT_ID,
            RowHeading::new(copy::ACCOUNT_HOSTING, &copy::ABOUT_ACCOUNT_HOSTING),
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
        explained_select_row(
            ACCOUNT_TOKEN_KIND_ID,
            RowHeading::new(copy::ACCOUNT_TOKEN_KIND, &copy::ABOUT_ACCOUNT_TOKEN_KIND),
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
    let help = match form.integration() {
        IntegrationKind::YouTrack | IntegrationKind::Jira => copy::ACCOUNT_TRACKER_TOKEN_HELP,
        IntegrationKind::GitHub | IntegrationKind::GitLab => copy::ACCOUNT_TOKEN_HELP,
        IntegrationKind::Forgejo => copy::ACCOUNT_FORGEJO_TOKEN_HELP,
    };
    layout::column(layout::NORMAL)
        .children(kind)
        .children(hosting)
        .children(token_kind)
        .children(form.asked_fields().map(|field| field_row(form, field, on_action)))
        .child(muted_text(help))
        .children(prefixes)
}

pub type ProviderSignIn<'a> = (Option<&'a ProviderSignInStatus>, SignInChoices, &'a ScrollHandle);

fn provider_pages(
    form: &AccountForm,
    (status, choices, scroll): ProviderSignIn<'_>,
    prefix_actions: bool,
    on_action: &ActionHandler<AccountAction>,
) -> Div {
    let tabs = filter_tabs(
        ACCOUNT_TABS,
        |tab| tab == form.tab(),
        account_tab_id,
        account_tab_text,
        on_action,
        AccountAction::PickTab,
        &[],
    )
    .map(|tab| tab_reachable(tab).flex_1().justify_center());
    let page = match form.tab() {
        AccountTab::SignIn => sign_in_panel(form, status, choices, on_action),
        AccountTab::Token => connection_form(form, prefix_actions, on_action),
    };
    let scroller = div().id(ACCOUNT_PAGE_CONTENT_ID).flex().flex_col().child(page);
    v_flex().child(layout::row(layout::COMPACT).children(tabs)).child(
        v_flex().h(px(theme::ACCOUNT_PAGE_HEIGHT_PX)).child(steady_scrollbar_frame(
            ACCOUNT_PAGE_ID,
            scroll,
            scroller,
        )),
    )
}

pub fn account_dialog(
    form: &AccountForm,
    sign_in: Option<ProviderSignIn<'_>>,
    prefix_actions: bool,
    focus: &FocusHandle,
    on_action: &ActionHandler<AccountAction>,
) -> AnyElement {
    let tracker = form.integration().is_tracker();
    let editing = form.editing().is_some();
    let title = match (editing, tracker) {
        (true, _) => copy::ACCOUNT_EDIT_TRACKER,
        (false, true) => copy::ACCOUNT_CONNECT_TRACKER,
        (false, false) => copy::ACCOUNT_CONNECT,
    };
    let submit_label = match (editing, form.text(AccountField::Token).trim().is_empty()) {
        (true, true) => copy::ACCOUNT_SAVE_EDIT,
        (true, false) => copy::ACCOUNT_REPLACE_TOKEN,
        (false, _) => copy::ACCOUNT_CONNECT_SUBMIT,
    };
    let token_page = sign_in.is_none() || form.tab() == AccountTab::Token;
    let body = match sign_in.filter(|_| !tracker) {
        Some(sign_in) => provider_pages(form, sign_in, prefix_actions, on_action),
        None => v_flex().child(connection_form(form, prefix_actions, on_action)),
    };
    form_dialog(
        FormDialog {
            selector: ACCOUNT_CONNECT_SELECTOR,
            title,
            body,
            cancel: button(
                ButtonKind::Secondary,
                ACCOUNT_CANCEL_ID,
                copy::CANCEL,
                action_press(on_action, AccountAction::Close),
            ),
            submit: button(
                ButtonKind::Primary,
                ACCOUNT_SUBMIT_ID,
                submit_label,
                action_press(on_action, AccountAction::Submit),
            )
            .when(!(tracker || token_page), Styled::hidden),
        },
        focus,
        on_action,
        AccountAction::Close,
    )
}

fn open_button(
    id: &'static str,
    label: &'static str,
    kind: IntegrationKind,
    (focus, cx): FocusWire,
    on_action: &ActionHandler<AccountAction>,
) -> AnyElement {
    let open = action_press(on_action, AccountAction::PickKind(kind));
    focus.wrap_static(button(ButtonKind::Primary, id, label, open), id, cx).into_any_element()
}

pub fn account_connect(
    connected: impl IntoIterator<Item = AnyElement>,
    focus: FocusWire,
    on_action: &ActionHandler<AccountAction>,
) -> Div {
    let add = open_button(
        ACCOUNT_OPEN_ID,
        copy::ACCOUNT_CONNECT,
        IntegrationKind::GitHub,
        focus,
        on_action,
    );
    settings_group(
        copy::ACCOUNT_CONNECTED_TITLE,
        Some(copy::ACCOUNT_CARD_DESCRIPTION.into()),
        Some(add),
        connected,
    )
}

pub fn tracker_empty_line() -> Div {
    empty_state(copy::ACCOUNT_TRACKERS_EMPTY, None, ACCOUNT_TRACKERS_EMPTY_SELECTOR)
}

pub fn tracker_connect(
    rows: impl IntoIterator<Item = AnyElement>,
    remaining: bool,
    focus: FocusWire,
    on_action: &ActionHandler<AccountAction>,
) -> Div {
    let add = open_button(
        ACCOUNT_CONNECT_TRACKER_ID,
        copy::ACCOUNT_CONNECT_TRACKER,
        IntegrationKind::YouTrack,
        focus,
        on_action,
    );
    let remaining = remaining.then(|| {
        text_action(
            ACCOUNT_REMOVE_REMAINING_ID,
            copy::ACCOUNT_REMOVE_REMAINING,
            action_press(on_action, AccountAction::RemoveRemaining),
        )
        .into_any_element()
    });
    settings_group(
        copy::ACCOUNT_TRACKERS_TITLE,
        Some(copy::ACCOUNT_TRACKERS_DESCRIPTION.into()),
        Some(add),
        rows.into_iter().chain(remaining),
    )
}
