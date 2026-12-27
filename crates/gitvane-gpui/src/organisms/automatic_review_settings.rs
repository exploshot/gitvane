use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px};
use shared_types::RepositoryAgentChoice;
use shared_types::automatic_review::ReviewStrictness;

use crate::atoms::{
    ActionHandler, action_click, action_press, action_press_if, info_hint, muted_text, press_if,
    pressable, stepper, tab_pill, text_action, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    AUTOMATIC_REVIEW_ABOUT_ID, AUTOMATIC_REVIEW_ACCOUNT_ID, AUTOMATIC_REVIEW_DEFAULT_ID,
    AUTOMATIC_REVIEW_FORGET_ID, AUTOMATIC_REVIEW_LIMIT_ID, AUTOMATIC_REVIEW_MODEL_ID,
    AUTOMATIC_REVIEW_OWN_ID, AUTOMATIC_REVIEW_REQUESTED_ID, AUTOMATIC_REVIEW_STRICTNESS_ID,
    choice_id,
};
use crate::model::{
    ReviewSettingsAction, ReviewSettingsForm, ReviewSettingsLoad, ReviewSettingsScope,
    account_name, review_cost_line,
};
use crate::molecules::content_layout as layout;
use crate::molecules::{
    DropdownAlign, SelectState, SettingRowMeta, explained_group, select_control, setting_row_frame,
};
use crate::theme::{self, ThemeStyle};

const STRICTNESS: [ReviewStrictness; 3] =
    [ReviewStrictness::LikelyBugs, ReviewStrictness::Design, ReviewStrictness::Style];

fn row(
    id: &'static str,
    label: &'static str,
    help: impl Into<SharedString>,
    about: &'static copy::About,
    stacked: bool,
    control: impl IntoElement,
) -> AnyElement {
    setting_row_frame(
        id.to_owned(),
        SettingRowMeta {
            label: label.into(),
            help: help.into(),
            about,
            tag: None,
            modified: false,
            stacked,
        },
        control.into_any_element(),
        None,
    )
    .into_any_element()
}

fn switch(
    id: &'static str,
    on: bool,
    enabled: bool,
    action: ReviewSettingsAction,
    on_action: &ActionHandler<ReviewSettingsAction>,
) -> Div {
    div().child(toggle(id, on, action_press_if(enabled, on_action, action)))
}

fn strictness_control(
    load: &ReviewSettingsLoad,
    on_action: &ActionHandler<ReviewSettingsAction>,
) -> Div {
    let current = load.effective().strictness;
    layout::wrap(layout::NORMAL).children(STRICTNESS.into_iter().enumerate().map(
        |(index, strictness)| {
            pressable(
                tab_pill(
                    div().type_primary().child(copy::strictness_label(strictness)),
                    strictness == current,
                ),
                choice_id(AUTOMATIC_REVIEW_STRICTNESS_ID, index),
                press_if(
                    load.editable(),
                    action_click(on_action, ReviewSettingsAction::Strictness(strictness)),
                ),
            )
        },
    ))
}

fn account_control(
    form: &ReviewSettingsForm,
    load: &ReviewSettingsLoad,
    on_action: &ActionHandler<ReviewSettingsAction>,
) -> Div {
    let value = match &load.effective().account {
        Some(id) => account_name(&load.accounts, id),
        None => copy::RUN_ACCOUNT_AUTOMATIC,
    };
    let automatic = (copy::RUN_ACCOUNT_AUTOMATIC.to_owned(), ReviewSettingsAction::Account(None));
    let choices = load.accounts.iter().map(|account| {
        (account.name.clone(), ReviewSettingsAction::Account(Some(account.id.clone())))
    });
    select_control(
        AUTOMATIC_REVIEW_ACCOUNT_ID,
        value.to_owned(),
        SelectState { open: form.account_menu(), enabled: load.editable() },
        ReviewSettingsAction::AccountMenu,
        std::iter::once(automatic).chain(choices).collect(),
        DropdownAlign::End,
        on_action,
    )
    .w(px(theme::SETTINGS_CONTROL_WIDTH_PX))
}

fn model_control(
    form: &ReviewSettingsForm,
    load: &ReviewSettingsLoad,
    on_action: &ActionHandler<ReviewSettingsAction>,
) -> Div {
    let typed = Rc::clone(on_action);
    let editable = load.editable();
    let field = text_input(
        AUTOMATIC_REVIEW_MODEL_ID,
        form.model_text(),
        copy::REVIEW_MODEL_PLACEHOLDER,
        move |text, _, cx| {
            if editable {
                typed(ReviewSettingsAction::TypeModel(text), cx);
            }
        },
    )
    .readonly(!editable)
    .on_enter_action(on_action, ReviewSettingsAction::CommitModel);
    div().w_full().child(field)
}

fn limit_control(
    load: &ReviewSettingsLoad,
    on_action: &ActionHandler<ReviewSettingsAction>,
) -> Div {
    let step =
        |up| press_if(load.editable(), action_click(on_action, ReviewSettingsAction::Limit { up }));
    stepper(
        AUTOMATIC_REVIEW_LIMIT_ID,
        div().child(load.effective().daily_limit.to_string()),
        None,
        (step(false), step(true)),
    )
}

fn choice_note(scope: ReviewSettingsScope) -> Option<&'static str> {
    match scope {
        ReviewSettingsScope::Repository { choice: None } => Some(copy::REVIEW_CHOICE_MISSING),
        ReviewSettingsScope::Repository { choice: Some(RepositoryAgentChoice::NotAllowed) } => {
            Some(copy::REVIEW_CHOICE_NOT_ALLOWED)
        }
        ReviewSettingsScope::Repository {
            choice: Some(RepositoryAgentChoice::OnThisComputer | RepositoryAgentChoice::InMicroVm),
        }
        | ReviewSettingsScope::Defaults => None,
    }
}

pub fn automatic_review_settings_group(
    form: &ReviewSettingsForm,
    on_action: &ActionHandler<ReviewSettingsAction>,
) -> Option<Div> {
    let load = form.load()?;
    let settings = load.effective();
    let editable = load.editable();
    let repository = matches!(load.scope, ReviewSettingsScope::Repository { .. });
    let note =
        choice_note(load.scope).map(|line| div().py_3().child(muted_text(line)).into_any_element());
    let use_default = repository.then(|| {
        let inherited = load.own.is_none();
        row(
            AUTOMATIC_REVIEW_DEFAULT_ID,
            copy::REVIEW_USE_DEFAULT,
            copy::REVIEW_USE_DEFAULT_HELP,
            &copy::ABOUT_REVIEW_USE_DEFAULT,
            false,
            switch(
                AUTOMATIC_REVIEW_DEFAULT_ID,
                inherited,
                true,
                ReviewSettingsAction::UseDefault(!inherited),
                on_action,
            ),
        )
    });
    let forget = repository.then(|| {
        row(
            AUTOMATIC_REVIEW_FORGET_ID,
            copy::REVIEW_FORGET,
            copy::REVIEW_FORGET_HELP,
            &copy::ABOUT_REVIEW_HIDDEN_KINDS,
            false,
            text_action(
                AUTOMATIC_REVIEW_FORGET_ID,
                copy::REVIEW_FORGET_ACTION,
                action_press(on_action, ReviewSettingsAction::ForgetMuted),
            ),
        )
    });
    let rows = [
        row(
            AUTOMATIC_REVIEW_REQUESTED_ID,
            copy::REVIEW_PREPARE_REQUESTED,
            copy::REVIEW_PREPARE_REQUESTED_HELP,
            &copy::ABOUT_REVIEW_REQUESTED,
            false,
            switch(
                AUTOMATIC_REVIEW_REQUESTED_ID,
                settings.prepare_requested,
                editable,
                ReviewSettingsAction::PrepareRequested(!settings.prepare_requested),
                on_action,
            ),
        ),
        row(
            AUTOMATIC_REVIEW_OWN_ID,
            copy::REVIEW_CHECK_OWN,
            format!(
                "{} {}",
                copy::REVIEW_CHECK_OWN_HELP,
                review_cost_line(settings, &load.accounts)
            ),
            &copy::ABOUT_REVIEW_OWN,
            false,
            switch(
                AUTOMATIC_REVIEW_OWN_ID,
                settings.check_own,
                editable,
                ReviewSettingsAction::CheckOwn(!settings.check_own),
                on_action,
            ),
        ),
        row(
            AUTOMATIC_REVIEW_STRICTNESS_ID,
            copy::REVIEW_STRICTNESS,
            copy::REVIEW_STRICTNESS_HELP,
            &copy::ABOUT_REVIEW_STRICTNESS,
            false,
            strictness_control(load, on_action),
        ),
        row(
            AUTOMATIC_REVIEW_ACCOUNT_ID,
            copy::REVIEW_ACCOUNT,
            copy::REVIEW_ACCOUNT_HELP,
            &copy::ABOUT_REVIEW_ACCOUNT,
            false,
            account_control(form, load, on_action),
        ),
        row(
            AUTOMATIC_REVIEW_MODEL_ID,
            copy::REVIEW_MODEL,
            copy::REVIEW_MODEL_HELP,
            &copy::ABOUT_REVIEW_MODEL,
            true,
            model_control(form, load, on_action),
        ),
        row(
            AUTOMATIC_REVIEW_LIMIT_ID,
            copy::REVIEW_DAILY_LIMIT,
            copy::REVIEW_DAILY_LIMIT_HELP,
            &copy::ABOUT_REVIEW_DAILY_LIMIT,
            false,
            limit_control(load, on_action),
        ),
    ];
    let about = info_hint(
        AUTOMATIC_REVIEW_ABOUT_ID,
        copy::REVIEW_SETTINGS_GROUP,
        copy::REVIEW_SETTINGS_ABOUT,
    );
    Some(explained_group(
        copy::REVIEW_SETTINGS_GROUP,
        Some(about.into_any_element()),
        Some(SharedString::from(copy::REVIEW_SETTINGS_SHARED)),
        None,
        note.into_iter().chain(use_default).chain(rows).chain(forget),
    ))
}
