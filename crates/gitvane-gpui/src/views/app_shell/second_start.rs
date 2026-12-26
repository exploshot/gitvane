use gitvane_core::app_instance::{HandOver, Incoming};
use gpui::{AsyncApp, Context, WeakEntity, Window};
use shared_errors::Result;
use tokio::sync::mpsc::Receiver;

use super::AppShell;
use crate::copy;

impl AppShell {
    pub fn follow_second_starts(
        &mut self,
        heard: Result<Receiver<Incoming>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let mut heard = match heard {
            Ok(heard) => heard,
            Err(error) => return self.report(copy::SECOND_START_UNHEARD, error, cx),
        };
        let handle = window.window_handle();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Some(incoming) = heard.recv().await {
                let raised = handle.update(cx, |_, window, cx| {
                    cx.activate(true);
                    window.activate_window();
                });
                let taken = this.update(cx, |shell, cx| shell.take_over(incoming.answer(), cx));
                if let Err(error) = raised.and(taken) {
                    tracing::warn!(%error, "a second start reached no window");
                }
            }
        })
        .detach();
    }

    fn take_over(&mut self, request: Result<HandOver>, cx: &mut Context<Self>) {
        match request {
            Ok(HandOver::Show) => {}
            Ok(HandOver::Folder(path)) => {
                self.dashboard.update(cx, |dashboard, cx| dashboard.open_path(path, cx))
            }
            Ok(HandOver::Link(url)) => {
                if !self.show_linked(&url, cx) {
                    self.messages.update(cx, |messages, cx| {
                        messages.push(copy::HANDED_LINK_NOT_SHOWN, Some(url), cx)
                    });
                }
            }
            Err(error) => self.report(copy::HANDED_OVER_REFUSED, error, cx),
        }
    }
}
