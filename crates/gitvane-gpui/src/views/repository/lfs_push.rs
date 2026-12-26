use std::path::{Path, PathBuf};
use std::rc::Rc;

use git_engine::LfsPermission;
use gpui::prelude::*;
use gpui::{App, Context};
use shared_errors::Error;
use workspace_runtime::transport::TransportOperation;

use super::RepositoryView;
use crate::model::CommandPlan;
use crate::organisms::LfsConsent;

impl RepositoryView {
    pub(super) fn ask_about_lfs_push(
        &mut self,
        error: &Error,
        path: &Path,
        plan: &CommandPlan,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.lfs_push_consent.is_some() {
            return false;
        }
        let Some(permission) = LfsPermission::asked_by(error) else { return false };
        let Some(allowance) = permission.push_allowance() else { return false };
        let mut retry = plan.clone();
        let TransportOperation::PushRefspec { request } = &mut retry.operation else {
            return false;
        };
        if request.lfs_allowed.contains(&allowance) {
            return false;
        }
        request.lfs_allowed.push(allowance);
        let weak = cx.weak_entity();
        let on_decide = Rc::new(move |answer: Option<(PathBuf, CommandPlan)>, cx: &mut App| {
            if let Some(entity) = weak.upgrade() {
                entity.update(cx, |view, cx| view.decide_lfs_push(answer, cx));
            }
        });
        let answer = (path.to_path_buf(), retry);
        self.lfs_push_consent = Some(LfsConsent::for_push(&permission, answer, on_decide, cx));
        cx.notify();
        true
    }

    fn decide_lfs_push(&mut self, answer: Option<(PathBuf, CommandPlan)>, cx: &mut Context<Self>) {
        self.lfs_push_consent = None;
        if let Some((path, plan)) = answer
            && self.commands.running().is_none()
        {
            self.spawn_command_at(path, vec![plan], None, cx);
        }
        cx.notify();
    }
}
