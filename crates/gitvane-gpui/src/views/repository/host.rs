use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, AsyncApp, Context, Div, Pixels, Point, WeakEntity, Window, div};
use shared_errors::{Error, Result};
use shared_types::remote_host_specs::{RemoteHostSpecs, RemoteHostSpecsRequest};

use super::{RepositoryView, workers};
use crate::atoms::{SurfaceVariant, split_gutter, surface};
use crate::copy;
use crate::element_ids::SPLIT_HANDLE_ID;
use crate::jobs::track;
use crate::model::{
    Listing, ManagementAction, RefSectionKind, RemoteHostState, RemoteHostView, SplitSide,
    StashDropStep,
};
use crate::molecules::BranchDropWiring;
use crate::organisms::{SidebarActions, SidebarFrame, repository_sidebar};
use crate::remote::RemoteRuntime;

impl RepositoryView {
    pub fn host(&self) -> &RemoteHostState {
        &self.host
    }

    pub(super) fn load_host(&mut self, cx: &mut Context<Self>) {
        let (Some(endpoint), Some(remote)) =
            (workers::remote_endpoint(&self.path), self.runtime.remote().cloned())
        else {
            return;
        };
        match remote.host_summary(&endpoint) {
            Err(Error::RemoteSessionUnavailable) => self.host = RemoteHostState::NoSession,
            Ok(summary) => {
                self.host = RemoteHostState::Ready(RemoteHostView {
                    daemon_version: summary.daemon_version,
                    repositories: summary.repositories,
                    specs: None,
                });
                self.spawn_host_specs(&remote, summary.specs_request, cx);
            }
            Err(error) => {
                self.messages.update(cx, |messages, cx| {
                    messages.push(copy::HOST_SUMMARY_FAILED, Some(error.to_string()), cx)
                });
                self.host = RemoteHostState::Unavailable;
            }
        }
    }

    fn spawn_host_specs(
        &self,
        remote: &RemoteRuntime,
        request: RemoteHostSpecsRequest,
        cx: &mut Context<Self>,
    ) {
        let loading = remote.host_specs(request);
        let (messages, jobs) = (self.messages.clone(), self.jobs.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_LOADING_HOST_SPECS, loading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.apply_host_specs(outcome, cx));
            }
        })
        .detach();
    }

    fn apply_host_specs(&mut self, outcome: Result<RemoteHostSpecs>, cx: &mut Context<Self>) {
        if let Err(error) = &outcome {
            self.messages.update(cx, |messages, cx| {
                messages.push(copy::HOST_SPECS_LOAD_FAILED, Some(error.to_string()), cx)
            });
        }
        if let RemoteHostState::Ready(host) = &mut self.host {
            host.specs = Some(Listing::from_read(outcome));
        }
        cx.notify();
    }

    pub(super) fn remote_body(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let actions = SidebarActions {
            select: Rc::new(|_: &str, _: &mut App| {}),
            context: Rc::new(|_: &str, _: Point<Pixels>, _: &mut App| {}),
            toggle: Rc::new({
                let entity = entity.clone();
                move |cx: &mut App| entity.update(cx, |view, cx| view.toggle_sidebar(cx))
            }),
            new_branch: Rc::new(|_: &mut App| {}),
            toggle_folder: Rc::new(|_: &str, _: &mut App| {}),
            fetch_remote: Rc::new(|_: &str, _: &mut App| {}),
            row_action: Rc::new(|_: &str, _: &mut App| {}),
            stash_drop: Rc::new(|_: StashDropStep, _: &str, _: &mut App| {}),
            fetch_all: Rc::new(|_: &mut App| {}),
            open_menu: Rc::new(|_: Point<Pixels>, _: &mut App| {}),
            section_action: Rc::new(|_: ManagementAction, _: &mut App| {}),
            branch_drop: BranchDropWiring {
                can_drop: Rc::new(|_: &str, _: &str, _: &App| false),
                on_drop: Rc::new(|_: &str, _: &str, _: Point<Pixels>, _: &mut App| {}),
            },
            toggle_section: Rc::new({
                let entity = entity.clone();
                move |kind: RefSectionKind, cx: &mut App| {
                    entity.update(cx, |view, cx| view.toggle_section(kind, cx))
                }
            }),
            open_section: Rc::new({
                let entity = entity.clone();
                move |kind: RefSectionKind, cx: &mut App| {
                    entity.update(cx, |view, cx| view.open_section(kind, cx))
                }
            }),
        };
        let sections: Vec<_> = self.host.section().into_iter().collect();
        let name = self.path.file_name().map(|name| name.to_string_lossy());
        let sidebar = repository_sidebar(
            div(),
            &SidebarFrame {
                name: name.as_deref(),
                path: None,
                chip: None,
                sections: &sections,
                selected: self.selected.as_deref(),
                layout: &self.sidebar,
                scroll: &self.sidebar_scroll,
                section_states: &self.section_states,
                collapsed_folders: &self.collapsed_folders,
                confirming_stash: None,
                can_fetch: false,
                can_open_menu: false,
                navigation: None,
            },
            &actions,
        );
        let handle = (!self.sidebar.is_collapsed())
            .then(|| self.split_handle(SPLIT_HANDLE_ID, SplitSide::Sidebar, cx));
        div().flex().flex_1().min_h_0().child(sidebar).child(split_gutter(handle)).child(
            surface(SurfaceVariant::Island).flex_1().p_4().children(self.workers_panel(window, cx)),
        )
    }
}
