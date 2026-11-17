use gpui::{AsyncApp, Context, WeakEntity};
use shared_errors::Result;

use super::RepositoryView;
use crate::jobs::track;

impl RepositoryView {
    pub(super) fn spawn_tracked<T: 'static>(
        &self,
        label: &'static str,
        work: impl Future<Output = Result<T>> + 'static,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, Result<T>, &mut Context<Self>) + 'static,
    ) {
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, label, work, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    apply(view, outcome, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }
}
