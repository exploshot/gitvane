use crate::model::{RepositoryKind, WriteAction};
use crate::molecules::content_layout as layout;
use std::collections::HashSet;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, FocusHandle, KeyDownEvent, MouseButton, Pixels, Point, Role,
    ScrollHandle, SharedString, div, px, rgb,
};

use crate::atoms::{
    ClickHandler, IconButtonKind, IconName, SurfaceVariant, icon_button, press, press_if,
    scrolled_rows, surface, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    REPOSITORY_SIDEBAR_CURSOR_ID, REPOSITORY_SIDEBAR_SCROLL_ID, REPOSITORY_SIDEBAR_SELECTOR,
    SIDEBAR_EMPTY_SELECTOR, SIDEBAR_SECTION_PREFIX, SIDEBAR_STICKY_SECTION_PREFIX,
    remote_menu_selector,
};
use crate::model::{
    HeadChip, ManagementAction, ManagementTab, RefEntry, RefRowKind, RefRowView, RefSection,
    RefSectionKind, SectionStates, SidebarRow, SidebarTarget, SplitLayout, StashDropPrompt,
    StashDropStep, StashRowAction, remote_name_row_id, stash_index, sticky_section,
};
use crate::molecules::{
    BranchDropWiring, ContextRequest, STASH_ROW_GROUP, SectionAction, SectionArrange, SectionMenu,
    SectionMove, SidebarHeader, arrangeable_section, branch_drag_source, empty_state,
    group_heading, head_chip, ref_folder_row, ref_row, remote_fetch_button, section_header,
    sidebar_header, sidebar_rail, stash_drop_confirm, stash_row_actions, stash_row_button,
    subtree_pull_button,
};
use crate::theme;
use gpui_base::v_flex;

pub type SelectRef = Rc<dyn Fn(&str, &mut App)>;
pub type ToggleSidebar = Rc<dyn Fn(&mut App)>;
pub type ToggleSection = Rc<dyn Fn(RefSectionKind, &mut App)>;
pub type ToggleFolder = Rc<dyn Fn(&str, &mut App)>;
pub type FetchRemote = Rc<dyn Fn(&str, &mut App)>;
pub type RowAction = Rc<dyn Fn(&str, &mut App)>;
pub type StashDropHandler = Rc<dyn Fn(StashDropStep, &str, &mut App)>;
pub type SectionActionHandler = Rc<dyn Fn(ManagementAction, &mut App)>;
pub type OpenHeaderMenu = Rc<dyn Fn(Point<Pixels>, &mut App)>;
pub type SidebarKeyHandler = Rc<dyn Fn(&KeyDownEvent, &mut App)>;
pub type SidebarCursorHandler = Rc<dyn Fn(&SidebarTarget, &mut App)>;

fn leaf_row(
    row: &RefRowView,
    depth: usize,
    selected: Option<&str>,
    indented: bool,
    confirming: Option<&StashDropPrompt>,
    kind: RepositoryKind,
    actions: &SidebarActions,
) -> Div {
    let refused = move |action| kind.refusal(action).map(SharedString::from);
    let stash = stash_index(&row.id).filter(|_| row.kind == RefRowKind::Stash);
    let container = div()
        .group(STASH_ROW_GROUP)
        .relative()
        .pl(px(theme::REF_ROW_INDENT_PX * depth as f32))
        .flex()
        .items_center();
    if let (Some(prompt), Some(_)) = (confirming, stash) {
        let decide = Rc::clone(&actions.stash_drop);
        let target = row.id.clone();
        let check = (prompt.check.confirmable, prompt.detail());
        return container.child(stash_drop_confirm(&row.id, check, move |confirmed, cx| {
            let step = if confirmed { StashDropStep::Confirm } else { StashDropStep::Cancel };
            decide(step, &target, cx)
        }));
    }
    let handler = Rc::clone(&actions.select);
    let request = Rc::clone(&actions.context);
    let (id, context_id) = (row.id.clone(), row.id.clone());
    let ref_row = ref_row(
        row,
        selected == Some(row.id.as_str()),
        indented,
        move |_, _, cx| handler(&id, cx),
        move |event, _, cx| request(&context_id, event.position, cx),
    );
    let ref_row = match row.kind {
        RefRowKind::LocalBranch => {
            actions.branch_drop.target(branch_drag_source(ref_row, &row.id, &row.label), &row.id)
        }
        RefRowKind::Worktree => branch_drag_source(ref_row, &row.id, &row.label),
        RefRowKind::RemoteBranch => actions.branch_drop.target(ref_row, &row.id),
        _ => ref_row,
    };
    let pull = (row.kind == RefRowKind::Subtree).then(|| {
        let act = Rc::clone(&actions.row_action);
        let target = row.id.clone();
        subtree_pull_button(&row.id, refused(WriteAction::Submodule), move |_, _, cx| {
            act(&target, cx)
        })
    });
    let stash_buttons = stash.map(|index| {
        stash_row_actions(
            &row.id,
            StashRowAction::ALL.into_iter().map(move |action| {
                let section = Rc::clone(&actions.section_action);
                let ask = Rc::clone(&actions.stash_drop);
                let target = row.id.clone();
                stash_row_button(action, &row.id, refused(WriteAction::Stash), move |_, _, cx| {
                    match action.management(index) {
                        Some(step) => section(step, cx),
                        None => ask(StashDropStep::Ask, &target, cx),
                    }
                })
            }),
        )
    });
    container.child(layout::flexible().child(ref_row)).children(pull).children(stash_buttons)
}

fn heading_row(
    kind: RefSectionKind,
    heading: &str,
    can_fetch: bool,
    actions: &SidebarActions,
) -> Div {
    let fetch = (kind == RefSectionKind::Remotes).then(|| {
        let fetch = Rc::clone(&actions.fetch_remote);
        let remote = heading.to_owned();
        remote_fetch_button(heading, press_if(can_fetch, move |_, _, cx| fetch(&remote, cx)))
    });
    let row = group_heading(heading, fetch);
    if kind != RefSectionKind::Remotes {
        return row;
    }
    let context = Rc::clone(&actions.context);
    let id = remote_name_row_id(heading);
    let menu_context = Rc::clone(&context);
    let menu_id = id.clone();
    row.child(icon_button(
        remote_menu_selector(heading),
        IconName::Ellipsis,
        copy::SIDEBAR_REMOTE_ACTIONS.as_str(),
        IconButtonKind::Compact,
        press(move |event, _, cx| {
            cx.stop_propagation();
            menu_context(&menu_id, event.position(), cx)
        }),
    ))
    .on_mouse_down(MouseButton::Right, move |event, _, cx| context(&id, event.position, cx))
}

fn entry_row(
    entry: &RefEntry,
    indented: bool,
    frame: &SidebarFrame,
    actions: &SidebarActions,
) -> Div {
    match entry {
        RefEntry::Folder(folder) => {
            let toggle = Rc::clone(&actions.toggle_folder);
            let context = Rc::clone(&actions.context);
            let key = folder.key.clone();
            let context_key = key.clone();
            let target = SidebarTarget::Folder(key.clone());
            let row = ref_folder_row(
                folder,
                move |_, _, cx| toggle(&key, cx),
                move |event, _, cx| context(&context_key, event.position, cx),
            );
            focus_marked(row, target, folder.name.clone(), frame)
        }
        RefEntry::Leaf { row, depth } => {
            let confirming = frame.confirming_stash.filter(|prompt| prompt.row == row.id);
            let kind = frame.kind;
            let leaf = leaf_row(row, *depth, frame.selected, indented, confirming, kind, actions);
            focus_marked(leaf, SidebarTarget::Row(row.id.clone()), row.label.clone(), frame)
        }
    }
}

fn sidebar_row(
    row: &SidebarRow,
    frame: &SidebarFrame,
    actions: &SidebarActions,
) -> Option<AnyElement> {
    Some(match row {
        SidebarRow::Header { index } => {
            let section = frame.sections.get(*index)?;
            header(
                SIDEBAR_SECTION_PREFIX,
                *index,
                section,
                section.expanded(frame.section_states),
                frame,
                actions,
            )
            .into_any_element()
        }
        SidebarRow::Heading { kind, label } => {
            heading_row(*kind, label, frame.can_fetch, actions).into_any_element()
        }
        SidebarRow::Entry { entry, indented } => {
            entry_row(entry, *indented, frame, actions).into_any_element()
        }
    })
}

fn focus_marked(
    element: impl IntoElement,
    target: SidebarTarget,
    name: impl Into<SharedString>,
    frame: &SidebarFrame,
) -> Div {
    let name = name.into();
    let focused = frame.cursor() == Some(&target);
    let place = frame.navigation.as_ref().map(|navigation| Rc::clone(&navigation.on_cursor));
    div()
        .relative()
        .when_some(place, |wrapper, place| {
            wrapper.on_mouse_down(MouseButton::Left, move |_, _, cx| place(&target, cx))
        })
        .child(element)
        .when(focused, |wrapper| {
            wrapper.child(
                div()
                    .id(REPOSITORY_SIDEBAR_CURSOR_ID)
                    .role(Role::ListItem)
                    .aria_label(name)
                    .aria_active_descendant()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .shadow(vec![theme::focus_ring_shadow()]),
            )
        })
}

fn header(
    prefix: &'static str,
    index: usize,
    section: &RefSection,
    expanded: bool,
    frame: &SidebarFrame,
    actions: &SidebarActions,
) -> Div {
    let toggle = Rc::clone(&actions.toggle_section);
    let kind = section.kind;
    let action = section_action_spec(kind).map(|(icon, label, action)| {
        let handler = Rc::clone(&actions.section_action);
        SectionAction {
            icon,
            label: label.into(),
            on_click: Box::new(move |_, _, cx| handler(action, cx)),
        }
    });
    let row = section_header(
        prefix,
        index,
        section.kind.title(),
        section.count_label().map(Into::into),
        expanded,
        move |_, _, cx| toggle(kind, cx),
        action,
    );
    let arrange = SectionArrange {
        kind,
        on_move: Rc::clone(&actions.move_section),
        on_menu: Rc::clone(&actions.open_section_menu),
    };
    let target = SidebarTarget::Section(kind);
    focus_marked(arrangeable_section(row, arrange), target, kind.title(), frame)
}

fn section_action_spec(kind: RefSectionKind) -> Option<(IconName, &'static str, ManagementAction)> {
    match kind {
        RefSectionKind::Stashes => Some((
            IconName::Plus,
            copy::ACTION_STASH_CHANGES.as_str(),
            ManagementAction::Open(ManagementTab::Stashes),
        )),
        RefSectionKind::Worktrees => Some((
            IconName::FolderTree,
            copy::SECTION_ACTION_WORKTREES.as_str(),
            ManagementAction::Open(ManagementTab::Worktrees),
        )),
        RefSectionKind::Submodules => Some((
            IconName::RefreshCw,
            copy::SECTION_ACTION_SUBMODULES.as_str(),
            ManagementAction::RefreshSubmodules,
        )),
        RefSectionKind::Subtrees => Some((
            IconName::Plus,
            copy::ACTION_ADD_SUBTREE.as_str(),
            ManagementAction::ToggleSubtreeForm,
        )),
        RefSectionKind::RemoteHost
        | RefSectionKind::PullRequests
        | RefSectionKind::Branches
        | RefSectionKind::Remotes
        | RefSectionKind::Tags => None,
    }
}

fn sticky_header(frame: &SidebarFrame, actions: &SidebarActions) -> Option<Div> {
    let scrolled = f32::from(frame.scroll.offset().y);
    let headers = frame
        .rows
        .iter()
        .enumerate()
        .filter_map(|(position, row)| match row {
            SidebarRow::Header { index } => Some((position, *index, frame.sections.get(*index)?)),
            SidebarRow::Heading { .. } | SidebarRow::Entry { .. } => None,
        })
        .collect::<Vec<_>>();
    let tops = headers
        .iter()
        .map(|(position, ..)| *position as f32 * theme::sized(theme::ROW_H_PX) + scrolled)
        .collect::<Vec<f32>>();
    let sticky = sticky_section(&tops, 0.0, theme::sized(theme::TABLE_HEADER_H_PX))?;
    let (_, index, entry) = headers.get(sticky.index)?;
    let expanded = entry.expanded(frame.section_states);
    Some(
        div()
            .absolute()
            .top(px(sticky.offset_px))
            .left_0()
            .right_0()
            .h(px(theme::sized(theme::TABLE_HEADER_H_PX)))
            .bg(rgb(theme::palette().panel_background))
            .border_b_1()
            .border_color(rgb(theme::palette().border))
            .child(header(SIDEBAR_STICKY_SECTION_PREFIX, *index, entry, expanded, frame, actions)),
    )
}

pub struct SidebarActions {
    pub select: SelectRef,
    pub context: ContextRequest,
    pub toggle: ToggleSidebar,
    pub new_branch: ToggleSidebar,
    pub toggle_section: ToggleSection,
    pub toggle_folder: ToggleFolder,
    pub fetch_remote: FetchRemote,
    pub row_action: RowAction,
    pub stash_drop: StashDropHandler,
    pub open_menu: OpenHeaderMenu,
    pub move_section: SectionMove,
    pub open_section_menu: SectionMenu,
    pub section_action: SectionActionHandler,
    pub branch_drop: BranchDropWiring,
}

pub struct SidebarNavigation<'a> {
    pub handle: &'a FocusHandle,
    pub cursor: Option<&'a SidebarTarget>,
    pub on_key: SidebarKeyHandler,
    pub on_cursor: SidebarCursorHandler,
}

pub struct SidebarFrame<'a> {
    pub name: Option<&'a str>,
    pub path: Option<&'a str>,
    pub chip: Option<&'a HeadChip>,
    pub sections: &'a [RefSection],
    pub rows: &'a [SidebarRow],
    pub selected: Option<&'a str>,
    pub layout: &'a SplitLayout,
    pub scroll: &'a ScrollHandle,
    pub section_states: &'a SectionStates,
    pub collapsed_folders: &'a HashSet<String>,
    pub confirming_stash: Option<&'a StashDropPrompt>,
    pub can_fetch: bool,
    pub can_open_menu: bool,
    pub kind: RepositoryKind,
    pub navigation: Option<SidebarNavigation<'a>>,
}

impl SidebarFrame<'_> {
    fn cursor(&self) -> Option<&SidebarTarget> {
        self.navigation.as_ref().and_then(|navigation| navigation.cursor)
    }
}

pub fn repository_sidebar(filter: Div, frame: &SidebarFrame, actions: &SidebarActions) -> Div {
    let collapsed = frame.layout.is_collapsed();
    let toggle = Rc::clone(&actions.toggle);
    let header = sidebar_header(
        SidebarHeader { name: frame.name, path: frame.path, collapsed },
        move |_, _, cx| toggle(cx),
        header_button(frame.chip.is_some(), &actions.new_branch),
        menu_button(frame.can_open_menu, &actions.open_menu),
    );
    let shell = surface(SurfaceVariant::Island)
        .debug_selector(|| REPOSITORY_SIDEBAR_SELECTOR.to_owned())
        .flex_none()
        .w(px(frame.layout.rendered_width()))
        .h_full()
        .child(header);
    if collapsed {
        return shell.child(rail(frame, actions));
    }
    let rows = frame.rows;
    let window = scrolled_rows(frame.scroll, rows.len(), theme::sized(theme::ROW_H_PX));
    let body = if frame.sections.is_empty() {
        empty_state(
            copy::SIDEBAR_EMPTY,
            Some(copy::SIDEBAR_EMPTY_DETAIL.into()),
            SIDEBAR_EMPTY_SELECTOR,
        )
        .px(px(theme::SPACE_16_PX))
        .into_any_element()
    } else {
        gpui_base::v_flex()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .when_some(frame.navigation.as_ref(), |body, navigation| {
                let handle = navigation.handle.clone();
                let on_key = Rc::clone(&navigation.on_key);
                body.track_focus(navigation.handle)
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        window.focus(&handle, cx)
                    })
                    .on_key_down(move |event, _, cx| on_key(event, cx))
            })
            .child(
                virtual_list(
                    REPOSITORY_SIDEBAR_SCROLL_ID,
                    frame.scroll,
                    rows.len(),
                    window.clone(),
                    theme::sized(theme::ROW_H_PX),
                    rows.get(window)
                        .into_iter()
                        .flatten()
                        .filter_map(|row| sidebar_row(row, frame, actions))
                        .collect(),
                )
                .pb(px(theme::SIDEBAR_BOTTOM_PADDING_PX)),
            )
            .children(sticky_header(frame, actions))
            .into_any_element()
    };
    shell
        .child(
            v_flex()
                .flex_none()
                .gap(px(theme::SPACE_8_PX))
                .p(px(theme::SPACE_8_PX))
                .border_b_1()
                .border_color(rgb(theme::palette().border))
                .children(frame.chip.map(|chip| {
                    let select = Rc::clone(&actions.select);
                    let id = chip.id.clone();
                    head_chip(chip, move |_, _, cx| select(&id, cx))
                }))
                .child(filter),
        )
        .child(body)
}

fn rail(frame: &SidebarFrame, actions: &SidebarActions) -> Div {
    let reveal_button = frame.chip.and_then(|chip| {
        let select = Rc::clone(&actions.select);
        let id = chip.id.clone();
        press(move |_, _, cx| select(&id, cx))
    });
    sidebar_rail(reveal_button)
}

fn menu_button(enabled: bool, open: &OpenHeaderMenu) -> Option<ClickHandler> {
    let open = Rc::clone(open);
    press_if(enabled, move |event, _, cx| open(event.position(), cx))
}

fn header_button(enabled: bool, action: &ToggleSidebar) -> Option<ClickHandler> {
    let action = Rc::clone(action);
    press_if(enabled, move |_, _, cx| action(cx))
}
