use std::path::PathBuf;

use gpui::{Context, EventEmitter};

use super::PullRequestPanel;
use crate::model::LocalPullRequestGroup;

pub struct LocalPullRequestRequested {
    pub path: PathBuf,
    pub id: String,
}

impl EventEmitter<LocalPullRequestRequested> for PullRequestPanel {}

impl PullRequestPanel {
    pub fn set_local_pull_requests(
        &mut self,
        groups: Vec<LocalPullRequestGroup>,
        cx: &mut Context<Self>,
    ) {
        self.local_groups = groups;
        cx.notify();
    }

    pub(super) fn open_local_bucket(&mut self, cx: &mut Context<Self>) {
        self.local_selected = !self.local_selected;
        if self.local_selected {
            self.leave_multiplan();
            self.saved.set_applied(None);
            self.selected = None;
            self.clear_previews();
        }
        cx.notify();
    }
}
