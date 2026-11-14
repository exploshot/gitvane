use std::rc::Rc;

use gpui::{App, Context, Pixels, Point};

use super::{RepositoryState, RepositoryView};
use crate::model::{ManagementAction, ManagementTab, RefSectionKind};
use crate::organisms::{FetchRemote, OpenHeaderMenu, SectionActionHandler, ToggleFolder};

pub(super) struct SidebarHandlers {
    pub toggle_folder: ToggleFolder,
    pub fetch_remote: FetchRemote,
    pub fetch_all: Rc<dyn Fn(&mut App)>,
    pub open_menu: OpenHeaderMenu,
    pub section_action: SectionActionHandler,
}

fn section_management_action(kind: RefSectionKind) -> Option<ManagementAction> {
    match kind {
        RefSectionKind::Stashes => Some(ManagementAction::Open(ManagementTab::Stashes)),
        RefSectionKind::Worktrees => Some(ManagementAction::Open(ManagementTab::Worktrees)),
        RefSectionKind::Submodules => Some(ManagementAction::RefreshSubmodules),
        RefSectionKind::Subtrees => Some(ManagementAction::Open(ManagementTab::Subtrees)),
        RefSectionKind::RemoteHost
        | RefSectionKind::Branches
        | RefSectionKind::Remotes
        | RefSectionKind::Tags => None,
    }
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
            section_action: Rc::new(move |kind: RefSectionKind, cx: &mut App| {
                let Some(action) = section_management_action(kind) else {
                    return;
                };
                entity.update(cx, |view, cx| view.management_action(action, cx))
            }),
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
