use std::rc::Rc;

use gpui::{App, Context};

use super::{RepositoryState, RepositoryView};
use crate::model::{RepositorySettingsAction, RepositorySettingsTab};
use crate::organisms::{FetchRemote, ToggleFolder};

pub(super) struct SidebarHandlers {
    pub toggle_folder: ToggleFolder,
    pub fetch_remote: FetchRemote,
    pub fetch_all: Rc<dyn Fn(&mut App)>,
    pub open_settings: Rc<dyn Fn(&mut App)>,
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
            open_settings: Rc::new(move |cx: &mut App| {
                entity.update(cx, |view, cx| {
                    view.settings_action(
                        RepositorySettingsAction::Select(RepositorySettingsTab::General),
                        cx,
                    )
                })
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
