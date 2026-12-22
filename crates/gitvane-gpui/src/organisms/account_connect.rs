use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, deferred, div, px};
use gpui_base::v_flex;
use shared_types::provider::{ProviderKind, ProviderSignInStatus};
use std::rc::Rc;

use crate::atoms::{
    ActionHandler, ButtonKind, FocusWire, ScrollRegion, action_click, button, dialog_actions,
    dialog_panel, edit_action, muted_text, press, press_if, section_title, text_action, text_input,
};
use crate::copy;
use crate::element_ids::{
    ACCOUNT_BIND_PREFIXES_ID, ACCOUNT_BODY_ID, ACCOUNT_CANCEL_ID, ACCOUNT_CLEAR_PREFIXES_ID,
    ACCOUNT_CONNECT_SELECTOR, ACCOUNT_CONNECT_TRACKER_ID, ACCOUNT_DEPLOYMENT_ID, ACCOUNT_KIND_ID,
    ACCOUNT_OPEN_ID, ACCOUNT_REMOVE_REMAINING_ID, ACCOUNT_SCOPE_ID, ACCOUNT_SIGN_IN_CANCEL_ID,
    ACCOUNT_SIGN_IN_CODE_SELECTOR, ACCOUNT_SIGN_IN_COPY_ID, ACCOUNT_SIGN_IN_NOTE_SELECTOR,
    ACCOUNT_SIGN_IN_OPEN_ID, ACCOUNT_SIGN_IN_SELECTOR, ACCOUNT_SUBMIT_ID, ACCOUNT_TOKEN_KIND_ID,
    ACCOUNT_TRACKERS_EMPTY_SELECTOR, account_field_id,
};
use crate::model::{
    AccountAction, AccountField, AccountForm, AccountMenu, DEPLOYMENTS, IntegrationKind,
    SIGN_IN_KINDS, SignInAvailability, TOKEN_KINDS, deployment_text, sign_in_descriptor,
    sign_in_line, token_kind_text,
};
use crate::molecules::{
    DeviceCodeActions, DeviceCodeIds, FocusTrap, SelectState, cycle_row, device_code_panel,
    dismissable_overlay, empty_state, labeled_input, select_row, settings_group,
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
        Some(&AccountField::Token)
    } else {
        form.integration().fields().first()
    };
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
        .autofocus(initial == Some(&field))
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
    layout::column(layout::NORMAL)
        .child(field_row(form, AccountField::Prefixes, on_action))
        .child(muted_text(copy::ACCOUNT_PREFIXES_HINT))
        .child(
            layout::row(layout::LOOSE)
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
            let (label, id) = sign_in_descriptor(kind);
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
            .child(layout::row(layout::LOOSE).children(buttons));
    };
    let actions = DeviceCodeActions {
        open: press_if(
            status.verification_url.is_some(),
            action_click(on_action, AccountAction::OpenVerification),
        ),
        copy: press_if(
            status.user_code.is_some(),
            action_click(on_action, AccountAction::CopyCode),
        ),
        cancel: press(action_click(on_action, AccountAction::CancelSignIn)),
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
    let help = if tracker { copy::ACCOUNT_TRACKER_TOKEN_HELP } else { copy::ACCOUNT_TOKEN_HELP };
    layout::column(layout::NORMAL)
        .children(kind)
        .children(hosting)
        .children(token_kind)
        .children(
            form.integration().fields().iter().map(|field| field_row(form, *field, on_action)),
        )
        .child(muted_text(help))
        .children(prefixes)
}

pub fn account_dialog(
    form: &AccountForm,
    sign_in: Option<(Option<&ProviderSignInStatus>, SignInChoices)>,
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
    let sign_in = sign_in
        .filter(|_| !tracker)
        .map(|(status, choices)| sign_in_panel(form, status, choices, on_action));
    let panel = dialog_panel(theme::palette().border)
        .debug_selector(|| ACCOUNT_CONNECT_SELECTOR.to_owned())
        .w(px(theme::ACCOUNT_DIALOG_WIDTH_PX))
        .max_h_full()
        .overflow_hidden()
        .child(section_title(title))
        .child(
            v_flex()
                .gap_3()
                .min_h_0()
                .max_h(px(theme::ACCOUNT_DIALOG_BODY_MAX_HEIGHT_PX))
                .scroll_y_fit(ACCOUNT_BODY_ID)
                .children(sign_in)
                .child(connection_form(form, prefix_actions, on_action)),
        )
        .child(dialog_actions(
            button(
                ButtonKind::Secondary,
                ACCOUNT_CANCEL_ID,
                copy::CANCEL,
                press(action_click(on_action, AccountAction::Close)),
            ),
            button(
                ButtonKind::Primary,
                ACCOUNT_SUBMIT_ID,
                submit_label,
                press(action_click(on_action, AccountAction::Submit)),
            ),
        ));
    let (dismiss, escape) = (Rc::clone(on_action), Rc::clone(on_action));
    deferred(
        dismissable_overlay(panel, move |_, _, cx| dismiss(AccountAction::Close, cx))
            .bg(theme::MODAL_SCRIM.rgba())
            .trap_focus(focus)
            .on_escape(move |_, _, cx| escape(AccountAction::Close, cx)),
    )
    .with_priority(theme::MODAL_SHELL_PRIORITY)
    .into_any_element()
}

fn open_button(
    id: &'static str,
    label: &'static str,
    kind: IntegrationKind,
    (focus, cx): FocusWire,
    on_action: &ActionHandler<AccountAction>,
) -> AnyElement {
    let open = press(action_click(on_action, AccountAction::PickKind(kind)));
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
            press(action_click(on_action, AccountAction::RemoveRemaining)),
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
