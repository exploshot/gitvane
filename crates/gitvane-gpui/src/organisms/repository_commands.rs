use crate::model::RepositoryKind;
use crate::model::WriteAction;
use crate::molecules::content_layout as layout;
use crate::symbols;
use std::rc::Rc;
use texts::Caption;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, MouseButton, SharedString, Stateful, Window, div,
    px,
};
use shared_types::RepositoryCommandOptions;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, FocusRing, IconName, TooltipExt, action_click,
    action_press, button, caps_title, control_button, icon_badge, meta_text, muted_text, press_if,
    ref_chip, secondary_button, section_title, text_action, toggle, toolbar_divider,
};
use crate::copy;
use crate::element_ids::{
    COMMAND_CANCEL_ID, COMMAND_CANCEL_PULL_ID, COMMAND_NO_VERIFY_ID, COMMAND_POLICY_ID,
    COMMAND_PRUNE_ID, COMMAND_PUSH_NEW_ID, COMMAND_PUSH_UPSTREAM_ID, COMMAND_REMOTE_ID,
    COMMAND_RETRY_ID, COMMAND_SUBMIT_ID, COMMAND_TAGS_ID, REMOTE_HOST_SELECTOR,
    TOOLBAR_COMPACT_COMMANDS_ID, command_choice_id, command_options_id, command_run_id,
    toolbar_action_id, toolbar_menu_item_id,
};
use crate::model::{
    CommandAction, CommandKind, MenuAction, PULL_POLICIES, PushName, PushQuestion, RefRowKind,
    ToolbarAction, ToolbarMenu, ToolbarReadiness, ToolbarSpace, default_remote_name, policy_hint,
    policy_label,
};
use crate::molecules::{
    DropdownAlign, dropdown_host, ghost_split, open_on_arrows, option_row, radio_row,
    reason_menu_row, recovery_row,
};
use crate::shortcuts::ShortcutRegistry;
use crate::theme;
use gpui_base::v_flex;

pub type CommandHandler = Rc<dyn Fn(CommandAction, &mut App)>;

pub type RemoteHandler = ActionHandler<String>;

pub type ToolbarHandler = ActionHandler<ToolbarAction>;

pub type MenuHandler = ActionHandler<MenuAction>;

pub struct CommandPanelState<'a> {
    pub kind: CommandKind,
    pub draft: &'a RepositoryCommandOptions,
    pub repository: &'a crate::model::RepositoryData,
    pub no_verify: bool,
    pub pull_outcome: &'a [SharedString],
    pub shown_push: Option<(String, String)>,
    pub push_question: Option<&'a PushQuestion>,
}

pub struct ToolbarState<'a> {
    pub readiness: ToolbarReadiness,
    pub command_options_ready: bool,
    pub push_hint: Option<String>,
    pub space: ToolbarSpace,
    pub remote_host: Option<String>,
    pub open_menu: Option<ToolbarMenu>,
    pub command_panel: Option<CommandPanelState<'a>>,
    pub shortcuts: &'a ShortcutRegistry,
    pub focus: &'a FocusRing,
    pub cx: &'a App,
    pub kind: RepositoryKind,
}

impl ToolbarState<'_> {
    fn idle_with_options(&self) -> bool {
        self.readiness.idle() && self.command_options_ready
    }

    fn gated(
        &self,
        action: Option<WriteAction>,
        tooltip: SharedString,
        enabled: bool,
    ) -> (SharedString, bool) {
        match self.kind.refusal_for(action) {
            Some(reason) => (reason.into(), false),
            None => (tooltip, enabled),
        }
    }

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
        let button = control_button(id.clone(), glyph, label, tooltip, press_if(enabled, on_click))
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
    let (hint, enabled) = state.gated(
        action.write_action(),
        tooltip(label, action.shortcut_id(), state),
        action.enabled(state.readiness),
    );
    state.control(
        toolbar_action_id(action.slug()),
        toolbar_glyph(action),
        action.labelled(state.space).then(|| SharedString::from(label)),
        hint,
        enabled,
        action_click(on_action, action),
    )
}

fn command_run_button(
    kind: CommandKind,
    state: &ToolbarState,
    on_action: &CommandHandler,
) -> Stateful<Div> {
    let label = kind.label();
    let glyph = if state.readiness.running == Some(kind) {
        IconName::LoaderCircle
    } else {
        command_glyph(kind)
    };
    let shown = match state.push_hint.as_deref().filter(|_| kind == CommandKind::Push) {
        Some(hint) => tooltip(&copy::with_hint(label, hint), Some(kind.shortcut_id()), state),
        None => tooltip(label, Some(kind.shortcut_id()), state),
    };
    let (hint, enabled) = state.gated(kind.write_action(), shown, state.idle_with_options());
    state.control(
        command_run_id(kind.slug()),
        glyph,
        state.space.command_text().then(|| SharedString::from(label)),
        hint,
        enabled,
        action_click(on_action, CommandAction::Run(kind)),
    )
}

fn command_button(kind: CommandKind, state: &ToolbarState, handlers: &ToolbarHandlers) -> Div {
    let (hint, enabled) = state.gated(
        kind.write_action(),
        copy::command_options_of(kind.label()).into(),
        state.idle_with_options(),
    );
    let options = state.control(
        command_options_id(kind.slug()),
        IconName::ChevronDown,
        None,
        hint,
        enabled,
        action_click(handlers.command, CommandAction::Options(kind)),
    );
    command_host(
        toolbar_action_id(kind.slug()),
        ghost_split(command_run_button(kind, state, handlers.command), options),
        state,
        handlers,
        &[kind],
    )
}

fn menu_panel(menu: ToolbarMenu, kind: RepositoryKind, on_menu: &MenuHandler) -> AnyElement {
    v_flex()
        .p(px(theme::MENU_PADDING_PX))
        .children(menu.items().into_iter().map(|item| {
            let id = toolbar_menu_item_id(&item.slug);
            div()
                .debug_selector({
                    let id = id.clone();
                    move || id.to_string()
                })
                .child(reason_menu_row(
                    id,
                    item.label,
                    kind.refusal_for(item.choice.write_action()).map(Into::into),
                    None,
                    item.destructive,
                    action_click(on_menu, MenuAction::Pick(item.choice)),
                ))
        }))
        .into_any_element()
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
    let open = state.open_menu == Some(menu);
    let opener = action_click(on_menu, MenuAction::Toggle(menu));
    let chevron = chevron
        .when(menu.enabled(state.readiness), |chevron| open_on_arrows(chevron, open, opener));
    let panel = open.then(|| menu_panel(menu, state.kind, on_menu));
    let dismiss = Rc::clone(on_menu);
    dropdown_host(
        toolbar_action_id(menu.slug()),
        ghost_split(primary, chevron),
        panel,
        theme::TOOLBAR_MENU_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| dismiss(MenuAction::Dismiss, cx),
    )
}

pub fn repository_toolbar_actions(
    state: &ToolbarState,
    handlers: &ToolbarHandlers,
    remotes: AnyElement,
) -> Div {
    let lore = state.kind.is_lore();
    let network = if lore {
        CommandKind::ALL
            .into_iter()
            .map(|kind| command_run_button(kind, state, handlers.command).into_any_element())
            .collect()
    } else if state.space.compact() {
        vec![
            command_host(
                TOOLBAR_COMPACT_COMMANDS_ID,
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
    layout::inline(px(theme::SPACE_8_PX))
        .flex_none()
        .children(state.remote_host.clone().map(|location| {
            div()
                .id(REMOTE_HOST_SELECTOR)
                .debug_selector(|| REMOTE_HOST_SELECTOR.to_owned())
                .flex()
                .min_w_0()
                .hint(location.clone())
                .child(
                    icon_badge(IconName::Server, location, BadgeTone::Accent)
                        .max_w(px(theme::REMOTE_LOCATION_MAX_WIDTH_PX)),
                )
        }))
        .child(toolbar_button(ToolbarAction::Refresh, state, handlers.toolbar))
        .child(toolbar_button(ToolbarAction::Commit, state, handlers.toolbar))
        .when(!lore, |bar| {
            bar.child(menu_split(
                ToolbarMenu::Branch,
                toolbar_button(ToolbarAction::Branch, state, handlers.toolbar)
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default()),
                state,
                handlers.menu,
            ))
        })
        .child(toolbar_divider())
        .children(network)
        .children(cancel_pull_button(state, handlers))
        .when(!lore, |bar| bar.child(remotes))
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
    let chosen = match &panel.shown_push {
        Some((remote, _)) if kind == CommandKind::Push => Some(remote.as_str()),
        _ => default_remote_name(&panel.repository.remotes, remembered),
    };
    let groups: Vec<Div> = match kind {
        CommandKind::Fetch => vec![
            remote_group(panel, chosen, state, handlers),
            v_flex()
                .child(toggle_row(
                    copy::COMMAND_PRUNE_LABEL,
                    COMMAND_PRUNE_ID,
                    draft.fetch_prune,
                    CommandAction::TogglePrune,
                    state,
                    handlers,
                ))
                .child(toggle_row(
                    copy::COMMAND_TAGS_LABEL,
                    COMMAND_TAGS_ID,
                    draft.fetch_tags,
                    CommandAction::ToggleTags,
                    state,
                    handlers,
                )),
        ],
        CommandKind::Pull => vec![option_group(
            copy::COMMAND_POLICY_LABEL,
            PULL_POLICIES.into_iter().enumerate().map(|(index, policy)| {
                state.focusable(
                    radio_row(
                        command_choice_id(COMMAND_POLICY_ID, index),
                        policy_label(policy),
                        Some(SharedString::from(policy_hint(policy))),
                        policy == draft.pull_policy,
                        Box::new(action_click(on_action, CommandAction::SetPolicy(policy))),
                    ),
                    command_choice_id(COMMAND_POLICY_ID, index),
                )
            }),
        )],
        CommandKind::Push => vec![
            remote_group(panel, chosen, state, handlers),
            gpui_base::v_flex().child(toggle_row(
                copy::COMMAND_NO_VERIFY_LABEL,
                COMMAND_NO_VERIFY_ID,
                panel.no_verify,
                CommandAction::ToggleNoVerify,
                state,
                handlers,
            )),
        ],
    };
    let submit_remote = (kind == CommandKind::Push).then_some(chosen).flatten();
    layout::column(px(theme::SPACE_12_PX))
        .px(px(theme::SPACE_16_PX))
        .py(px(theme::SPACE_12_PX))
        .child(
            layout::inline(px(theme::SPACE_12_PX))
                .justify_between()
                .child(section_title(kind.label()))
                .children(ref_pair(panel)),
        )
        .child(meta_text(match kind {
            CommandKind::Fetch => copy::FETCH_HINT,
            CommandKind::Pull => copy::PULL_HINT,
            CommandKind::Push if panel.push_question.is_some() => copy::PUSH_ASKS_NAME,
            CommandKind::Push => copy::PUSH_HINT,
        }))
        .children(detached_line(panel).map(meta_text))
        .children((kind == CommandKind::Pull && !panel.pull_outcome.is_empty()).then(|| {
            v_flex()
                .child(caps_title(copy::COMMAND_LAST_PULL))
                .children(panel.pull_outcome.iter().cloned().map(meta_text))
        }))
        .children(groups)
        .child(
            layout::row(px(theme::SPACE_8_PX))
                .justify_end()
                .child(state.focusable(
                    secondary_button(
                        COMMAND_CANCEL_ID,
                        copy::COMMON_CANCEL.as_str(),
                        action_click(on_action, CommandAction::Close),
                    ),
                    COMMAND_CANCEL_ID,
                ))
                .children(submit_buttons(panel, submit_remote, state, on_action)),
        )
        .into_any_element()
}

fn submit_buttons(
    panel: &CommandPanelState,
    submit_remote: Option<&str>,
    state: &ToolbarState,
    on_action: &CommandHandler,
) -> Vec<Stateful<Div>> {
    let submit = |id: &'static str, label: String, action: CommandAction| {
        state.focusable(button(ButtonKind::Primary, id, label, action_press(on_action, action)), id)
    };
    match panel.push_question {
        Some(question) => {
            [(COMMAND_PUSH_UPSTREAM_ID, PushName::Upstream), (COMMAND_PUSH_NEW_ID, PushName::New)]
                .into_iter()
                .map(|(id, name)| {
                    let target = copy::remote_ref(&question.remote, question.destination(name));
                    submit(id, copy::push_as(name, &target), CommandAction::PushAs(name))
                })
                .collect()
        }
        None => vec![submit(
            COMMAND_SUBMIT_ID,
            copy::command_submit(panel.kind.label(), submit_remote),
            CommandAction::Submit,
        )],
    }
}

fn detached_line(panel: &CommandPanelState) -> Option<::texts::Text> {
    match (panel.repository.current_branch(), panel.kind) {
        (Some(_), _) | (None, CommandKind::Fetch) => None,
        (None, CommandKind::Pull) => Some(copy::PULL_DETACHED),
        (None, CommandKind::Push) => Some(copy::PUSH_DETACHED),
    }
}

fn ref_pair(panel: &CommandPanelState) -> Option<Div> {
    let branch = match panel.push_question {
        Some(question) => question.local.as_str(),
        None => panel.repository.current_branch()?,
    };
    let color = |name: &str| Some(panel.repository.branch_color(name));
    let target = match panel.kind {
        CommandKind::Fetch => None,
        CommandKind::Pull => panel.repository.current_upstream().map(str::to_owned),
        CommandKind::Push if panel.push_question.is_some() => None,
        CommandKind::Push => panel
            .shown_push
            .as_ref()
            .map(|(remote, destination)| copy::remote_ref(remote, destination)),
    };
    Some(
        layout::inline(px(theme::SPACE_8_PX))
            .min_w_0()
            .child(ref_chip(branch.to_owned(), color(branch), RefRowKind::LocalBranch))
            .children(target.into_iter().flat_map(|target| {
                [
                    muted_text(symbols::ARROW).into_any_element(),
                    ref_chip(
                        target.clone(),
                        color(&format!("{}{target}", theme::REMOTE_BRANCH_PREFIX)),
                        RefRowKind::RemoteBranch,
                    )
                    .into_any_element(),
                ]
            })),
    )
}

fn option_group(title: impl Into<Caption>, rows: impl Iterator<Item = Stateful<Div>>) -> Div {
    let title: Caption = title.into();
    layout::column(px(theme::SPACE_4_PX)).child(caps_title(title)).children(rows)
}

fn remote_group(
    panel: &CommandPanelState,
    chosen: Option<&str>,
    state: &ToolbarState,
    handlers: &ToolbarHandlers,
) -> Div {
    if panel.repository.remotes.is_empty() {
        return recovery_row(
            copy::COMMAND_NO_REMOTE,
            vec![
                state
                    .focusable(
                        text_action(
                            COMMAND_RETRY_ID,
                            copy::COMMON_RETRY,
                            action_press(handlers.command, CommandAction::Retry),
                        ),
                        COMMAND_RETRY_ID,
                    )
                    .into_any_element(),
            ],
        );
    }
    option_group(
        copy::COMMON_REMOTE,
        panel.repository.remotes.iter().enumerate().map(|(index, remote)| {
            let id = command_choice_id(COMMAND_REMOTE_ID, index);
            state.focusable(
                radio_row(
                    id.clone(),
                    remote.name.clone(),
                    Some(SharedString::from(remote.sanitized_url.clone())),
                    Some(remote.name.as_str()) == chosen,
                    Box::new(action_click(handlers.remote, remote.name.clone())),
                ),
                id,
            )
        }),
    )
}

fn toggle_row(
    label: impl Into<Caption>,
    id: &'static str,
    on: bool,
    action: CommandAction,
    state: &ToolbarState,
    handlers: &ToolbarHandlers,
) -> Div {
    let label: Caption = label.into();
    let switch = toggle(id, on, action_press(handlers.command, action));
    option_row(label, state.focusable(switch, id))
        .justify_between()
        .px(px(theme::SPACE_12_PX))
        .py(px(theme::SPACE_8_PX))
}

fn command_host(
    id: impl Into<ElementId>,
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
        id,
        trigger,
        panel,
        theme::COMMAND_PANEL_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| dismiss(CommandAction::Close, cx),
    )
}
