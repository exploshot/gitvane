use crate::molecules::content_layout as layout;
use git_engine::AgentWorktreeHoldings;
use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, rgb};
use gpui_base::v_flex;
use shared_types::RepositoryAgentChoice;
use workspace_runtime::agent_runs::KeptRow;
use workspace_runtime::tool_permissions::{ToolGroup, ToolPermission};

use crate::atoms::{
    ActionHandler, action_click, action_press, action_press_if, back_action, info_hint, meta_text,
    muted_text, press, text_action, toggle,
};
use crate::copy;
use crate::element_ids::{
    AGENT_ACCESS_DOCS_ID, AGENT_ACCESS_SETTINGS_ID_IN_MICRO_VM,
    AGENT_ACCESS_SETTINGS_ID_NOT_ALLOWED, AGENT_ACCESS_SETTINGS_ID_ON_THIS_COMPUTER,
    AGENT_TOOLS_ABOUT_ID, REPO_SETTINGS_CLOSE_ID, REPO_SETTINGS_NOTICE_SELECTOR,
    REPO_SETTINGS_PANEL_SELECTOR, agent_tool_group_id, agent_tool_permission_id,
    repo_settings_action_id, repo_settings_row_id, repo_settings_tab_id,
};
use crate::model::{
    AgentAccessSettingsBody, ManagementConfirmation, RepositorySettingsAction,
    RepositorySettingsBody, RepositorySettingsModel, RepositorySettingsRow, RepositorySettingsTab,
    run_started_label,
};
use crate::molecules::{
    Segment, SettingRowMeta, action_row_with_label, empty_state, explained_group,
    explained_radio_row, explained_title, segmented_control, setting_row_frame, settings_group,
    settings_groups,
};
use crate::organisms::{
    AccessListing, SettingsPageHeader, access_confirmation, repository_access_group, scrim_modal,
    settings_nav_list, settings_page, settings_shell, settings_tree_frame, settings_tree_row,
    tracker_empty_line,
};
use crate::theme;

pub type RepositorySettingsHandler = ActionHandler<RepositorySettingsAction>;

fn tree(active: RepositorySettingsTab, on_action: &RepositorySettingsHandler) -> Div {
    let rows = RepositorySettingsTab::ALL.map(|tab| {
        let row = settings_tree_row(
            repo_settings_tab_id(tab.slug()),
            tab.label(),
            active == tab,
            None,
            action_press(on_action, RepositorySettingsAction::Select(tab)),
        );
        (active == tab, row.into_any_element())
    });
    settings_tree_frame()
        .child(settings_nav_list([(copy::REPO_SETTINGS_NAV_CAPTION, rows.into_iter().collect())]))
}

fn row(index: usize, entry: &RepositorySettingsRow, on_action: &RepositorySettingsHandler) -> Div {
    let valued = entry.actions.is_empty() && entry.toggled.is_none();
    let control = if valued {
        muted_text(entry.detail.clone()).into_any_element()
    } else {
        layout::inline(layout::LOOSE)
            .children(entry.actions.iter().map(|(action, label)| {
                let id = repo_settings_action_id(index, label);
                let click = action_click(on_action, action.clone());
                match entry.toggled {
                    Some(on) => toggle(id, on, press(click)).into_any_element(),
                    None => text_action(id, *label, press(click)).into_any_element(),
                }
            }))
            .into_any_element()
    };
    let help = if valued { String::new() } else { entry.detail.clone() };
    setting_row_frame(
        repo_settings_row_id(index),
        SettingRowMeta {
            label: entry.label.clone().into(),
            help: help.into(),
            about: entry.about,
            tag: None,
            modified: false,
            stacked: false,
        },
        control,
        None,
    )
}

pub fn tracker_group(
    rows: &[RepositorySettingsRow],
    first_index: usize,
    on_action: &RepositorySettingsHandler,
) -> Vec<AnyElement> {
    if rows.is_empty() {
        return vec![tracker_empty_line().into_any_element()];
    }
    (first_index..)
        .zip(rows)
        .map(|(index, entry)| row(index, entry, on_action).into_any_element())
        .collect()
}

pub fn lfs_address_group(
    entry: &RepositorySettingsRow,
    index: usize,
    on_action: &RepositorySettingsHandler,
) -> Div {
    let rows = [row(index, entry, on_action).into_any_element()];
    settings_group(copy::REPO_SETTINGS_GROUP_LFS, None, None, rows)
}

const AGENT_ACCESS_OPTIONS: [AgentChoiceRow; 3] = [
    AgentChoiceRow {
        id: AGENT_ACCESS_SETTINGS_ID_ON_THIS_COMPUTER,
        label: copy::AGENT_ACCESS_ON_THIS_COMPUTER_LABEL,
        line: None,
        warning: Some(copy::AGENT_ACCESS_ON_THIS_COMPUTER_WARNING),
        about: &copy::ABOUT_AGENT_ON_THIS_COMPUTER,
        choice: RepositoryAgentChoice::OnThisComputer,
    },
    AgentChoiceRow {
        id: AGENT_ACCESS_SETTINGS_ID_IN_MICRO_VM,
        label: copy::AGENT_ACCESS_IN_MICRO_VM_LABEL,
        line: Some(copy::AGENT_ACCESS_IN_MICRO_VM_LINE),
        warning: None,
        about: &copy::ABOUT_AGENT_IN_MICRO_VM,
        choice: RepositoryAgentChoice::InMicroVm,
    },
    AgentChoiceRow {
        id: AGENT_ACCESS_SETTINGS_ID_NOT_ALLOWED,
        label: copy::AGENT_ACCESS_NOT_ALLOWED_LABEL,
        line: None,
        warning: None,
        about: &copy::ABOUT_AGENT_NOT_ALLOWED,
        choice: RepositoryAgentChoice::NotAllowed,
    },
];

struct AgentChoiceRow {
    id: &'static str,
    label: &'static str,
    line: Option<&'static str>,
    warning: Option<&'static str>,
    about: &'static copy::About,
    choice: RepositoryAgentChoice,
}

fn agent_access(body: &AgentAccessSettingsBody, on_action: &RepositorySettingsHandler) -> Div {
    let pending = match (body.loaded, body.current) {
        (false, _) => Some(copy::AGENT_ACCESS_SETTINGS_LOADING),
        (true, None) => Some(copy::AGENT_ACCESS_SETTINGS_NOT_SET),
        (true, Some(_)) => None,
    };
    let help = pending.map(|line| div().py_3().child(muted_text(line)).into_any_element());
    let active_runs = div()
        .py_3()
        .child(muted_text(copy::agent_access_active_run_count(body.active_runs)))
        .into_any_element();
    let options = AGENT_ACCESS_OPTIONS.iter().map(|option| {
        let row = explained_radio_row(
            option.id.into(),
            option.label,
            option.line.map(SharedString::from),
            option.about,
            body.current == Some(option.choice),
            Box::new(action_click(
                on_action,
                RepositorySettingsAction::SetAgentChoice(option.choice),
            )),
        );
        let warning = option.warning.map(|line| {
            div().px_3().child(meta_text(line).text_color(rgb(theme::palette().warning)))
        });
        v_flex().child(row).children(warning).into_any_element()
    });
    let docs = text_action(
        AGENT_ACCESS_DOCS_ID,
        copy::AGENT_ACCESS_DOCS_LINK,
        action_press(on_action, RepositorySettingsAction::OpenAgentsDocs),
    );
    settings_group(
        RepositorySettingsTab::Agents.group_title(),
        None,
        Some(docs.into_any_element()),
        help.into_iter().chain([active_runs]).chain(options),
    )
}

const AGENT_NOTES_KEY: &str = "notes";

fn tool_row(
    group: ToolGroup,
    body: &AgentAccessSettingsBody,
    on_action: &RepositorySettingsHandler,
) -> Div {
    let (label, help) = copy::agent_tool_group(group);
    let current = body
        .tools
        .as_ref()
        .and_then(|tools| tools.permissions.iter().find(|(shown, _)| *shown == group))
        .and_then(|(_, permission)| *permission);
    let segments = ToolPermission::ALL
        .into_iter()
        .map(|permission| Segment {
            id: agent_tool_permission_id(group.key(), permission.key()),
            label: copy::agent_tool_permission(permission).into(),
            active: current == Some(permission),
            focus: None,
            on_click: action_press_if(
                body.tools.is_some() && !body.tools_saving,
                on_action,
                RepositorySettingsAction::SetToolPermission(group, permission),
            ),
        })
        .collect();
    setting_row_frame(
        agent_tool_group_id(group.key()),
        SettingRowMeta {
            label: label.into(),
            help: help.into(),
            about: copy::tool_about(group),
            tag: (body.tools.is_some() && current.is_none()).then_some(copy::AGENT_TOOLS_MIXED),
            modified: false,
            stacked: false,
        },
        segmented_control(segments).into_any_element(),
        None,
    )
}

fn notes_row(body: &AgentAccessSettingsBody, on_action: &RepositorySettingsHandler) -> Div {
    let current = body.tools.as_ref().map(|tools| tools.notes_allowed);
    let segments = [(false, "off"), (true, "on")]
        .into_iter()
        .map(|(allowed, key)| Segment {
            id: agent_tool_permission_id(AGENT_NOTES_KEY, key),
            label: copy::agent_notes_choice(allowed).into(),
            active: current == Some(allowed),
            focus: None,
            on_click: action_press_if(
                body.tools.is_some() && !body.tools_saving,
                on_action,
                RepositorySettingsAction::SetAgentNotes(allowed),
            ),
        })
        .collect();
    setting_row_frame(
        agent_tool_group_id(AGENT_NOTES_KEY),
        SettingRowMeta {
            label: copy::AGENT_NOTES_LABEL.into(),
            help: copy::AGENT_NOTES_HELP.into(),
            about: &copy::ABOUT_AGENT_NOTES,
            tag: None,
            modified: false,
            stacked: false,
        },
        segmented_control(segments).into_any_element(),
        None,
    )
}

fn agent_tools(
    body: &RepositorySettingsBody,
    on_action: &RepositorySettingsHandler,
) -> Option<Div> {
    let RepositorySettingsBody::AgentAccess(body) = body else {
        return None;
    };
    if body.current != Some(RepositoryAgentChoice::InMicroVm) {
        return None;
    }
    let about = info_hint(AGENT_TOOLS_ABOUT_ID, copy::AGENT_TOOLS_GROUP, copy::AGENT_TOOLS_ABOUT);
    Some(explained_group(
        copy::AGENT_TOOLS_GROUP,
        Some(about.into_any_element()),
        None,
        None,
        ToolGroup::ALL
            .map(|group| tool_row(group, body, on_action).into_any_element())
            .into_iter()
            .chain([notes_row(body, on_action).into_any_element()]),
    ))
}

fn section(
    tab: RepositorySettingsTab,
    body: &RepositorySettingsBody,
    on_action: &RepositorySettingsHandler,
) -> Div {
    match body {
        RepositorySettingsBody::Notice(line) => settings_group(
            tab.group_title(),
            None,
            None,
            [empty_state(*line, None, REPO_SETTINGS_NOTICE_SELECTOR).into_any_element()],
        ),
        RepositorySettingsBody::Rows(rows) => settings_group(
            tab.group_title(),
            None,
            None,
            (0..).zip(rows).map(|(index, entry)| row(index, entry, on_action).into_any_element()),
        ),
        RepositorySettingsBody::Access(body) => {
            repository_access_group(body, AccessListing::ThisRepository, on_action)
        }
        RepositorySettingsBody::AgentAccess(body) => agent_access(body, on_action),
    }
}

fn kept_row(loaded_at: i64, row: &KeptRow, on_action: &RepositorySettingsHandler) -> AnyElement {
    let holds = match &row.holds {
        Ok(holds) => copy::kept_holds(*holds),
        Err(reason) => copy::kept_unchecked(reason),
    };
    let age = run_started_label(row.updated_at_ms, loaded_at);
    let held = if row.in_use { Some(copy::KEPT_IN_USE) } else { None };
    let detail: Vec<&str> = [age.as_str(), &holds].into_iter().chain(held).collect();
    let open = RepositorySettingsAction::OpenKept(row.path.clone());
    let mut actions = vec![(open, copy::KEPT_OPEN)];
    if !row.in_use && row.holds.as_ref().is_ok_and(AgentWorktreeHoldings::is_empty) {
        actions.push((RepositorySettingsAction::DiscardKept(row.run_id), copy::KEPT_DISCARD));
    }
    let id = format!("kept-worktree-{}", row.run_id);
    let key = id.clone();
    let path = row.path.display().to_string();
    let label = SharedString::from(path.clone()).into_any_element();
    let label = explained_title(label, &id, path, &copy::ABOUT_ROW_KEPT_RUN).into_any_element();
    action_row_with_label(
        id,
        label,
        &detail.join(copy::DOT_SEPARATOR),
        &actions,
        move |label| SharedString::from(format!("{key}-{label}")),
        on_action,
        true,
    )
    .into_any_element()
}

pub fn agent_kept_group(
    model: &RepositorySettingsModel,
    on_action: &RepositorySettingsHandler,
) -> Option<Div> {
    let (loaded_at, rows) = model.kept.as_ref()?;
    let empty = rows.is_empty().then(|| muted_text(copy::KEPT_EMPTY).into_any_element());
    let listed = rows.iter().map(|row| kept_row(*loaded_at, row, on_action));
    Some(settings_group(copy::KEPT_GROUP, None, None, listed.chain(empty)))
}

pub fn repository_settings_panel(
    tab: RepositorySettingsTab,
    name: Option<SharedString>,
    body: Option<&RepositorySettingsBody>,
    confirmation: Option<ManagementConfirmation>,
    sections: Option<Div>,
    on_action: &RepositorySettingsHandler,
) -> Div {
    let confirmation =
        confirmation.map(|text| scrim_modal(div().child(access_confirmation(text, on_action))));
    let groups = settings_groups(
        body.map(|body| section(tab, body, on_action).into_any_element())
            .into_iter()
            .chain(
                body.and_then(|body| agent_tools(body, on_action))
                    .map(IntoElement::into_any_element),
            )
            .chain(sections.map(IntoElement::into_any_element)),
    );
    let header = SettingsPageHeader {
        about: None,
        breadcrumb: copy::breadcrumb(
            copy::REPO_SETTINGS_TITLE,
            copy::REPO_SETTINGS_NAV_CAPTION,
            tab.label(),
        )
        .into(),
        title: tab.label(),
        description: tab.description(),
    };
    settings_shell(
        copy::REPO_SETTINGS_TITLE,
        name,
        None::<Vec<AnyElement>>,
        back_action(
            REPO_SETTINGS_CLOSE_ID,
            copy::REPO_SETTINGS_CLOSE,
            action_press(on_action, RepositorySettingsAction::Close),
        ),
        tree(tab, on_action),
        settings_page(Some(header), groups, None),
    )
    .debug_selector(|| REPO_SETTINGS_PANEL_SELECTOR.to_owned())
    .children(confirmation)
}
