use std::rc::Rc;

use gpui::{App, Context, Pixels, Point};

use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::model::{
    ManagementAction, ManagementModel, ManagementRefusal, StashDropStep, stash_index,
};
use crate::organisms::{
    BranchDropHandler, FetchRemote, OpenHeaderMenu, RowAction, SectionActionHandler,
    StashDropHandler, ToggleFolder,
};

pub(super) struct SidebarHandlers {
    pub toggle_folder: ToggleFolder,
    pub fetch_remote: FetchRemote,
    pub row_action: RowAction,
    pub stash_drop: StashDropHandler,
    pub fetch_all: Rc<dyn Fn(&mut App)>,
    pub open_menu: OpenHeaderMenu,
    pub section_action: SectionActionHandler,
    pub drop_branch: BranchDropHandler,
}

impl RepositoryView {
    pub(super) fn sidebar_handlers(&self, cx: &mut Context<Self>) -> SidebarHandlers {
        let entity = cx.entity();
        SidebarHandlers {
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
            drop_branch: Rc::new(
                move |source: &str, target: &str, position: Point<Pixels>, cx: &mut App| {
                    entity.update(cx, |view, cx| view.drop_branch(source, target, position, cx))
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
                data.drop_menu_target(source, target, self.commands.running().is_some())
            }
            _ => Err(copy::REFUSAL_TARGET_CHANGED),
        };
        let opened = resolved.is_ok();
        self.open_context_menu(resolved, position, cx);
        if opened {
            self.inspect_rebase_target(cx);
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
}
