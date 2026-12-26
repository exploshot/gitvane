use std::path::Path;

use gitvane_core::interrupted_write::{InterruptedWrite, Settlement};
use gpui::Context;
use shared_types::TransportOperation;

use super::{RepositoryState, RepositoryView, push_note};
use crate::copy;
use crate::messages::{MessageKey, MessageKind};
use crate::model::{CommandPlan, ComposerAction, ComposerModel};

type Expected = (InterruptedWrite, bool);

impl RepositoryView {
    pub(crate) fn release_draft(&mut self) {
        self.drafts.borrow_mut().keep(self.path.clone(), &self.composer);
        self.composer = ComposerModel::default();
    }

    pub(super) fn expected_commit(&self, path: &Path, action: ComposerAction) -> Option<Expected> {
        let RepositoryState::Ready(data) = &self.state else { return None };
        if path != self.path {
            return None;
        }
        let branch = data.head_branch().map(|branch| branch.name.as_str());
        let write = InterruptedWrite::commit(
            &data.branches,
            branch,
            self.composer.amend(),
            self.composer.summary(),
        )?;
        Some((write, action == ComposerAction::CommitAndPush))
    }

    pub(super) fn expected_push(&self, plan: &CommandPlan) -> Option<Expected> {
        let RepositoryState::Ready(data) = &self.state else { return None };
        let TransportOperation::PushRefspec { request } = &plan.operation else { return None };
        let write = InterruptedWrite::push(
            &data.branches,
            plan.branch(),
            &request.remote_name,
            &request.destination_branch,
        )?;
        Some((write, false))
    }

    pub(super) fn hold_interrupted(
        &mut self,
        expected: Option<Expected>,
        sentence: &'static str,
        cx: &mut Context<Self>,
    ) {
        let group = format!("{}\n{sentence}", self.path.display());
        let key = MessageKey::bare(group.clone(), MessageKind::InterruptedWrite);
        self.messages.update(cx, |messages, cx| messages.push_keyed(key, sentence, None, cx));
        if let Some((write, then_push)) = expected {
            self.drafts.borrow_mut().hold(self.path.clone(), group, write, then_push);
            self.reload(cx);
        }
    }

    pub(super) fn settle_interrupted(&mut self, fresh: bool, cx: &mut Context<Self>) {
        let RepositoryState::Ready(data) = &self.state else { return };
        let Some((group, write, then_push)) = self.drafts.borrow().interrupted(&self.path).cloned()
        else {
            return;
        };
        let Some(settlement) =
            write.settle(&data.branches, |sha| self.graph.detail(sha).map(|(node, _)| node))
        else {
            return;
        };
        if settlement == Settlement::Missing && !fresh {
            return;
        }
        self.drafts.borrow_mut().settled(&self.path);
        let line = match (&write, settlement) {
            (InterruptedWrite::Commit { summary, .. }, Settlement::Arrived) => {
                if self.composer.summary().trim() == summary {
                    self.composer.reset_commit();
                }
                if then_push { copy::COMMIT_ARRIVED_NOT_PUSHED } else { copy::COMMIT_ARRIVED }
            }
            (InterruptedWrite::Commit { .. }, Settlement::Missing) => copy::COMMIT_MISSING,
            (InterruptedWrite::Commit { .. }, Settlement::Unclear) => copy::COMMIT_UNCLEAR,
            (InterruptedWrite::Push { .. }, Settlement::Arrived) => copy::PUSH_ARRIVED,
            (InterruptedWrite::Push { .. }, Settlement::Missing | Settlement::Unclear) => {
                copy::PUSH_MISSING
            }
        };
        let key = MessageKey::bare(group, MessageKind::InterruptedWrite);
        self.messages.update(cx, |messages, cx| messages.dismiss_key(&key, cx));
        push_note(&self.messages, line, None, cx);
    }
}
