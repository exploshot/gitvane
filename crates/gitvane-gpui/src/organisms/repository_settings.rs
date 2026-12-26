use crate::molecules::content_layout as layout;
use git_engine::AgentWorktreeHoldings;
use gitvane_core::agent_run_choice_copy::{
    AGENT_RUN_CHOICE_MICROVM_TEXT, AGENT_RUN_CHOICE_NOT_ALLOWED_TEXT,
    AGENT_RUN_CHOICE_THIS_COMPUTER_TEXT,
};
use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div};
use shared_types::RepositoryAgentChoice;
use workspace_runtime::agent_runs::KeptRow;
use workspace_runtime::tool_permissions::{ToolGroup, ToolPermission};

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, action_click, action_press, action_press_if, back_action,
    badge, button, muted_text, press, pressable, section_title, text_action, toggle,
};
use crate::copy;
use crate::element_ids::{
    AGENT_ACCESS_DOCS_ID, AGENT_ACCESS_SETTINGS_ID_IN_MICRO_VM,
    AGENT_ACCESS_SETTINGS_ID_NOT_ALLOWED, AGENT_ACCESS_SETTINGS_ID_ON_THIS_COMPUTER,
    AUTHORIZE_GRANT_ID, DISCARD_CONFIRMATION, REPO_SETTINGS_CLOSE_ID,
    REPO_SETTINGS_NOTICE_SELECTOR, REPO_SETTINGS_PANEL_SELECTOR, agent_tool_group_id,
    agent_tool_permission_id, repo_settings_action_id, repo_settings_row_id, repo_settings_tab_id,
};
use crate::model::{
    AgentAccessSettingsBody, HISTORY_DAY_MS, ManagementConfirmation, RepositoryAccessBody,
    RepositoryGrantRow, RepositorySettingsAction, RepositorySettingsBody, RepositorySettingsModel,
    RepositorySettingsRow, RepositorySettingsTab, agent_choice_label, run_started_label,
};
use crate::molecules::{
    Segment, SettingRowMeta, empty_state, radio_row, segmented_control, setting_row_frame,
    settings_group, settings_groups, settings_row_frame,
};
use crate::organisms::{
    SettingsPageHeader, discard_confirmation, settings_nav_group, settings_page, settings_shell,
    settings_tree_frame, settings_tree_row, tracker_empty_line,
};
use crate::theme;

pub type RepositorySettingsHandler = ActionHandler<RepositorySettingsAction>;

fn tree(active: RepositorySettingsTab, on_action: &RepositorySettingsHandler) -> Div {
    settings_tree_frame().child(settings_nav_group(
        copy::REPO_SETTINGS_NAV_CAPTION,
        RepositorySettingsTab::ALL.map(|tab| {
            let id = repo_settings_tab_id(tab.slug());
            let selector = id.to_string();
            pressable(
                settings_tree_row(tab.label(), active == tab, None)
                    .debug_selector(move || selector),
                id,
                action_press(on_action, RepositorySettingsAction::Select(tab)),
            )
            .into_any_element()
        }),
    ))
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

fn grant_row(
    index: usize,
    grant: &RepositoryGrantRow,
    on_action: &RepositorySettingsHandler,
) -> Div {
    let (status, tone) = if grant.active {
        (copy::REPO_SETTINGS_GRANT_ACTIVE, BadgeTone::Success)
    } else {
        (copy::REPO_SETTINGS_GRANT_NEEDS_AUTHORIZATION, BadgeTone::Warning)
    };
    settings_row_frame(
        repo_settings_row_id(index),
        [
            section_title(copy::home_relative(&grant.path))
                .font_family(theme::MONO_FONT_FAMILY)
                .into_any_element(),
            layout::inline(layout::NORMAL)
                .child(badge(status, tone))
                .child(muted_text(grant.granted.clone()))
                .into_any_element(),
        ],
        [text_action(
            repo_settings_action_id(index, copy::ACTION_REVOKE),
            copy::ACTION_REVOKE,
            action_press(on_action, RepositorySettingsAction::RevokeGrant(grant.identity.clone())),
        )
        .into_any_element()],
    )
}

fn access(body: &RepositoryAccessBody, on_action: &RepositorySettingsHandler) -> Div {
    let label = if body.authorizing {
        copy::REPO_SETTINGS_AUTHORIZING
    } else {
        copy::REPO_SETTINGS_AUTHORIZE
    };
    let authorize = button(
        ButtonKind::Primary,
        AUTHORIZE_GRANT_ID,
        label,
        action_press_if(!body.authorizing, on_action, RepositorySettingsAction::Authorize),
    );
    let help = div().py_3().child(muted_text(copy::REPO_SETTINGS_ACCESS_HELP)).into_any_element();
    let grants: Vec<AnyElement> = match &body.grants {
        Some(grants) if grants.is_empty() => vec![
            empty_state(copy::REPO_SETTINGS_GRANTS_EMPTY, None, REPO_SETTINGS_NOTICE_SELECTOR)
                .into_any_element(),
        ],
        Some(grants) => grants
            .iter()
            .enumerate()
            .map(|(index, grant)| grant_row(index, grant, on_action).into_any_element())
            .collect(),
        None => Vec::new(),
    };
    settings_group(
        RepositorySettingsTab::Access.group_title(),
        Some(copy::REPO_SETTINGS_ACCESS_DESCRIPTION.into()),
        Some(authorize.into_any_element()),
        std::iter::once(help).chain(grants),
    )
}

const AGENT_ACCESS_OPTIONS: [(&str, &str, &str, RepositoryAgentChoice); 3] = [
    (
        AGENT_ACCESS_SETTINGS_ID_ON_THIS_COMPUTER,
        copy::AGENT_ACCESS_ON_THIS_COMPUTER_LABEL,
        AGENT_RUN_CHOICE_THIS_COMPUTER_TEXT,
        RepositoryAgentChoice::OnThisComputer,
    ),
    (
        AGENT_ACCESS_SETTINGS_ID_IN_MICRO_VM,
        copy::AGENT_ACCESS_IN_MICRO_VM_LABEL,
        AGENT_RUN_CHOICE_MICROVM_TEXT,
        RepositoryAgentChoice::InMicroVm,
    ),
    (
        AGENT_ACCESS_SETTINGS_ID_NOT_ALLOWED,
        copy::AGENT_ACCESS_NOT_ALLOWED_LABEL,
        AGENT_RUN_CHOICE_NOT_ALLOWED_TEXT,
        RepositoryAgentChoice::NotAllowed,
    ),
];

fn agent_access(body: &AgentAccessSettingsBody, on_action: &RepositorySettingsHandler) -> Div {
    let current_line = match (body.loaded, body.current) {
        (false, _) => copy::AGENT_ACCESS_SETTINGS_LOADING.to_owned(),
        (true, Some(choice)) => agent_choice_label(choice).to_owned(),
        (true, None) => copy::AGENT_ACCESS_SETTINGS_NOT_SET.to_owned(),
    };
    let help = div().py_3().child(muted_text(current_line)).into_any_element();
    let active_runs = div()
        .py_3()
        .child(muted_text(copy::agent_access_active_run_count(body.active_runs)))
        .into_any_element();
    let options = AGENT_ACCESS_OPTIONS.map(|(id, label, detail, choice)| {
        radio_row(
            id.into(),
            label,
            Some(detail.into()),
            body.current == Some(choice),
            Box::new(action_click(on_action, RepositorySettingsAction::SetAgentChoice(choice))),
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
        None,
        Some(docs.into_any_element()),
        [help, active_runs].into_iter().chain(options),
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
    Some(settings_group(
        copy::AGENT_TOOLS_GROUP,
        Some(copy::AGENT_TOOLS_DESCRIPTION.into()),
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
        RepositorySettingsBody::Access(body) => access(body, on_action),
        RepositorySettingsBody::AgentAccess(body) => agent_access(body, on_action),
    }
}

fn keep_row(
    id: &'static str,
    label: &'static str,
    choices: [u32; 3],
    (current, removals): (i64, usize),
    action: fn(u32) -> RepositorySettingsAction,
    on_action: &RepositorySettingsHandler,
) -> AnyElement {
    let segments = choices
        .into_iter()
        .map(|value| Segment {
            id: SharedString::from(format!("{id}-{value}")),
            label: value.to_string().into(),
            active: current == i64::from(value),
            focus: None,
            on_click: action_press_if(true, on_action, action(value)),
        })
        .collect();
    let meta = SettingRowMeta {
        label: label.into(),
        help: copy::cleanup_current(current, removals).into(),
        tag: None,
        modified: false,
        stacked: false,
    };
    setting_row_frame(id.to_owned(), meta, segmented_control(segments).into_any_element(), None)
        .into_any_element()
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
    action_row(
        id,
        &row.path.display().to_string(),
        &detail.join(copy::DOT_SEPARATOR),
        &actions,
        move |label| SharedString::from(format!("{key}-{label}")),
        on_action,
        true,
    )
    .into_any_element()
}

pub fn agent_cleanup_groups(
    model: &RepositorySettingsModel,
    on_action: &RepositorySettingsHandler,
) -> impl Iterator<Item = Div> {
    let history = model.history.map(|(settings, removals)| {
        let days = keep_row(
            "agent-history-days",
            copy::CLEANUP_DAYS,
            [30, 90, 365],
            (settings.terminal_run_age_ms / HISTORY_DAY_MS, removals),
            RepositorySettingsAction::KeepDays,
            on_action,
        );
        let runs = keep_row(
            "agent-history-runs",
            copy::CLEANUP_RUNS,
            [100, 1000, 10_000],
            (i64::from(settings.max_terminal_runs), removals),
            RepositorySettingsAction::KeepRuns,
            on_action,
        );
        settings_group(
            copy::CLEANUP_HISTORY_GROUP,
            Some(copy::CLEANUP_HISTORY_DESCRIPTION.into()),
            None,
            [days, runs],
        )
    });
    let kept = model.kept.as_ref().map(|(loaded_at, rows)| {
        let empty = rows.is_empty().then(|| muted_text(copy::KEPT_EMPTY).into_any_element());
        let listed = rows.iter().map(|row| kept_row(*loaded_at, row, on_action));
        settings_group(copy::KEPT_GROUP, None, None, listed.chain(empty))
    });
    history.into_iter().chain(kept)
}

pub fn repository_settings_panel(
    tab: RepositorySettingsTab,
    name: Option<SharedString>,
    body: Option<&RepositorySettingsBody>,
    confirmation: Option<ManagementConfirmation>,
    sections: Option<Div>,
    on_action: &RepositorySettingsHandler,
) -> Div {
    let groups = settings_groups(
        confirmation
            .map(|text| {
                discard_confirmation(
                    DISCARD_CONFIRMATION,
                    text.title,
                    &text.subject,
                    text.warning,
                    text.confirm,
                    Box::new(action_click(on_action, RepositorySettingsAction::ConfirmRevoke)),
                    Box::new(action_click(on_action, RepositorySettingsAction::CancelRevoke)),
                )
                .into_any_element()
            })
            .into_iter()
            .chain(body.map(|body| section(tab, body, on_action).into_any_element()))
            .chain(
                body.and_then(|body| agent_tools(body, on_action))
                    .map(IntoElement::into_any_element),
            )
            .chain(sections.map(IntoElement::into_any_element)),
    );
    let header = SettingsPageHeader {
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
        settings_page(Some(header), groups),
        None::<Div>,
    )
    .debug_selector(|| REPO_SETTINGS_PANEL_SELECTOR.to_owned())
}
