use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, div, px, rgb};
use shared_types::{RemoteEntry, RepositoryCommandOptions};

use crate::atoms::{
    ActionHandler, BadgeTone, action_button, action_click, badge, muted_text, text_action,
};
use crate::copy;
use crate::element_ids::{
    COMMAND_CLOSE_ID, COMMAND_PANEL_SELECTOR, COMMAND_POLICY_ID, COMMAND_PRUNE_ID,
    COMMAND_REMOTE_ID, COMMAND_SUBMIT_ID, COMMAND_TAGS_ID, REMOTE_HOST_SELECTOR,
    command_options_id, command_run_id, toolbar_action_id,
};
use crate::model::{CommandAction, CommandKind, ToolbarAction, default_remote_name, policy_label};
use crate::molecules::{muted_row, option_row};
use crate::theme;

pub type CommandHandler = Rc<dyn Fn(CommandAction, &mut App)>;

pub type ToolbarHandler = ActionHandler<ToolbarAction>;

pub fn repository_toolbar_actions(
    ready: bool,
    remote_host: Option<String>,
    on_action: &ToolbarHandler,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .children(remote_host.map(|label| {
            div()
                .debug_selector(|| REMOTE_HOST_SELECTOR.to_owned())
                .child(badge(label, BadgeTone::Accent))
        }))
        .children(ToolbarAction::ALL.map(|action| {
            div().debug_selector(|| toolbar_action_id(action.slug()).to_string()).child(
                action_button(
                    toolbar_action_id(action.slug()),
                    action.label(),
                    ready || !action.requires_ready(),
                    action_click(on_action, action),
                ),
            )
        }))
}

pub fn command_toolbar(enabled: bool, on_action: &CommandHandler) -> Div {
    div().flex().items_center().gap_1().children(CommandKind::ALL.map(|kind| {
        div()
            .flex()
            .items_center()
            .child(div().debug_selector(|| command_run_id(kind.slug()).to_string()).child(
                action_button(
                    command_run_id(kind.slug()),
                    kind.label(),
                    enabled,
                    action_click(on_action, CommandAction::Run(kind)),
                ),
            ))
            .child(div().debug_selector(|| command_options_id(kind.slug()).to_string()).child(
                text_action(
                    command_options_id(kind.slug()),
                    copy::COMMAND_OPTIONS_CHEVRON,
                    enabled,
                    action_click(on_action, CommandAction::Options(kind)),
                ),
            ))
    }))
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
