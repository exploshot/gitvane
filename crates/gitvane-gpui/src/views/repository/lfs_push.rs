use std::path::{Path, PathBuf};
use std::rc::Rc;

use engine_git::LfsPermission;
use gitvane_core::lore_server::LoreHostQuestion;
use gitvane_core::stack_submission::ConfirmedSubmission;
use gpui::{App, Context};
use shared_errors::Error;
use shared_types::LfsAllowance;
use workspace_runtime::transport::TransportOperation;

use super::RepositoryView;
use crate::atoms::ActionHandler;
use crate::copy;
use crate::model::{CommandPlan, StackPlan, SubtreePushPlan};
use crate::organisms::LfsConsent;

#[derive(Clone)]
pub(super) enum LfsResend {
    Command(Box<CommandPlan>),
    Subtree(Box<SubtreePushPlan>),
    Submission(Box<ConfirmedSubmission>),
    LoreServer(String, Box<CommandPlan>),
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
            Self::LoreServer(..) => return false,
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
        let on_decide = Self::resend_handler(cx);
        let answer = (path.to_path_buf(), resend);
        self.lfs_push_consent = Some(LfsConsent::for_push(&permission, answer, on_decide, cx));
        cx.notify();
        true
    }

    fn resend_handler(cx: &mut Context<Self>) -> ActionHandler<Option<(PathBuf, LfsResend)>> {
        let weak = cx.weak_entity();
        Rc::new(move |answer: Option<(PathBuf, LfsResend)>, cx: &mut App| {
            if let Some(entity) = weak.upgrade() {
                entity.update(cx, |view, cx| view.decide_lfs_push(answer, cx));
            }
        })
    }

    pub(super) fn ask_about_lore_server(
        &mut self,
        error: &Error,
        path: &Path,
        plan: &CommandPlan,
        cx: &mut Context<Self>,
    ) -> bool {
        let asked = LoreHostQuestion::asked_by(error);
        let Some(asked) = asked.filter(|_| self.lfs_push_consent.is_none()) else {
            return false;
        };
        let resend = LfsResend::LoreServer(asked.host.clone(), Box::new(plan.clone()));
        let on_decide = Self::resend_handler(cx);
        let answer = (path.to_path_buf(), resend);
        self.lfs_push_consent = Some(LfsConsent::for_lore_server(&asked, answer, on_decide, cx));
        cx.notify();
        true
    }

    fn resend_to_lore_server(
        &mut self,
        path: PathBuf,
        host: String,
        plan: CommandPlan,
        cx: &mut Context<Self>,
    ) {
        let confirming = self.runtime.confirm_lore_host(host);
        cx.spawn(async move |this, cx| {
            let confirmed = confirming.await;
            let Some(view) = this.upgrade() else { return };
            view.update(cx, |view, cx| match confirmed {
                Ok(()) if view.commands.running().is_none() => {
                    view.spawn_command_at(path, vec![plan], None, cx)
                }
                Ok(()) => {}
                Err(error) => view.report_command_error(copy::LORE_SERVER_FAILED, &error, cx),
            });
        })
        .detach();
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
            Some((path, LfsResend::LoreServer(host, plan))) => {
                self.resend_to_lore_server(path, host, *plan, cx);
            }
            _ => {}
        }
        cx.notify();
    }
}
