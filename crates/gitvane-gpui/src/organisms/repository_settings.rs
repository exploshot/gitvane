use crate::model::RepositoryKind;
use crate::molecules::content_layout as layout;
use crate::organisms::modal_around;
use crate::symbols;
use git_engine::AgentWorktreeHoldings;
use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, rgb};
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
    kept_worktree_row_id, repo_settings_action_id, repo_settings_row_id, repo_settings_tab_id,
};
use crate::model::{
    AgentAccessSettingsBody, ManagementConfirmation, RepositorySettingsAction,
    RepositorySettingsBody, RepositorySettingsModel, RepositorySettingsRow, RepositorySettingsTab,
    middle_ellipsis, run_started_label,
};
use crate::molecules::{
    RowHeading, Segment, SettingRowMeta, action_cells, described_group, empty_state,
    explained_group, explained_radio_row, segmented_control, setting_row_frame, settings_group,
    settings_groups, settings_row_frame,
};
use crate::organisms::{
    AccessListing, SettingsPageHeader, access_confirmation, repository_access_group,
    settings_nav_list, settings_page, settings_shell, settings_tree_frame, settings_tree_row,
    tracker_empty_line,
};
use crate::theme;
use std::collections::HashMap;

use super::repository_access::hinted_name;

pub type RepositorySettingsHandler = ActionHandler<RepositorySettingsAction>;

fn tree(
    active: RepositorySettingsTab,
    kind: RepositoryKind,
    on_action: &RepositorySettingsHandler,
) -> Div {
    let rows = RepositorySettingsTab::offered(kind).iter().map(|&tab| {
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
        .child(settings_nav_list([(copy::REPO_SETTINGS_NAV_CAPTION.as_str(), rows.collect())]))
}

fn row(index: usize, entry: &RepositorySettingsRow, on_action: &RepositorySettingsHandler) -> Div {
    let state = entry.toggled.is_none().then(|| muted_text(entry.detail.clone()));
    let actions = entry.actions.iter().map(|(action, label)| {
        let id = repo_settings_action_id(index, label);
        let click = action_click(on_action, action.clone());
        match entry.toggled {
            Some(on) => toggle(id, on, press(click)).into_any_element(),
            None => text_action(id, *label, press(click)).into_any_element(),
        }
    });
    let control =
        layout::inline(layout::LOOSE).children(state).children(actions).into_any_element();
    setting_row_frame(
        repo_settings_row_id(index),
        SettingRowMeta {
            label: entry.label.clone().into(),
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
    settings_group(copy::REPO_SETTINGS_GROUP_LFS, None, rows)
}

const AGENT_ACCESS_OPTIONS: [AgentChoiceRow; 3] = [
    AgentChoiceRow {
        id: AGENT_ACCESS_SETTINGS_ID_ON_THIS_COMPUTER,
        label: copy::COMMON_ON_THIS_COMPUTER,
        warning: Some(copy::AGENT_ACCESS_ON_THIS_COMPUTER_WARNING),
        about: &copy::ABOUT_AGENT_ON_THIS_COMPUTER,
        choice: RepositoryAgentChoice::OnThisComputer,
    },
    AgentChoiceRow {
        id: AGENT_ACCESS_SETTINGS_ID_IN_MICRO_VM,
        label: copy::AGENT_ACCESS_IN_MICRO_VM_LABEL,
        warning: None,
        about: &copy::ABOUT_AGENT_IN_MICRO_VM,
        choice: RepositoryAgentChoice::InMicroVm,
    },
    AgentChoiceRow {
        id: AGENT_ACCESS_SETTINGS_ID_NOT_ALLOWED,
        label: copy::COMMON_NOT_ALLOWED,
        warning: None,
        about: &copy::ABOUT_AGENT_NOT_ALLOWED,
        choice: RepositoryAgentChoice::NotAllowed,
    },
];

struct AgentChoiceRow {
    id: &'static str,
    label: ::texts::Text,
    warning: Option<::texts::Text>,
    about: &'static copy::About,
    choice: RepositoryAgentChoice,
}

fn agent_access(body: &AgentAccessSettingsBody, on_action: &RepositorySettingsHandler) -> Div {
    let pending = match (body.loaded, body.current) {
        (false, _) => Some(copy::COMMON_LOADING),
        (true, None) => Some(copy::AGENT_ACCESS_SETTINGS_NOT_SET),
        (true, Some(_)) => None,
    };
    let help = pending.map(|line| div().py_3().child(muted_text(line)).into_any_element());
    let active_runs = (body.active_runs > 0).then(|| {
        div()
            .py_3()
            .child(muted_text(copy::agent_access_active_run_count(body.active_runs)))
            .into_any_element()
    });
    let options = AGENT_ACCESS_OPTIONS.iter().map(|option| {
        let active = body.current == Some(option.choice);
        let warning = option.warning.filter(|_| active).map(|line| {
            meta_text(line).text_color(rgb(theme::palette().warning)).into_any_element()
        });
        explained_radio_row(
            option.id.into(),
            option.label,
            option.about,
            warning,
            active,
            Box::new(action_click(
                on_action,
                RepositorySettingsAction::SetAgentChoice(option.choice),
            )),
        )
        .into_any_element()
    });
    let docs = text_action(
        AGENT_ACCESS_DOCS_ID,
        copy::AGENT_ACCESS_DOCS_LINK,
        action_press(on_action, RepositorySettingsAction::OpenAgentsDocs),
    );
    settings_group(
        RepositorySettingsTab::Agents.group_title(),
        Some(docs.into_any_element()),
        help.into_iter().chain(active_runs).chain(options),
    )
}

const AGENT_NOTES_KEY: &str = "notes";
const PROVIDER_WEB_KEY: &str = "web";

fn tool_row(
    group: ToolGroup,
    body: &AgentAccessSettingsBody,
    on_action: &RepositorySettingsHandler,
) -> Div {
    let label = copy::agent_tool_group(group);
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
            reason: None,
        })
        .collect();
    setting_row_frame(
        agent_tool_group_id(group.key()),
        SettingRowMeta {
            label: label.into(),
            about: copy::tool_about(group),
            tag: (body.tools.is_some() && current.is_none())
                .then_some(copy::AGENT_TOOLS_MIXED.into()),
            modified: false,
            stacked: false,
        },
        segmented_control(segments).into_any_element(),
        None,
    )
}

fn switch_row(
    (row, label, about): (&'static str, ::texts::Text, &'static copy::About),
    current: Option<bool>,
    action: fn(bool) -> RepositorySettingsAction,
    body: &AgentAccessSettingsBody,
    on_action: &RepositorySettingsHandler,
) -> Div {
    let segments = [(false, "off"), (true, "on")]
        .into_iter()
        .map(|(allowed, key)| Segment {
            id: agent_tool_permission_id(row, key),
            label: copy::agent_notes_choice(allowed).into(),
            active: current == Some(allowed),
            focus: None,
            on_click: action_press_if(
                body.tools.is_some() && !body.tools_saving,
                on_action,
                action(allowed),
            ),
            reason: None,
        })
        .collect();
    setting_row_frame(
        agent_tool_group_id(row),
        SettingRowMeta { label: label.into(), about, tag: None, modified: false, stacked: false },
        segmented_control(segments).into_any_element(),
        None,
    )
}

fn switch_rows(
    body: &AgentAccessSettingsBody,
    on_action: &RepositorySettingsHandler,
) -> [AnyElement; 2] {
    let tools = body.tools.as_ref();
    [
        switch_row(
            (AGENT_NOTES_KEY, copy::AGENT_NOTES_LABEL, &copy::ABOUT_AGENT_NOTES),
            tools.map(|tools| tools.notes_allowed),
            RepositorySettingsAction::SetAgentNotes,
            body,
            on_action,
        )
        .into_any_element(),
        switch_row(
            (PROVIDER_WEB_KEY, copy::PROVIDER_WEB_LABEL, &copy::ABOUT_PROVIDER_WEB),
            tools.map(|tools| tools.web_allowed),
            RepositorySettingsAction::SetProviderWeb,
            body,
            on_action,
        )
        .into_any_element(),
    ]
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
        ToolGroup::ALL
            .map(|group| tool_row(group, body, on_action).into_any_element())
            .into_iter()
            .chain(switch_rows(body, on_action)),
    ))
}

fn section(
    tab: RepositorySettingsTab,
    body: &RepositorySettingsBody,
    on_action: &RepositorySettingsHandler,
) -> Div {
    match body {
        RepositorySettingsBody::Notice(line, about) => described_group(
            tab.group_title(),
            about,
            None,
            [empty_state(*line, None, REPO_SETTINGS_NOTICE_SELECTOR).into_any_element()],
        ),
        RepositorySettingsBody::Rows(rows) => settings_group(
            tab.group_title(),
            None,
            (0..).zip(rows).map(|(index, entry)| row(index, entry, on_action).into_any_element()),
        ),
        RepositorySettingsBody::Access(body) => {
            repository_access_group(body, AccessListing::ThisRepository, on_action)
        }
        RepositorySettingsBody::AgentAccess(body) => agent_access(body, on_action),
    }
}

fn kept_row(
    loaded_at: i64,
    row: &KeptRow,
    title: Option<&String>,
    on_action: &RepositorySettingsHandler,
) -> AnyElement {
    let (state, found) = match &row.holds {
        Ok(holds) if holds.is_empty() => (copy::KEPT_NOTHING, None),
        Ok(holds) => (copy::KEPT_HAS_WORK, Some(copy::kept_holds(*holds))),
        Err(reason) => (copy::COMMON_NOT_CHECKED, Some(reason.to_string())),
    };
    let state = if row.in_use { copy::KEPT_IN_USE } else { state };
    let age = run_started_label(row.updated_at_ms, loaded_at);
    let open = RepositorySettingsAction::OpenKept(row.path.clone());
    let mut actions = vec![(open, copy::COMMON_OPEN_OEFFNEN)];
    if !row.in_use && row.holds.as_ref().is_ok_and(AgentWorktreeHoldings::is_empty) {
        actions.push((RepositorySettingsAction::DiscardKept(row.run_id), copy::COMMON_DISCARD));
    }
    let id = kept_worktree_row_id(&row.run_id.to_string());
    let key = id.clone();
    let path = row.path.display().to_string();
    let (label, shown) = match title {
        Some(title) => (title.clone(), title.clone()),
        None => (path.clone(), middle_ellipsis(&path, theme::WORKTREES_PATH_MAX_CHARS)),
    };
    let note: Vec<String> = [title.map(|_| path.clone()), found].into_iter().flatten().collect();
    let heading = RowHeading {
        name: Some(hinted_name(id.clone(), shown, path)),
        note: (!note.is_empty()).then(|| note.join(symbols::DOT_SEPARATOR).into()),
        ..RowHeading::new(label, &copy::ABOUT_ROW_KEPT_RUN)
    };
    let action_id = move |label| SharedString::from(format!("{key}-{label}"));
    let controls = action_cells(&actions, action_id, on_action, |_| None);
    settings_row_frame(
        id.to_string(),
        heading,
        [muted_text([state.as_str(), &age].join(symbols::DOT_SEPARATOR)).into_any_element()],
        controls.into_iter().map(IntoElement::into_any_element),
    )
    .into_any_element()
}

pub fn agent_kept_group(
    model: &RepositorySettingsModel,
    titles: &HashMap<String, String>,
    on_action: &RepositorySettingsHandler,
) -> Option<Div> {
    let (loaded_at, rows) = model.kept.as_ref()?;
    let empty = rows.is_empty().then(|| muted_text(copy::KEPT_EMPTY).into_any_element());
    let listed = rows
        .iter()
        .map(|row| kept_row(*loaded_at, row, titles.get(&row.run_id.to_hex()), on_action));
    Some(described_group(copy::KEPT_GROUP, &copy::ABOUT_GROUP_KEPT, None, listed.chain(empty)))
}

pub fn repository_settings_panel(
    (tab, kind): (RepositorySettingsTab, RepositoryKind),
    name: Option<SharedString>,
    body: Option<&RepositorySettingsBody>,
    confirmation: Option<ManagementConfirmation>,
    sections: Option<Div>,
    on_action: &RepositorySettingsHandler,
) -> Div {
    let confirmation =
        confirmation.map(|text| modal_around(access_confirmation(text, on_action)).show());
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
        action: None,
        breadcrumb: copy::breadcrumb(
            copy::REPO_SETTINGS_TITLE.as_str(),
            copy::REPO_SETTINGS_NAV_CAPTION.as_str(),
            tab.label(),
        )
        .into(),
        title: tab.label().into(),
    };
    settings_shell(
        copy::REPO_SETTINGS_TITLE.as_str(),
        name,
        None::<Vec<AnyElement>>,
        back_action(
            REPO_SETTINGS_CLOSE_ID,
            copy::REPO_SETTINGS_CLOSE,
            action_press(on_action, RepositorySettingsAction::Close),
        ),
        tree(tab, kind, on_action),
        settings_page(Some(header), groups, None),
    )
    .debug_selector(|| REPO_SETTINGS_PANEL_SELECTOR.to_owned())
    .children(confirmation)
}
