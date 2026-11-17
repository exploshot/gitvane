use std::path::PathBuf;
use std::time::SystemTime;

use gpui::{AsyncApp, Context, WeakEntity};
use shared_errors::Result;
use shared_types::repository_insights::OwnershipGaps;

use super::RepositoryView;
use crate::copy;
use crate::messages::{MessageKind, MessageSeverity};
use crate::model::times::{SECONDS_PER_DAY, epoch_seconds};
use crate::model::{Notice, OwnershipEffect};
use crate::theme;

pub(super) const OWNERSHIP_MESSAGE_GROUP: &str = "repository-ownership";
const OWNERSHIP_WINDOW_DAYS: i64 = 90;

impl RepositoryView {
    pub(super) fn load_ownership_gaps(&mut self, cx: &mut Context<Self>) {
        let generation = self.ownership.begin();
        let path = self.path.clone();
        let since = epoch_seconds(SystemTime::now()) - OWNERSHIP_WINDOW_DAYS * SECONDS_PER_DAY;
        let reading = self.runtime.ownership_gaps(path.clone(), since);
        self.spawn_tracked(copy::JOB_LOADING_OWNERSHIP, reading, cx, move |view, outcome, cx| {
            view.apply_ownership_gaps(generation, path, outcome, cx)
        });
    }

    fn apply_ownership_gaps(
        &mut self,
        generation: u64,
        path: PathBuf,
        outcome: Result<OwnershipGaps>,
        cx: &mut Context<Self>,
    ) {
        if path != self.path {
            return;
        }
        match self.ownership.apply(generation, outcome) {
            OwnershipEffect::Stale => {}
            OwnershipEffect::Settled => self.sync_ownership_notice(Vec::new(), cx),
            OwnershipEffect::Building => self.retry_ownership_gaps(generation, path, cx),
            OwnershipEffect::Unavailable(reason) => self.sync_ownership_notice(vec![reason], cx),
            OwnershipEffect::Failed(error) => {
                self.sync_ownership_notice(vec![error.to_string()], cx)
            }
        }
    }

    fn sync_ownership_notice(&mut self, detail: Vec<String>, cx: &mut Context<Self>) {
        let notices = if detail.is_empty() {
            Vec::new()
        } else {
            vec![Notice {
                severity: MessageSeverity::Warning,
                summary: copy::OWNERSHIP_UNAVAILABLE.to_owned(),
                detail,
            }]
        };
        self.sync_notices(OWNERSHIP_MESSAGE_GROUP, MessageKind::OwnershipUnavailable, &notices, cx);
    }

    fn retry_ownership_gaps(&mut self, generation: u64, path: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(theme::OWNERSHIP_RETRY_INTERVAL).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if view.ownership.admits(generation) && view.path == path {
                        view.load_ownership_gaps(cx);
                    }
                });
            }
        })
        .detach();
    }
}
