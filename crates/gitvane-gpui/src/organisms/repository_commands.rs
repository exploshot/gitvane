use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, SharedString, div, px, rgb};
use shared_types::{RemoteEntry, RepositoryCommandOptions};

use crate::atoms::{action_button, muted_text, text_action};
use crate::copy;
use crate::element_ids::{
    COMMAND_CLOSE_ID, COMMAND_PANEL_SELECTOR, COMMAND_POLICY_ID, COMMAND_PRUNE_ID,
    COMMAND_REMOTE_ID, COMMAND_SUBMIT_ID, COMMAND_TAGS_ID, command_options_id, command_run_id,
};
use crate::model::{CommandAction, CommandKind, default_remote_name, policy_label};
use crate::theme;

pub type CommandHandler = Rc<dyn Fn(CommandAction, &mut App)>;

fn dispatch(
    handler: &CommandHandler,
    action: CommandAction,
) -> impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut App) + 'static {
    let handler = Rc::clone(handler);
    move |_, _, cx| handler(action, cx)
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
                    dispatch(on_action, CommandAction::Run(kind)),
                ),
            ))
            .child(div().debug_selector(|| command_options_id(kind.slug()).to_string()).child(
                text_action(
                    command_options_id(kind.slug()),
                    copy::COMMAND_OPTIONS_CHEVRON,
                    enabled,
                    dispatch(on_action, CommandAction::Options(kind)),
                ),
            ))
    }))
}

fn yes_no(value: bool) -> &'static str {
    if value { copy::COMMAND_YES } else { copy::COMMAND_NO }
}

fn option_row(label: SharedString, control: Div) -> Div {
    div().flex().items_center().gap_3().child(muted_text(label)).child(control)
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
    let remote_value = match default_remote_name(remotes, remembered) {
        Some(name) => name,
        None => copy::COMMAND_NO_REMOTE,
    };
    let remote_row = option_row(
        SharedString::from(copy::COMMAND_REMOTE_LABEL),
        div().child(text_action(
            COMMAND_REMOTE_ID,
            remote_value.to_owned(),
            !remotes.is_empty(),
            dispatch(on_action, CommandAction::CycleRemote),
        )),
    );
    let rows: Vec<Div> = match kind {
        CommandKind::Fetch => vec![
            remote_row,
            option_row(
                SharedString::from(copy::COMMAND_PRUNE_LABEL),
                div().child(text_action(
                    COMMAND_PRUNE_ID,
                    yes_no(draft.fetch_prune),
                    true,
                    dispatch(on_action, CommandAction::TogglePrune),
                )),
            ),
            option_row(
                SharedString::from(copy::COMMAND_TAGS_LABEL),
                div().child(text_action(
                    COMMAND_TAGS_ID,
                    yes_no(draft.fetch_tags),
                    true,
                    dispatch(on_action, CommandAction::ToggleTags),
                )),
            ),
        ],
        CommandKind::Pull => vec![
            option_row(
                SharedString::from(copy::COMMAND_POLICY_LABEL),
                div().child(text_action(
                    COMMAND_POLICY_ID,
                    policy_label(draft.pull_policy),
                    true,
                    dispatch(on_action, CommandAction::CyclePolicy),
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
        .border_color(rgb(theme::BORDER))
        .children(rows)
        .child(
            div()
                .flex()
                .gap_3()
                .child(action_button(
                    COMMAND_SUBMIT_ID,
                    kind.run_label(),
                    true,
                    dispatch(on_action, CommandAction::Submit),
                ))
                .child(text_action(
                    COMMAND_CLOSE_ID,
                    copy::COMMAND_CLOSE,
                    true,
                    dispatch(on_action, CommandAction::Close),
                )),
        )
}

fn muted_row(line: &'static str) -> Div {
    div().child(muted_text(SharedString::from(line)))
}
