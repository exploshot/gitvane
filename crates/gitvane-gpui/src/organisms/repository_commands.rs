use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Div, SharedString, Stateful, div, px, rgb};
use shared_types::{RemoteEntry, RepositoryCommandOptions};

use crate::atoms::{
    ActionHandler, BadgeTone, IconName, IconSize, action_button, action_click, badge,
    control_button, icon_sized, muted_text, text_action, text_tooltip, toolbar_divider,
};
use crate::copy;
use crate::element_ids::{
    COMMAND_CLOSE_ID, COMMAND_PANEL_SELECTOR, COMMAND_POLICY_ID, COMMAND_PRUNE_ID,
    COMMAND_REMOTE_ID, COMMAND_SUBMIT_ID, COMMAND_TAGS_ID, REMOTE_HOST_SELECTOR, REMOTES_LABEL_ID,
    command_options_id, command_run_id, toolbar_action_id, toolbar_menu_item_id,
};
use crate::model::{
    CommandAction, CommandKind, MenuAction, ToolbarAction, ToolbarMenu, default_remote_name,
    policy_label,
};
use crate::molecules::{
    DropdownAlign, dropdown_host, menu_row, muted_row, option_row, split_button,
};
use crate::shortcuts::ShortcutRegistry;
use crate::theme;

pub type CommandHandler = Rc<dyn Fn(CommandAction, &mut App)>;

pub type ToolbarHandler = ActionHandler<ToolbarAction>;

pub type MenuHandler = ActionHandler<MenuAction>;

pub struct ToolbarState<'a> {
    pub ready: bool,
    pub compact: bool,
    pub running: Option<CommandKind>,
    pub remote_host: Option<String>,
    pub remotes: String,
    pub open_menu: Option<ToolbarMenu>,
    pub shortcuts: Option<&'a ShortcutRegistry>,
}

impl ToolbarState<'_> {
    fn idle(&self) -> bool {
        self.ready && self.running.is_none()
    }
}

pub struct ToolbarHandlers<'a> {
    pub toolbar: &'a ToolbarHandler,
    pub command: &'a CommandHandler,
    pub menu: &'a MenuHandler,
}

fn toolbar_glyph(action: ToolbarAction) -> IconName {
    match action {
        ToolbarAction::Refresh => IconName::RefreshCw,
        ToolbarAction::Commit => IconName::Check,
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

fn tooltip(label: &str, shortcut_id: Option<&str>, state: &ToolbarState) -> SharedString {
    match shortcut_id
        .zip(state.shortcuts)
        .and_then(|(shortcut_id, registry)| registry.chord_label(shortcut_id))
    {
        Some(chord) => copy::with_shortcut(label, &chord).into(),
        None => SharedString::from(label.to_owned()),
    }
}

fn toolbar_button(
    action: ToolbarAction,
    state: &ToolbarState,
    on_action: &ToolbarHandler,
) -> Stateful<Div> {
    let id = toolbar_action_id(action.slug());
    let label = action.label();
    control_button(
        id.clone(),
        toolbar_glyph(action),
        action.labelled(state.compact).then(|| SharedString::from(label)),
        tooltip(label, action.shortcut_id(), state),
        state.ready || !action.requires_ready(),
        action_click(on_action, action),
    )
    .debug_selector(move || id.to_string())
}

fn command_run_button(
    kind: CommandKind,
    state: &ToolbarState,
    on_action: &CommandHandler,
) -> Stateful<Div> {
    let run_id = command_run_id(kind.slug());
    let label = kind.label();
    let glyph =
        if state.running == Some(kind) { IconName::LoaderCircle } else { command_glyph(kind) };
    control_button(
        run_id.clone(),
        glyph,
        Some(SharedString::from(label)),
        tooltip(label, Some(kind.shortcut_id()), state),
        state.idle(),
        action_click(on_action, CommandAction::Run(kind)),
    )
    .debug_selector(move || run_id.to_string())
}

fn command_button(kind: CommandKind, state: &ToolbarState, on_action: &CommandHandler) -> Div {
    let options_id = command_options_id(kind.slug());
    split_button(
        command_run_button(kind, state, on_action),
        control_button(
            options_id.clone(),
            IconName::ChevronDown,
            None,
            SharedString::from(copy::command_options_of(kind.label())),
            state.idle(),
            action_click(on_action, CommandAction::Options(kind)),
        )
        .debug_selector(move || options_id.to_string()),
    )
}

fn menu_panel(menu: ToolbarMenu, on_menu: &MenuHandler) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .p(px(theme::MENU_PADDING_PX))
        .children(menu.items().into_iter().map(|item| {
            let id = toolbar_menu_item_id(&item.slug);
            div()
                .debug_selector({
                    let id = id.clone();
                    move || id.to_string()
                })
                .child(menu_row(
                    id,
                    item.label,
                    true,
                    item.destructive,
                    action_click(on_menu, MenuAction::Pick(item.choice)),
                ))
        }))
        .into_any_element()
}

fn menu_split(
    menu: ToolbarMenu,
    primary: Stateful<Div>,
    state: &ToolbarState,
    on_menu: &MenuHandler,
) -> Div {
    let id = toolbar_action_id(menu.slug());
    let chevron = control_button(
        id.clone(),
        IconName::ChevronDown,
        None,
        SharedString::from(menu.label()),
        state.ready,
        action_click(on_menu, MenuAction::Toggle(menu)),
    )
    .debug_selector(move || id.to_string());
    let panel = (state.open_menu == Some(menu)).then(|| menu_panel(menu, on_menu));
    let dismiss = Rc::clone(on_menu);
    dropdown_host(
        split_button(primary, chevron),
        panel,
        theme::TOOLBAR_MENU_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| dismiss(MenuAction::Dismiss, cx),
    )
}

fn remotes_label(names: String, compact: bool) -> Stateful<Div> {
    let palette = theme::palette();
    let tip = SharedString::from(names.clone());
    div()
        .id(REMOTES_LABEL_ID)
        .debug_selector(|| REMOTES_LABEL_ID.to_owned())
        .flex()
        .flex_shrink_1()
        .min_w_0()
        .items_center()
        .gap(px(theme::CONTROL_BUTTON_GAP_PX))
        .px(px(theme::CONTROL_BUTTON_PADDING_X_PX))
        .text_sm()
        .text_color(rgb(palette.text_secondary))
        .tooltip(text_tooltip(tip))
        .child(icon_sized(IconName::Server, IconSize::Tiny, palette.text_secondary))
        .when(!compact, |label| label.child(div().truncate().child(names)))
}

pub fn repository_toolbar_actions(state: &ToolbarState, handlers: &ToolbarHandlers) -> Div {
    let network = if state.compact {
        vec![
            menu_split(
                ToolbarMenu::Network,
                command_run_button(CommandKind::Fetch, state, handlers.command),
                state,
                handlers.menu,
            )
            .into_any_element(),
        ]
    } else {
        CommandKind::ALL
            .into_iter()
            .map(|kind| command_button(kind, state, handlers.command).into_any_element())
            .collect()
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(theme::TOOLBAR_GAP_PX))
        .children(state.remote_host.clone().map(|label| {
            div()
                .debug_selector(|| REMOTE_HOST_SELECTOR.to_owned())
                .child(badge(label, BadgeTone::Accent))
        }))
        .child(toolbar_button(ToolbarAction::Refresh, state, handlers.toolbar))
        .child(toolbar_button(ToolbarAction::Commit, state, handlers.toolbar))
        .child(menu_split(
            ToolbarMenu::Branch,
            toolbar_button(ToolbarAction::Branch, state, handlers.toolbar),
            state,
            handlers.menu,
        ))
        .child(toolbar_divider())
        .children(network)
        .children(
            (!state.remotes.is_empty())
                .then(|| {
                    [
                        toolbar_divider().into_any_element(),
                        remotes_label(state.remotes.clone(), state.compact).into_any_element(),
                    ]
                })
                .into_iter()
                .flatten(),
        )
        .child(toolbar_button(ToolbarAction::Settings, state, handlers.toolbar))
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
