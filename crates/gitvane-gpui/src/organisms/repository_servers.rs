use crate::organisms::modal;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, SharedString, div};
use workspace_runtime::repository_instructions::SwitchState;
use workspace_runtime::repository_servers::RepositoryServer;

use super::repository_rules::{RulesHandler, about, entry_row, listed};
use crate::atoms::{
    action_click, action_press, edit_action, mono_text, muted_text, press, secondary_button,
    section_title, text_action, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    MCP_ABOUT_ID, MCP_EMPTY_SELECTOR, SERVER_ADD_ID, SERVER_ARGUMENTS_ID, SERVER_CANCEL_ID,
    SERVER_CLOSE_ID, SERVER_CONFIRM_SELECTOR, SERVER_DIALOG_SELECTOR, SERVER_NAME_ID,
    SERVER_SAVE_ID, SERVER_SWITCH_ID, SERVER_TARGET_ID, SERVER_VARIABLES_ID, server_entry_id,
};
use crate::model::{Removal, RulesAction, ServerEditor, ServerField};
use crate::molecules::content_layout as layout;
use crate::molecules::{explained_group, explained_input};
use crate::theme;

fn server_detail(server: &RepositoryServer) -> SharedString {
    let note = match server.state {
        SwitchState::Changed => Some(copy::SERVER_CHANGED.as_str()),
        SwitchState::Missing => Some(copy::SERVER_MISSING.as_str()),
        SwitchState::Refused => Some(copy::COMMON_NOT_USABLE.as_str()),
        SwitchState::On | SwitchState::Off => None,
    };
    let source = if server.from_file {
        copy::SERVER_SOURCE_FILE.as_str()
    } else {
        copy::COMMON_THIS_REPOSITORYS_SETTINGS.as_str()
    };
    let shown = match note {
        Some(note) => note,
        None => source,
    };
    shown.into()
}

fn server_row(server: &RepositoryServer, on_action: &RulesHandler) -> AnyElement {
    let id = |part: &str| SharedString::from(server_entry_id(&server.name, part));
    let on = server.state == SwitchState::On;
    let kept = server.state == SwitchState::Missing;
    let switch = if on || kept {
        RulesAction::SwitchServer(server.name.clone(), false)
    } else {
        RulesAction::ViewServer(server.name.clone())
    };
    let mut controls = Vec::new();
    if server.digest.is_some() || kept {
        controls.push(
            toggle(id("switch"), on || kept, press(action_click(on_action, switch)))
                .into_any_element(),
        );
    }
    if server.digest.is_some() {
        controls.push(
            text_action(
                id("view"),
                copy::COMMON_VIEW,
                action_press(on_action, RulesAction::ViewServer(server.name.clone())),
            )
            .into_any_element(),
        );
    }
    if !server.from_file {
        let edit = action_press(on_action, RulesAction::EditServer(server.name.clone()));
        let removal = RulesAction::Remove(Removal::Server(server.name.clone()));
        controls.push(text_action(id("edit"), copy::COMMON_EDIT, edit).into_any_element());
        controls.push(
            text_action(id("remove"), copy::COMMON_REMOVE, action_press(on_action, removal))
                .into_any_element(),
        );
    }
    entry_row(
        &server.name,
        copy::COMMON_MCP_SERVERS.as_str(),
        server_detail(server),
        (server_entry_id(&server.name, "row"), &copy::SERVER_SWITCH_ABOUT),
        controls,
    )
}

pub(super) fn server_group(servers: &[RepositoryServer], on_action: &RulesHandler) -> Div {
    let add = secondary_button(
        SERVER_ADD_ID,
        copy::SERVER_ADD.as_str(),
        action_click(on_action, RulesAction::AddServer),
    );
    let rows = servers.iter().map(|server| server_row(server, on_action)).collect();
    explained_group(
        copy::COMMON_MCP_SERVERS.as_str(),
        about(MCP_ABOUT_ID, copy::COMMON_MCP_SERVERS, &copy::MCP_ABOUT),
        Some(add.into_any_element()),
        listed(rows, copy::MCP_EMPTY.as_str(), MCP_EMPTY_SELECTOR),
    )
}

fn input(
    id: &'static str,
    text: &str,
    target: ServerField,
    on_action: &RulesHandler,
) -> crate::atoms::TextInput {
    let typed = move |text| RulesAction::TypeServer(target, text);
    text_input(id, text, "", edit_action(on_action, typed))
}

pub(super) fn server_dialog(
    editor: &ServerEditor,
    focus: &FocusHandle,
    on_action: &RulesHandler,
) -> AnyElement {
    let name = (!editor.existing).then(|| {
        explained_input(
            SERVER_NAME_ID,
            copy::COMMON_NAME,
            &copy::SERVER_NAME_ABOUT,
            input(SERVER_NAME_ID, &editor.name, ServerField::Name, on_action).autofocus(true),
        )
    });
    let arguments =
        input(SERVER_ARGUMENTS_ID, &editor.arguments, ServerField::Arguments, on_action)
            .multiline(theme::COMPOSER_DESCRIPTION_MIN_HEIGHT_PX);
    let body = layout::column(layout::NORMAL)
        .children(name)
        .child(explained_input(
            SERVER_TARGET_ID,
            copy::SERVER_TARGET,
            &copy::SERVER_TARGET_ABOUT,
            input(SERVER_TARGET_ID, &editor.target, ServerField::Target, on_action),
        ))
        .child(explained_input(
            SERVER_ARGUMENTS_ID,
            copy::SERVER_ARGUMENTS,
            &copy::SERVER_ARGUMENTS_ABOUT,
            arguments,
        ))
        .child(explained_input(
            SERVER_VARIABLES_ID,
            copy::SERVER_VARIABLES_FIELD,
            &copy::SERVER_VARIABLES_ABOUT,
            input(SERVER_VARIABLES_ID, &editor.variables, ServerField::Variables, on_action),
        ));
    modal(SERVER_DIALOG_SELECTOR, focus)
        .title(if editor.existing { copy::SERVER_EDIT_TITLE } else { copy::SERVER_NEW_TITLE })
        .body(body)
        .cancel(
            on_action,
            [SERVER_CANCEL_ID, copy::COMMON_CANCEL.as_str()],
            RulesAction::Dismiss,
            secondary_button(
                SERVER_SAVE_ID,
                copy::SERVER_SAVE,
                action_click(on_action, RulesAction::SaveServer),
            ),
        )
        .show()
}

pub(super) fn server_confirm(
    server: &RepositoryServer,
    focus: &FocusHandle,
    on_action: &RulesHandler,
) -> AnyElement {
    let on = server.state == SwitchState::On;
    let label = if on { copy::COMMON_SWITCH_OFF } else { copy::COMMON_SWITCH_ON };
    let shown = server.launch.as_ref().map(|launch| {
        let warning = if launch.is_address() {
            copy::COMMON_AGENT_DATA_WARNING
        } else {
            copy::COMMON_SERVER_WARNING
        };
        let variables = (!launch.variables.is_empty())
            .then(|| muted_text(copy::server_variables_line(launch.variables.join(" "))));
        layout::column(layout::NORMAL)
            .child(mono_text(launch.shown(), theme::palette().text))
            .children(variables)
            .child(div().child(warning))
            .child(div().child(copy::COMMON_SERVER_TOOLS_WARNING))
    });
    modal(SERVER_CONFIRM_SELECTOR, focus)
        .title(copy::SERVER_CONFIRM_TITLE)
        .body(div().flex().flex_col().child(section_title(server.name.clone())).children(shown))
        .cancel(
            on_action,
            [SERVER_CLOSE_ID, copy::COMMON_CLOSE.as_str()],
            RulesAction::Dismiss,
            secondary_button(
                SERVER_SWITCH_ID,
                label,
                action_click(on_action, RulesAction::SwitchServer(server.name.clone(), !on)),
            ),
        )
        .show()
}
