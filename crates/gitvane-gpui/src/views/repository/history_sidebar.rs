use crate::model::RepositoryKind;
use std::collections::HashSet;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    Context, Entity, EventEmitter, FocusHandle, KeyDownEvent, Pixels, Point, Render, ScrollHandle,
    SharedString, Window, div,
};
use gpui_component::input::InputState;

use crate::atoms::input_field;
use crate::element_ids::{KEY_ESCAPE, SIDEBAR_FILTER_ID};
use crate::model::{
    HeadChip, ManagementAction, RefSection, RefSectionKind, SectionStates, SidebarRow,
    SidebarTarget, SplitLayout, StashDropPrompt, StashDropStep, sidebar_rows,
};
use crate::molecules::{BranchDropValidator, BranchDropWiring};
use crate::organisms::{SidebarActions, SidebarFrame, SidebarNavigation, repository_sidebar};

pub(super) enum HistorySidebarEvent {
    Select(String),
    Context(String, Point<Pixels>),
    ToggleSidebar,
    NewBranch,
    ToggleSection(RefSectionKind),
    ToggleFolder(String),
    FetchRemote(String),
    RowAction(String),
    StashDrop(StashDropStep, String),
    OpenMenu(Point<Pixels>),
    MoveSection(RefSectionKind, RefSectionKind),
    OpenSectionMenu(Point<Pixels>),
    SectionAction(ManagementAction),
    BranchDrop { source: String, target: String, position: Point<Pixels> },
    Key(KeyDownEvent),
    Cursor(SidebarTarget),
    ClearFilter,
}

pub(super) struct SidebarProps {
    pub name: SharedString,
    pub location: Option<String>,
    pub chip: Option<HeadChip>,
    pub sections: Vec<RefSection>,
    pub selected: Option<String>,
    pub layout: SplitLayout,
    pub scroll: ScrollHandle,
    pub section_states: SectionStates,
    pub collapsed_folders: HashSet<String>,
    pub confirming_stash: Option<StashDropPrompt>,
    pub can_fetch: bool,
    pub kind: RepositoryKind,
    pub cursor: Option<SidebarTarget>,
    pub focus: FocusHandle,
    pub filter: Entity<InputState>,
    pub can_drop: BranchDropValidator,
}

impl SidebarProps {
    fn rows(&self) -> Vec<SidebarRow> {
        sidebar_rows(&self.sections, &self.section_states, &self.collapsed_folders)
    }
}

pub(super) struct HistorySidebar {
    props: SidebarProps,
    rows: Vec<SidebarRow>,
}

impl HistorySidebar {
    pub(super) fn new(props: SidebarProps) -> Self {
        let rows = props.rows();
        Self { props, rows }
    }

    pub(super) fn show(&mut self, props: SidebarProps, cx: &mut Context<Self>) {
        let unchanged = self.props.sections == props.sections
            && self.props.section_states == props.section_states
            && self.props.collapsed_folders == props.collapsed_folders;
        if !unchanged {
            self.rows = props.rows();
        }
        self.props = props;
        cx.notify();
    }
}

impl EventEmitter<HistorySidebarEvent> for HistorySidebar {}

impl Render for HistorySidebar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let props = &self.props;
        let entity = cx.entity();
        let field = input_field(&props.filter).debug_selector(|| SIDEBAR_FILTER_ID.to_owned());
        let filter = div()
            .debug_selector(|| SIDEBAR_FILTER_ID.to_owned())
            .child(field)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == KEY_ESCAPE {
                    cx.emit(HistorySidebarEvent::ClearFilter);
                    cx.stop_propagation();
                }
            }));
        let actions = SidebarActions {
            select: forward!(entity; (id: &str) => HistorySidebarEvent::Select(id.to_owned())),
            context: forward!(entity; (id: &str, position: Point<Pixels>) =>
                HistorySidebarEvent::Context(id.to_owned(), position)),
            toggle: forward!(entity; () => HistorySidebarEvent::ToggleSidebar),
            new_branch: forward!(entity; () => HistorySidebarEvent::NewBranch),
            toggle_section: forward!(entity; (kind: RefSectionKind) =>
                HistorySidebarEvent::ToggleSection(kind)),
            toggle_folder: forward!(entity; (key: &str) =>
                HistorySidebarEvent::ToggleFolder(key.to_owned())),
            fetch_remote: forward!(entity; (remote: &str) =>
                HistorySidebarEvent::FetchRemote(remote.to_owned())),
            row_action: forward!(entity; (row: &str) =>
                HistorySidebarEvent::RowAction(row.to_owned())),
            stash_drop: forward!(entity; (step: StashDropStep, row: &str) =>
                HistorySidebarEvent::StashDrop(step, row.to_owned())),
            open_menu: forward!(entity; (position: Point<Pixels>) =>
                HistorySidebarEvent::OpenMenu(position)),
            move_section: forward!(entity; (dragged: RefSectionKind, target: RefSectionKind) =>
                HistorySidebarEvent::MoveSection(dragged, target)),
            open_section_menu: forward!(entity; (position: Point<Pixels>) =>
                HistorySidebarEvent::OpenSectionMenu(position)),
            section_action: forward!(entity; (action: ManagementAction) =>
                HistorySidebarEvent::SectionAction(action)),
            branch_drop: BranchDropWiring {
                can_drop: Rc::clone(&props.can_drop),
                on_drop: forward!(entity;
                (source: &str, target: &str, position: Point<Pixels>) =>
                HistorySidebarEvent::BranchDrop {
                    source: source.to_owned(),
                    target: target.to_owned(),
                    position,
                }),
            },
        };
        let frame = SidebarFrame {
            name: Some(props.name.as_ref()),
            path: props.location.as_deref(),
            chip: props.chip.as_ref(),
            sections: &props.sections,
            rows: &self.rows,
            selected: props.selected.as_deref(),
            layout: &props.layout,
            scroll: &props.scroll,
            section_states: &props.section_states,
            collapsed_folders: &props.collapsed_folders,
            confirming_stash: props.confirming_stash.as_ref(),
            can_fetch: props.can_fetch,
            can_open_menu: true,
            kind: props.kind,
            navigation: Some(SidebarNavigation {
                handle: &props.focus,
                cursor: props.cursor.as_ref(),
                on_key: forward!(entity; (event: &KeyDownEvent) =>
                    HistorySidebarEvent::Key(event.clone())),
                on_cursor: forward!(entity; (target: &SidebarTarget) =>
                    HistorySidebarEvent::Cursor(target.clone())),
            }),
        };
        repository_sidebar(filter, &frame, &actions)
    }
}
