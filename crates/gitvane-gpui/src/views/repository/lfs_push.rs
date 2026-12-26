use std::path::{Path, PathBuf};
use std::rc::Rc;

use git_engine::LfsPermission;
use gitvane_core::stack_submission::ConfirmedSubmission;
use gpui::{App, Context};
use shared_errors::Error;
use shared_types::LfsAllowance;
use workspace_runtime::transport::TransportOperation;

use super::RepositoryView;
use crate::model::{CommandPlan, StackPlan, SubtreePushPlan};
use crate::organisms::LfsConsent;

#[derive(Clone)]
pub(super) enum LfsResend {
    Command(Box<CommandPlan>),
    Subtree(Box<SubtreePushPlan>),
    Submission(Box<ConfirmedSubmission>),
}

impl LfsResend {
    fn allow(&mut self, allowance: LfsAllowance) -> bool {
        let allowed = match self {
            Self::Command(plan) => match &mut plan.operation {
                TransportOperation::PushRefspec { request } => &mut request.lfs_allowed,
                _ => return false,
            },
            Self::Subtree(plan) => &mut plan.request.lfs_allowed,
            Self::Submission(submission) => &mut submission.lfs_allowed,
        };
        if allowed.contains(&allowance) {
            return false;
        }
        allowed.push(allowance);
        true
    }
}

impl RepositoryView {
    pub(super) fn ask_about_lfs_push(
        &mut self,
        error: &Error,
        path: &Path,
        mut resend: LfsResend,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.lfs_push_consent.is_some() {
            return false;
        }
        let Some(permission) = LfsPermission::asked_by(error) else { return false };
        let Some(allowance) = permission.push_allowance() else { return false };
        if !resend.allow(allowance) {
            return false;
        }
        let weak = cx.weak_entity();
        let on_decide = Rc::new(move |answer: Option<(PathBuf, LfsResend)>, cx: &mut App| {
            if let Some(entity) = weak.upgrade() {
                entity.update(cx, |view, cx| view.decide_lfs_push(answer, cx));
            }
        });
        let answer = (path.to_path_buf(), resend);
        self.lfs_push_consent = Some(LfsConsent::for_push(&permission, answer, on_decide, cx));
        cx.notify();
        true
    }

    fn decide_lfs_push(&mut self, answer: Option<(PathBuf, LfsResend)>, cx: &mut Context<Self>) {
        self.lfs_push_consent = None;
        match answer {
            Some((path, LfsResend::Command(plan))) if self.commands.running().is_none() => {
                self.spawn_command_at(path, vec![*plan], None, cx);
            }
            Some((path, LfsResend::Subtree(plan))) if path == self.path => {
                self.spawn_subtree_push(*plan, cx);
            }
            Some((path, LfsResend::Submission(submission))) if path == self.path => {
                self.spawn_stack_plan(StackPlan::Submit(submission), cx);
            }
            _ => {}
        }
        cx.notify();
    }
}
