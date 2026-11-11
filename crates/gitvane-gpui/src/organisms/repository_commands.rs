use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, SharedString, Stateful, div, px, rgb};
use shared_types::{RemoteEntry, RepositoryCommandOptions};

use crate::atoms::{
    ActionHandler, BadgeTone, IconName, action_button, action_click, badge, control_button,
    muted_text, text_action,
};
use crate::copy;
use crate::element_ids::{
    COMMAND_CLOSE_ID, COMMAND_PANEL_SELECTOR, COMMAND_POLICY_ID, COMMAND_PRUNE_ID,
    COMMAND_REMOTE_ID, COMMAND_SUBMIT_ID, COMMAND_TAGS_ID, REMOTE_HOST_SELECTOR,
    command_options_id, command_run_id, toolbar_action_id,
};
use crate::model::{CommandAction, CommandKind, ToolbarAction, default_remote_name, policy_label};
use crate::molecules::{muted_row, option_row, split_button};
use crate::theme;

pub type CommandHandler = Rc<dyn Fn(CommandAction, &mut App)>;

pub type ToolbarHandler = ActionHandler<ToolbarAction>;

fn toolbar_glyph(action: ToolbarAction) -> IconName {
    match action {
        ToolbarAction::Refresh => IconName::RefreshCw,
        ToolbarAction::Branch => IconName::GitBranch,
        ToolbarAction::Settings => IconName::Settings,
    }
}

fn command_glyph(kind: CommandKind) -> IconName {
    match kind {
        CommandKind::Fetch => IconName::RefreshCw,
        CommandKind::Pull => IconName::Download,
        CommandKind::Push => IconName::Upload,
    }
}

fn toolbar_button(
    action: ToolbarAction,
    ready: bool,
    compact: bool,
    on_action: &ToolbarHandler,
) -> Stateful<Div> {
    let id = toolbar_action_id(action.slug());
    let label = action.label();
    control_button(
        id.clone(),
        toolbar_glyph(action),
        action.labelled(compact).then(|| SharedString::from(label)),
        SharedString::from(label),
        ready || !action.requires_ready(),
        action_click(on_action, action),
    )
    .debug_selector(move || id.to_string())
}

fn command_button(
    kind: CommandKind,
    enabled: bool,
    compact: bool,
    on_action: &CommandHandler,
) -> Div {
    let run_id = command_run_id(kind.slug());
    let options_id = command_options_id(kind.slug());
    let label = kind.label();
    split_button(
        control_button(
            run_id.clone(),
            command_glyph(kind),
            (!compact).then(|| SharedString::from(label)),
            SharedString::from(label),
            enabled,
            action_click(on_action, CommandAction::Run(kind)),
        )
        .debug_selector(move || run_id.to_string()),
        control_button(
            options_id.clone(),
            IconName::ChevronDown,
            None,
            SharedString::from(copy::command_options_of(label)),
            enabled,
            action_click(on_action, CommandAction::Options(kind)),
        )
        .debug_selector(move || options_id.to_string()),
    )
}

pub fn repository_toolbar_actions(
    ready: bool,
    remote_host: Option<String>,
    compact: bool,
    on_toolbar: &ToolbarHandler,
    on_command: &CommandHandler,
) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(theme::TOOLBAR_GAP_PX))
        .children(remote_host.map(|label| {
            div()
                .debug_selector(|| REMOTE_HOST_SELECTOR.to_owned())
                .child(badge(label, BadgeTone::Accent))
        }))
        .child(toolbar_button(ToolbarAction::Refresh, ready, compact, on_toolbar))
        .child(toolbar_button(ToolbarAction::Branch, ready, compact, on_toolbar))
        .children(CommandKind::ALL.map(|kind| command_button(kind, ready, compact, on_command)))
        .child(toolbar_button(ToolbarAction::Settings, ready, compact, on_toolbar))
}

fn yes_no(value: bool) -> &'static str {
    if value { copy::COMMAND_YES } else { copy::COMMAND_NO }
}

pub fn command_options_panel(
    kind: CommandKind,
    draft: &RepositoryCommandOptions,
    remotes: &[RemoteEntry],
    on_action: &CommandHandler,
) -> Div {
    let remembered = match kind {
        CommandKind::Fetch => draft.fetch_remote.as_deref(),
        CommandKind::Push => draft.push_remote.as_deref(),
        CommandKind::Pull => None,
    };
    let remote_control = match default_remote_name(remotes, remembered) {
        Some(name) => text_action(
            COMMAND_REMOTE_ID,
            name.to_owned(),
            true,
            action_click(on_action, CommandAction::CycleRemote),
        )
        .into_any_element(),
        None => muted_text(copy::COMMAND_NO_REMOTE).into_any_element(),
    };
    let remote_row = option_row(copy::COMMAND_REMOTE_LABEL, remote_control);
    let rows: Vec<Div> = match kind {
        CommandKind::Fetch => vec![
            remote_row,
            option_row(
                copy::COMMAND_PRUNE_LABEL,
                div().child(text_action(
                    COMMAND_PRUNE_ID,
                    yes_no(draft.fetch_prune),
                    true,
                    action_click(on_action, CommandAction::TogglePrune),
                )),
            ),
            option_row(
                copy::COMMAND_TAGS_LABEL,
                div().child(text_action(
                    COMMAND_TAGS_ID,
                    yes_no(draft.fetch_tags),
                    true,
                    action_click(on_action, CommandAction::ToggleTags),
                )),
            ),
        ],
        CommandKind::Pull => vec![
            option_row(
                copy::COMMAND_POLICY_LABEL,
                div().child(text_action(
                    COMMAND_POLICY_ID,
                    policy_label(draft.pull_policy),
                    true,
                    action_click(on_action, CommandAction::CyclePolicy),
                )),
            ),
            muted_row(copy::PULL_HINT),
        ],
        CommandKind::Push => vec![remote_row, muted_row(copy::PUSH_HINT)],
    };
    div()
        .debug_selector(|| COMMAND_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .w(px(theme::COMMAND_PANEL_WIDTH_PX))
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .children(rows)
        .child(
            div()
                .flex()
                .gap_3()
                .child(action_button(
                    COMMAND_SUBMIT_ID,
                    kind.run_label(),
                    true,
                    action_click(on_action, CommandAction::Submit),
                ))
                .child(text_action(
                    COMMAND_CLOSE_ID,
                    copy::COMMAND_CLOSE,
                    true,
                    action_click(on_action, CommandAction::Close),
                )),
        )
}
