use std::rc::Rc;

use gpui::{App, Context, Entity, KeyDownEvent, Pixels, Point, point, px};

use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::model::{
    DropPlan, ManagementAction, ManagementModel, ManagementRefusal, SidebarKey, SidebarStep,
    SidebarStop, SidebarTarget, StashDropStep, sidebar_sections, sidebar_stops, stash_index,
};
use crate::molecules::BranchDropWiring;
use crate::organisms::{
    FetchRemote, OpenHeaderMenu, RowAction, SectionActionHandler, SidebarCursorHandler,
    SidebarKeyHandler, StashDropHandler, ToggleFolder,
};
use crate::theme;

pub(super) struct SidebarHandlers {
    pub toggle_folder: ToggleFolder,
    pub on_key: SidebarKeyHandler,
    pub on_cursor: SidebarCursorHandler,
    pub fetch_remote: FetchRemote,
    pub row_action: RowAction,
    pub stash_drop: StashDropHandler,
    pub fetch_all: Rc<dyn Fn(&mut App)>,
    pub open_menu: OpenHeaderMenu,
    pub section_action: SectionActionHandler,
    pub branch_drop: BranchDropWiring,
}

impl RepositoryView {
    pub(super) fn sidebar_handlers(&self, cx: &mut Context<Self>) -> SidebarHandlers {
        let entity = cx.entity();
        SidebarHandlers {
            on_key: Rc::new({
                let entity = entity.clone();
                move |event: &KeyDownEvent, cx: &mut App| {
                    entity.update(cx, |view, cx| view.sidebar_key(event, cx))
                }
            }),
            on_cursor: Rc::new({
                let entity = entity.clone();
                move |target: &SidebarTarget, cx: &mut App| {
                    entity.update(cx, |view, cx| {
                        view.sidebar_focus.place(target.clone());
                        cx.notify();
                    })
                }
            }),
            toggle_folder: Rc::new({
                let entity = entity.clone();
                move |key: &str, cx: &mut App| {
                    entity.update(cx, |view, cx| view.toggle_folder(key, cx))
                }
            }),
            fetch_remote: Rc::new({
                let entity = entity.clone();
                move |remote: &str, cx: &mut App| {
                    entity.update(cx, |view, cx| view.fetch_remotes(vec![remote.to_owned()], cx))
                }
            }),
            row_action: Rc::new({
                let entity = entity.clone();
                move |row: &str, cx: &mut App| {
                    entity.update(cx, |view, cx| view.pull_subtree_row(row, cx))
                }
            }),
            stash_drop: Rc::new({
                let entity = entity.clone();
                move |step: StashDropStep, row: &str, cx: &mut App| {
                    entity.update(cx, |view, cx| view.step_stash_drop(step, row, cx))
                }
            }),
            fetch_all: Rc::new({
                let entity = entity.clone();
                move |cx: &mut App| entity.update(cx, |view, cx| view.fetch_all_remotes(cx))
            }),
            open_menu: Rc::new({
                let entity = entity.clone();
                move |position: Point<Pixels>, cx: &mut App| {
                    entity.update(cx, |view, cx| view.open_header_menu(position, cx))
                }
            }),
            section_action: Rc::new({
                let entity = entity.clone();
                move |action: ManagementAction, cx: &mut App| {
                    entity.update(cx, |view, cx| view.management_action(action, cx))
                }
            }),
            branch_drop: self.branch_drop_wiring(&entity),
        }
    }

    pub(super) fn branch_drop_wiring(&self, entity: &Entity<Self>) -> BranchDropWiring {
        let validator = entity.clone();
        let dropper = entity.clone();
        BranchDropWiring {
            can_drop: Rc::new(move |source: &str, target: &str, cx: &App| {
                validator.read(cx).can_drop_branch(source, target)
            }),
            on_drop: Rc::new(
                move |source: &str, target: &str, position: Point<Pixels>, cx: &mut App| {
                    dropper.update(cx, |view, cx| view.drop_branch(source, target, position, cx))
                },
            ),
        }
    }

    fn drop_branch(
        &mut self,
        source: &str,
        target: &str,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let resolved = match &self.state {
            RepositoryState::Ready(data) => {
                data.resolve_drop(source, target, self.commands.running().is_some())
            }
            _ => Err(copy::REFUSAL_TARGET_CHANGED),
        };
        match resolved {
            Ok(DropPlan::Integrate { source, target }) => {
                self.spawn_preview(source, target, true, cx)
            }
            Ok(DropPlan::Menu(target)) => {
                self.open_context_menu(Ok(target), position, cx);
                self.inspect_rebase_target(cx);
            }
            Err(reason) => self.open_context_menu(Err(reason), position, cx),
        }
    }

    pub(super) fn can_drop_branch(&self, source: &str, target: &str) -> bool {
        match &self.state {
            RepositoryState::Ready(data) => {
                data.resolve_drop(source, target, self.commands.running().is_some()).is_ok()
            }
            _ => false,
        }
    }

    pub(super) fn can_fetch_remotes(&self) -> bool {
        match &self.state {
            RepositoryState::Ready(data) => {
                !data.remotes.is_empty() && self.commands.running().is_none()
            }
            _ => false,
        }
    }

    fn pull_subtree_row(&mut self, row: &str, cx: &mut Context<Self>) {
        let index = match &self.state {
            RepositoryState::Ready(data) => data
                .subtree_id_prefix(row)
                .ok_or(ManagementRefusal::SubtreeIndex)
                .and_then(|prefix| self.management.subtree_index(prefix)),
            _ => Err(ManagementRefusal::SubtreeIndex),
        };
        match index {
            Ok(index) => self.management_action(ManagementAction::PullSubtree(index), cx),
            Err(refusal) => self.refuse_management(refusal.line(), cx),
        }
    }

    fn step_stash_drop(&mut self, step: StashDropStep, row: &str, cx: &mut Context<Self>) {
        self.confirming_stash = match step {
            StashDropStep::Ask => Some(row.to_owned()),
            StashDropStep::Confirm | StashDropStep::Cancel => None,
        };
        if let (StashDropStep::Confirm, Some(index)) = (step, stash_index(row)) {
            self.plan_stash(index, ManagementModel::drop_stash, cx);
        }
        cx.notify();
    }

    fn fetch_all_remotes(&mut self, cx: &mut Context<Self>) {
        let names = match &self.state {
            RepositoryState::Ready(data) => {
                data.remotes.iter().map(|remote| remote.name.clone()).collect()
            }
            _ => Vec::new(),
        };
        self.fetch_remotes(names, cx);
    }

    fn toggle_folder(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.collapsed_folders.remove(key) {
            self.collapsed_folders.insert(key.to_owned());
        }
        cx.notify();
    }

    fn sidebar_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let (Some(key), RepositoryState::Ready(data)) =
            (SidebarKey::of(&event.keystroke), &self.state)
        else {
            return;
        };
        let sections = sidebar_sections(data, &self.filter);
        let stops = sidebar_stops(&sections, &self.section_states, &self.collapsed_folders);
        match self.sidebar_focus.press(key, &stops) {
            Some(SidebarStep::Moved(stop)) => self.reveal_sidebar_stop(&stop),
            Some(SidebarStep::Toggle(SidebarTarget::Section(kind))) => {
                self.toggle_section(kind, cx)
            }
            Some(SidebarStep::Toggle(SidebarTarget::Folder(folder))) => {
                self.toggle_folder(&folder, cx)
            }
            Some(SidebarStep::Open(SidebarTarget::Row(id))) => self.select(&id, cx),
            Some(SidebarStep::Toggle(SidebarTarget::Row(_)))
            | Some(SidebarStep::Open(SidebarTarget::Section(_) | SidebarTarget::Folder(_)))
            | None => {}
        }
        cx.notify();
    }

    fn reveal_sidebar_stop(&self, stop: &SidebarStop) {
        if stop.rows_above == 0 {
            self.sidebar_scroll.scroll_to_item(stop.section);
            return;
        }
        let Some(section) = self.sidebar_scroll.bounds_for_item(stop.section) else {
            return;
        };
        let viewport = self.sidebar_scroll.bounds();
        let top = f32::from(section.origin.y) + stop.rows_above as f32 * theme::REF_ROW_HEIGHT_PX;
        let bottom = top + theme::REF_ROW_HEIGHT_PX;
        let above = f32::from(viewport.origin.y) - top;
        let below = bottom - f32::from(viewport.origin.y + viewport.size.height);
        let shift = if above > 0.0 { above } else { -below.max(0.0) };
        let offset = self.sidebar_scroll.offset();
        self.sidebar_scroll.set_offset(point(offset.x, offset.y + px(shift)));
    }
}
