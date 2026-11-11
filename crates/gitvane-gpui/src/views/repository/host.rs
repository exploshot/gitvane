use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, AsyncApp, Context, Div, Pixels, Point, WeakEntity, Window, div};
use shared_errors::Result;
use shared_types::remote_host_specs::{RemoteHostSpecs, RemoteHostSpecsRequest};

use super::{RepositoryView, workers};
use crate::copy;
use crate::element_ids::SPLIT_HANDLE_ID;
use crate::jobs::track;
use crate::model::{Listing, RemoteHostView, SplitSide, remote_host_section};
use crate::molecules::ContextRequest;
use crate::organisms::{SelectRef, ToggleSidebar, repository_sidebar};
use crate::remote::RemoteRuntime;

impl RepositoryView {
    pub(super) fn load_host(&mut self, cx: &mut Context<Self>) {
        let (Some(endpoint), Some(remote)) =
            (workers::remote_endpoint(&self.path), self.runtime.remote().cloned())
        else {
            return;
        };
        match remote.host_summary(&endpoint) {
            Ok(summary) => {
                self.host = Some(RemoteHostView {
                    daemon_version: summary.daemon_version,
                    repositories: summary.repositories,
                    specs: None,
                });
                self.spawn_host_specs(&remote, summary.specs_request, cx);
            }
            Err(error) => self.messages.update(cx, |messages, cx| {
                messages.push(copy::HOST_SUMMARY_FAILED, Some(error.to_string()), cx)
            }),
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
        if let Some(host) = self.host.as_mut() {
            host.specs = Some(Listing::from_read(outcome));
        }
        cx.notify();
    }

    pub(super) fn remote_body(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let on_select: SelectRef = {
            let entity = entity.clone();
            Rc::new(move |id: &str, cx: &mut App| {
                entity.update(cx, |view, cx| view.select(id, cx));
            })
        };
        let on_toggle: ToggleSidebar = {
            let entity = entity.clone();
            Rc::new(move |cx: &mut App| entity.update(cx, |view, cx| view.toggle_sidebar(cx)))
        };
        let on_context: ContextRequest = Rc::new(|_: &str, _: Point<Pixels>, _: &mut App| {});
        let sections: Vec<_> = self.host.iter().map(remote_host_section).collect();
        let sidebar = repository_sidebar(
            div(),
            &sections,
            self.selected.as_deref(),
            &on_select,
            &on_context,
            &self.sidebar,
            &on_toggle,
        );
        let handle = (!self.sidebar.is_collapsed())
            .then(|| self.split_handle(SPLIT_HANDLE_ID, SplitSide::Sidebar, cx));
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(sidebar)
            .children(handle)
            .child(div().flex_1().p_4().children(self.workers_panel(window, cx)))
    }
}
