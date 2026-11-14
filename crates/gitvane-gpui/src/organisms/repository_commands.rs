use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, Div, SharedString, Stateful, Window, div, px};
use shared_types::{PullPolicy, RemoteEntry, RepositoryCommandOptions};

use crate::atoms::{
    ActionHandler, BadgeTone, ClickHandler, FocusRing, IconName, action_button, action_click,
    badge, control_button, text_action, toggle, toolbar_divider,
};
use crate::copy;
use crate::element_ids::{
    COMMAND_CANCEL_PULL_ID, COMMAND_CLOSE_ID, COMMAND_COMMIT_CANCEL_ID, COMMAND_COMMIT_CONFIRM_ID,
    COMMAND_COMMIT_PANEL_SELECTOR, COMMAND_PANEL_SELECTOR, COMMAND_POLICY_ID, COMMAND_PRUNE_ID,
    COMMAND_REMOTE_ID, COMMAND_RETRY_ID, COMMAND_SUBMIT_ID, COMMAND_TAGS_ID, REMOTE_HOST_SELECTOR,
    command_choice_id, command_options_id, command_run_id, toolbar_action_id, toolbar_menu_item_id,
};
use crate::model::{
    CommandAction, CommandKind, MenuAction, PULL_POLICIES, ToolbarAction, ToolbarMenu,
    ToolbarReadiness, default_remote_name, policy_label,
};
use crate::molecules::{
    DropdownAlign, Segment, dropdown_host, ghost_split, menu_row, muted_row, option_row,
    recovery_row, segmented_control,
};
use crate::shortcuts::ShortcutRegistry;
use crate::theme;

pub type CommandHandler = Rc<dyn Fn(CommandAction, &mut App)>;

pub type RemoteHandler = ActionHandler<String>;

pub type ToolbarHandler = ActionHandler<ToolbarAction>;

pub type MenuHandler = ActionHandler<MenuAction>;

pub struct CommandPanelState<'a> {
    pub kind: CommandKind,
    pub draft: &'a RepositoryCommandOptions,
    pub remotes: &'a [RemoteEntry],
    pub branch: Option<&'a str>,
}

pub struct ToolbarState<'a> {
    pub readiness: ToolbarReadiness,
    pub compact: bool,
    pub remote_host: Option<String>,
    pub open_menu: Option<ToolbarMenu>,
    pub command_panel: Option<CommandPanelState<'a>>,
    pub shortcuts: &'a ShortcutRegistry,
    pub focus: &'a FocusRing,
    pub cx: &'a App,
}

impl ToolbarState<'_> {
    fn focusable(&self, button: Stateful<Div>, id: impl Into<SharedString>) -> Stateful<Div> {
        self.focus.wrap(button, &id.into(), self.cx)
    }

    fn control(
        &self,
        id: SharedString,
        glyph: IconName,
        label: Option<SharedString>,
        tooltip: SharedString,
        enabled: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let selector = id.clone();
        let button = control_button(id.clone(), glyph, label, tooltip, enabled, on_click)
            .debug_selector(move || selector.to_string());
        self.focusable(button, id)
    }
}

pub struct ToolbarHandlers<'a> {
    pub toolbar: &'a ToolbarHandler,
    pub command: &'a CommandHandler,
    pub remote: &'a RemoteHandler,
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
    match shortcut_id.and_then(|shortcut_id| state.shortcuts.chord_label(shortcut_id)) {
        Some(chord) => copy::with_shortcut(label, &chord).into(),
        None => SharedString::from(label.to_owned()),
    }
}

fn toolbar_button(
    action: ToolbarAction,
    state: &ToolbarState,
    on_action: &ToolbarHandler,
) -> Stateful<Div> {
    let label = action.label();
    state.control(
        toolbar_action_id(action.slug()),
        toolbar_glyph(action),
        action.labelled(state.compact).then(|| SharedString::from(label)),
        tooltip(label, action.shortcut_id(), state),
        action.enabled(state.readiness),
        action_click(on_action, action),
    )
}

fn command_run_button(
    kind: CommandKind,
    state: &ToolbarState,
    on_action: &CommandHandler,
) -> Stateful<Div> {
    let label = kind.label();
    let (glyph, shown, action, enabled) = if state.readiness.running == Some(kind) {
        (IconName::LoaderCircle, label, CommandAction::Run(kind), false)
    } else {
        (command_glyph(kind), label, CommandAction::Run(kind), state.readiness.idle())
    };
    state.control(
        command_run_id(kind.slug()),
        glyph,
        Some(SharedString::from(shown)),
        tooltip(shown, Some(kind.shortcut_id()), state),
        enabled,
        action_click(on_action, action),
    )
}

fn command_button(kind: CommandKind, state: &ToolbarState, handlers: &ToolbarHandlers) -> Div {
    let options = state.control(
        command_options_id(kind.slug()),
        IconName::ChevronDown,
        None,
        SharedString::from(copy::command_options_of(kind.label())),
        state.readiness.idle(),
        action_click(handlers.command, CommandAction::Options(kind)),
    );
    command_host(
        ghost_split(command_run_button(kind, state, handlers.command), options),
        state,
        handlers,
        &[kind],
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
    let chevron = state.control(
        toolbar_action_id(menu.slug()),
        IconName::ChevronDown,
        None,
        SharedString::from(menu.label()),
        menu.enabled(state.readiness),
        action_click(on_menu, MenuAction::Toggle(menu)),
    );
    let panel = (state.open_menu == Some(menu)).then(|| menu_panel(menu, on_menu));
    let dismiss = Rc::clone(on_menu);
    dropdown_host(
        ghost_split(primary, chevron),
        panel,
        theme::TOOLBAR_MENU_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| dismiss(MenuAction::Dismiss, cx),
    )
}

fn cancel_pull_button(state: &ToolbarState, handlers: &ToolbarHandlers) -> Option<Stateful<Div>> {
    (state.readiness.running == Some(CommandKind::Pull)).then(|| {
        state.control(
            SharedString::from(COMMAND_CANCEL_PULL_ID),
            IconName::X,
            Some(SharedString::from(copy::COMMAND_CANCEL_PULL)),
            SharedString::from(copy::COMMAND_CANCEL_PULL),
            true,
            action_click(handlers.command, CommandAction::CancelPull),
        )
    })
}

fn commit_panel(
    field: Stateful<Div>,
    state: &ToolbarState,
    handlers: &ToolbarHandlers,
) -> AnyElement {
    div()
        .debug_selector(|| COMMAND_COMMIT_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_2()
        .child(field)
        .child(
            div()
                .flex()
                .gap_3()
                .child(state.focusable(
                    action_button(
                        COMMAND_COMMIT_CONFIRM_ID,
                        copy::COMMAND_COMMIT_CONFIRM,
                        true,
                        action_click(handlers.command, CommandAction::ConfirmCommit),
                    ),
                    COMMAND_COMMIT_CONFIRM_ID,
                ))
                .child(state.focusable(
                    text_action(
                        COMMAND_COMMIT_CANCEL_ID,
                        copy::COMMAND_CLOSE,
                        true,
                        action_click(handlers.command, CommandAction::CloseCommit),
                    ),
                    COMMAND_COMMIT_CANCEL_ID,
                )),
        )
        .into_any_element()
}

fn commit_button(
    commit_field: Option<Stateful<Div>>,
    state: &ToolbarState,
    handlers: &ToolbarHandlers,
) -> Div {
    let dismiss = Rc::clone(handlers.command);
    dropdown_host(
        toolbar_button(ToolbarAction::Commit, state, handlers.toolbar),
        commit_field.map(|field| commit_panel(field, state, handlers)),
        theme::COMMAND_PANEL_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| dismiss(CommandAction::CloseCommit, cx),
    )
}

pub fn repository_toolbar_actions(
    state: &ToolbarState,
    handlers: &ToolbarHandlers,
    remotes: AnyElement,
    commit_field: Option<Stateful<Div>>,
) -> Div {
    let network = if state.compact {
        vec![
            command_host(
                menu_split(
                    ToolbarMenu::Network,
                    command_run_button(CommandKind::Fetch, state, handlers.command),
                    state,
                    handlers.menu,
                ),
                state,
                handlers,
                &CommandKind::ALL,
            )
            .into_any_element(),
        ]
    } else {
        CommandKind::ALL
            .into_iter()
            .map(|kind| command_button(kind, state, handlers).into_any_element())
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
        .child(commit_button(commit_field, state, handlers))
        .child(menu_split(
            ToolbarMenu::Branch,
            toolbar_button(ToolbarAction::Branch, state, handlers.toolbar),
            state,
            handlers.menu,
        ))
        .child(toolbar_divider())
        .children(network)
        .children(cancel_pull_button(state, handlers))
        .child(remotes)
        .child(toolbar_button(ToolbarAction::Settings, state, handlers.toolbar))
}

fn command_panel(
    panel: &CommandPanelState,
    state: &ToolbarState,
    handlers: &ToolbarHandlers,
) -> AnyElement {
    let on_action = handlers.command;
    let kind = panel.kind;
    let draft = panel.draft;
    let remembered = match kind {
        CommandKind::Fetch => draft.fetch_remote.as_deref(),
        CommandKind::Push => draft.push_remote.as_deref(),
        CommandKind::Pull => None,
    };
    let chosen = default_remote_name(panel.remotes, remembered);
    let branch_name = match panel.branch {
        Some(branch) => branch,
        None => copy::BRANCH_DETACHED,
    };
    let remote_control = if panel.remotes.is_empty() {
        recovery_row(
            copy::COMMAND_NO_REMOTE,
            vec![
                state
                    .focusable(
                        text_action(
                            COMMAND_RETRY_ID,
                            copy::COMMAND_RETRY,
                            true,
                            action_click(on_action, CommandAction::Retry),
                        ),
                        COMMAND_RETRY_ID,
                    )
                    .into_any_element(),
            ],
        )
        .into_any_element()
    } else {
        choice_group(
            COMMAND_REMOTE_ID,
            panel.remotes.iter().map(|remote| {
                let on_click: ClickHandler =
                    Box::new(action_click(handlers.remote, remote.name.clone()));
                (
                    SharedString::from(remote.name.clone()),
                    Some(remote.name.as_str()) == chosen,
                    on_click,
                )
            }),
            state,
        )
    };
    let remote_row = option_row(copy::COMMAND_REMOTE_LABEL, remote_control);
    let rows: Vec<Div> = match kind {
        CommandKind::Fetch => vec![
            remote_row,
            toggle_row(
                copy::COMMAND_PRUNE_LABEL,
                COMMAND_PRUNE_ID,
                draft.fetch_prune,
                CommandAction::TogglePrune,
                state,
                handlers,
            ),
            toggle_row(
                copy::COMMAND_TAGS_LABEL,
                COMMAND_TAGS_ID,
                draft.fetch_tags,
                CommandAction::ToggleTags,
                state,
                handlers,
            ),
        ],
        CommandKind::Pull => {
            let mut rows = vec![
                option_row(
                    copy::COMMAND_POLICY_LABEL,
                    choice_group(
                        COMMAND_POLICY_ID,
                        PULL_POLICIES.into_iter().map(|policy| {
                            let on_click: ClickHandler =
                                Box::new(action_click(on_action, CommandAction::SetPolicy(policy)));
                            (
                                SharedString::from(policy_label(policy)),
                                policy == draft.pull_policy,
                                on_click,
                            )
                        }),
                        state,
                    ),
                ),
                muted_row(copy::PULL_HINT),
                muted_row(copy::command_branch_line(branch_name)),
            ];
            if draft.pull_policy == PullPolicy::Rebase {
                rows.push(muted_row(copy::PULL_REBASE_HINT));
            }
            rows
        }
        CommandKind::Push => vec![
            remote_row,
            muted_row(copy::command_branch_line(branch_name)),
            muted_row(copy::PUSH_HINT),
        ],
    };
    div()
        .debug_selector(|| COMMAND_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_2()
        .children(rows)
        .child(
            div()
                .flex()
                .gap_3()
                .child(state.focusable(
                    action_button(
                        COMMAND_SUBMIT_ID,
                        kind.run_label(),
                        true,
                        action_click(on_action, CommandAction::Submit),
                    ),
                    COMMAND_SUBMIT_ID,
                ))
                .child(state.focusable(
                    text_action(
                        COMMAND_CLOSE_ID,
                        copy::COMMAND_CLOSE,
                        true,
                        action_click(on_action, CommandAction::Close),
                    ),
                    COMMAND_CLOSE_ID,
                )),
        )
        .into_any_element()
}

fn toggle_row(
    label: &'static str,
    id: &'static str,
    on: bool,
    action: CommandAction,
    state: &ToolbarState,
    handlers: &ToolbarHandlers,
) -> Div {
    let switch = toggle(id, on, true, action_click(handlers.command, action))
        .debug_selector(move || id.to_owned());
    option_row(label, state.focusable(switch, id))
}

fn choice_group(
    group: &'static str,
    choices: impl Iterator<Item = (SharedString, bool, ClickHandler)>,
    state: &ToolbarState,
) -> AnyElement {
    segmented_control(
        choices
            .enumerate()
            .map(|(index, (label, active, on_click))| {
                let id = command_choice_id(group, index);
                Segment {
                    focus: state.focus.handle(&id, state.cx),
                    id,
                    label,
                    active,
                    enabled: true,
                    on_click,
                }
            })
            .collect(),
    )
    .into_any_element()
}

fn command_host(
    trigger: Div,
    state: &ToolbarState,
    handlers: &ToolbarHandlers,
    owns: &[CommandKind],
) -> Div {
    let panel = state
        .command_panel
        .as_ref()
        .filter(|panel| owns.contains(&panel.kind))
        .map(|panel| command_panel(panel, state, handlers));
    let dismiss = Rc::clone(handlers.command);
    dropdown_host(
        trigger,
        panel,
        theme::COMMAND_PANEL_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| dismiss(CommandAction::Close, cx),
    )
}
