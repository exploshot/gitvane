use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use shared_errors::{Error, FlowRejection, ReleaseRejection, Result};
use shared_types::flow::{FlowExecution, FlowNode, FlowNodeType};
use shared_types::local_checks::LocalCheckStatus;
use shared_types::release_flow::{
    MAX_RELEASE_OUTPUT_BYTES, PromoteBranchChange, PromoteBranchOutcome, PromoteBranchRequest,
    PromotionChange, ReleaseAction, ReleaseAddress, ReleaseEffect, ReleaseObject, ReleasePushRef,
    ReleaseResult, ReleaseRun, ReleaseTagState,
};
use shared_types::{PushRefspecRequest, TagAnnotation, TagCreateRequest};

use crate::flow_execution::{FlowNodeResult, FlowNodeRunner, FlowProgress, OUTCOME_COMPLETED};
use crate::release_host::{ReleaseCommandRequest, ReleaseHost, ReleaseRefState};
use crate::release_service::command_digest;

const TAG_REF_PREFIX: &str = "refs/tags/";
const BRANCH_REF_PREFIX: &str = "refs/heads/";

pub struct ReleaseFlowRunner {
    host: Arc<dyn ReleaseHost>,
}

impl ReleaseFlowRunner {
    pub fn new(host: Arc<dyn ReleaseHost>) -> Self {
        Self { host }
    }
}

fn rejected(reason: ReleaseRejection) -> Error {
    Error::Release { reason }
}

fn mixed() -> Error {
    Error::Flow { reason: FlowRejection::ReleaseMixed }
}

fn run_of(execution: &FlowExecution) -> Result<&ReleaseRun> {
    execution.release.as_deref().ok_or_else(|| rejected(ReleaseRejection::ApprovalNeeded {}))
}

fn approved(execution: &FlowExecution, node_id: &str) -> Result<ReleaseAction> {
    let run = run_of(execution)?;
    let action = run
        .approvals
        .iter()
        .rev()
        .find_map(|approval| approval.plan.steps.iter().find(|step| step.node_id == node_id))
        .map(|step| &step.action)
        .filter(|action| !matches!(action, ReleaseAction::Undecided {}))
        .ok_or_else(|| rejected(ReleaseRejection::ApprovalNeeded {}))?;
    let unseen = referenced(action).into_iter().any(|object| {
        matches!(object, ReleaseObject::ProducedBy(node) if run.results.iter().any(|result| {
            result.node_id == *node
                && matches!(result.effect, ReleaseEffect::ConflictOpened { .. })
        }))
    });
    if unseen {
        return Err(rejected(ReleaseRejection::ApprovalNeeded {}));
    }
    Ok(action.clone())
}

fn referenced(action: &ReleaseAction) -> Vec<&ReleaseObject> {
    match action {
        ReleaseAction::Promote { source, base, .. } => vec![source, base],
        ReleaseAction::Tag { target, .. } => vec![target],
        ReleaseAction::Push { refs, .. } => refs.iter().map(|pushed| &pushed.after).collect(),
        ReleaseAction::Command { commit, .. } => vec![commit],
        ReleaseAction::Fetch { .. } | ReleaseAction::Undecided {} => Vec::new(),
    }
}

fn effects<'a>(
    execution: &'a FlowExecution,
    node_id: &'a str,
) -> Result<impl DoubleEndedIterator<Item = &'a ReleaseEffect>> {
    Ok(run_of(execution)?
        .results
        .iter()
        .filter(move |result| result.node_id == node_id)
        .map(|result| &result.effect))
}

fn resolve(execution: &FlowExecution, object: &ReleaseObject) -> Result<String> {
    let node = match object {
        ReleaseObject::Known(oid) => return Ok(oid.clone()),
        ReleaseObject::ProducedBy(node) => node,
    };
    effects(execution, node)?
        .rev()
        .find_map(|effect| match effect {
            ReleaseEffect::Promoted { after, .. } => Some(after.clone()),
            ReleaseEffect::NothingToPromote { tip, .. } => Some(tip.clone()),
            _ => None,
        })
        .ok_or_else(|| rejected(ReleaseRejection::PlanChanged {}))
}

fn finished(effect: &ReleaseEffect) -> bool {
    matches!(
        effect,
        ReleaseEffect::Fetched { .. }
            | ReleaseEffect::NothingToPromote { .. }
            | ReleaseEffect::Promoted { .. }
            | ReleaseEffect::Tagged { .. }
            | ReleaseEffect::CommandRan { status: LocalCheckStatus::Passed, .. }
    )
}

fn holds(state: &ReleaseRefState, oid: &str) -> bool {
    state.local.as_deref() == Some(oid) || state.remote.as_deref() == Some(oid)
}

fn excerpt(mut output: String) -> String {
    let mut end = output.len().min(MAX_RELEASE_OUTPUT_BYTES);
    while !output.is_char_boundary(end) {
        end -= 1;
    }
    output.truncate(end);
    output
}

struct Step<'a> {
    host: &'a dyn ReleaseHost,
    node_id: &'a str,
    execution: &'a mut FlowExecution,
    progress: &'a dyn FlowProgress,
}

impl Step<'_> {
    async fn record(&mut self, effect: ReleaseEffect) -> Result<()> {
        let at_ms = self.execution.updated_at_ms;
        let node_id = self.node_id.to_owned();
        self.execution
            .release
            .as_deref_mut()
            .ok_or_else(|| rejected(ReleaseRejection::ApprovalNeeded {}))?
            .results
            .push(ReleaseResult { node_id, at_ms, effect });
        self.execution.revision = self
            .execution
            .revision
            .checked_add(1)
            .ok_or(Error::Flow { reason: FlowRejection::SimulationLimit })?;
        self.progress.persist(self.execution).await
    }

    async fn states(&self, remote: &str, names: Vec<String>) -> Result<Vec<ReleaseRefState>> {
        self.host.refs(remote.to_owned(), names).await
    }

    async fn state(&self, remote: &str, name: &str) -> Result<ReleaseRefState> {
        self.states(remote, vec![name.to_owned()])
            .await?
            .pop()
            .ok_or_else(|| rejected(ReleaseRejection::Moved { ref_name: name.to_owned() }))
    }

    async fn fetch(&mut self, address: ReleaseAddress) -> Result<()> {
        let remote = address.remote.clone();
        if self.host.address(remote.clone(), false).await? != address {
            return Err(rejected(ReleaseRejection::AddressChanged { remote }));
        }
        let updated_refs = self.host.fetch(remote.clone()).await?;
        self.record(ReleaseEffect::Fetched { remote, updated_refs }).await
    }

    async fn promote(&mut self, remote: &str, action: ReleaseAction) -> Result<()> {
        let ReleaseAction::Promote {
            source_ref,
            source,
            target_ref,
            local_before,
            base,
            change,
            source_move,
        } = action
        else {
            return Err(rejected(ReleaseRejection::PlanChanged {}));
        };
        let source = resolve(self.execution, &source)?;
        let base = resolve(self.execution, &base)?;
        let open = effects(self.execution, self.node_id)?.rev().find_map(|effect| match effect {
            ReleaseEffect::ConflictOpened { session, worktree_path, before, .. } => {
                Some((session.as_ref().clone(), worktree_path.clone(), before.clone()))
            }
            _ => None,
        });
        if let Some((session, worktree_path, before)) = open {
            let unchanged = matches!(change, PromotionChange::Nothing {});
            if let Some(after) = self.host.finish_conflict(session, worktree_path).await? {
                if unchanged && after != base {
                    return Err(rejected(ReleaseRejection::Moved { ref_name: target_ref }));
                }
                return self.record(ReleaseEffect::Promoted { target_ref, before, after }).await;
            }
        }
        if matches!(change, PromotionChange::Nothing {}) {
            let target = self.state(remote, &target_ref).await?;
            if !holds(&target, &base) {
                return Err(rejected(ReleaseRejection::Moved { ref_name: target_ref }));
            }
            return self.record(ReleaseEffect::NothingToPromote { target_ref, tip: base }).await;
        }
        let target = self.state(remote, &target_ref).await?;
        let merged = match change {
            PromotionChange::FastForward { .. } => target.local.as_ref() == Some(&source),
            PromotionChange::Merge { ref tree, .. } => {
                target.parents == [base.clone(), source.clone()]
                    && target.tree.as_ref() == Some(tree)
            }
            PromotionChange::Conflict { .. } | PromotionChange::Nothing {} => {
                target.parents == [base.clone(), source.clone()]
            }
        };
        if merged && let Some(after) = target.local.clone() {
            return self
                .record(ReleaseEffect::Promoted { target_ref, before: local_before, after })
                .await;
        }
        let from = self.state(remote, &source_ref).await?;
        if !holds(&from, &source) {
            return Err(rejected(ReleaseRejection::Moved { ref_name: source_ref }));
        }
        let unmoved = target.local == local_before || target.local.as_ref() == Some(&base);
        if !unmoved || !holds(&target, &base) {
            return Err(rejected(ReleaseRejection::Moved { ref_name: target_ref }));
        }
        let change = match change {
            PromotionChange::FastForward { .. } => {
                PromoteBranchChange::FastForward { to: source.clone() }
            }
            PromotionChange::Merge { tree, .. } => PromoteBranchChange::Merge {
                base: base.clone(),
                source,
                tree: Some(tree),
                source_move,
            },
            PromotionChange::Conflict { .. } | PromotionChange::Nothing {} => {
                PromoteBranchChange::Merge { base: base.clone(), source, tree: None, source_move }
            }
        };
        let request = PromoteBranchRequest {
            target_ref: target_ref.clone(),
            expected_oid: target.local,
            source_ref,
            change,
        };
        match self.host.promote(request).await? {
            PromoteBranchOutcome::Moved { after: Some(after), .. } => {
                self.record(ReleaseEffect::Promoted { target_ref, before: local_before, after })
                    .await
            }
            PromoteBranchOutcome::Moved { after: None, .. } => {
                Err(rejected(ReleaseRejection::Moved { ref_name: target_ref }))
            }
            PromoteBranchOutcome::Conflicted { session, worktree_path, before, paths } => {
                let branch = target_ref.trim_start_matches(BRANCH_REF_PREFIX).to_owned();
                self.record(ReleaseEffect::ConflictOpened {
                    session,
                    worktree_path: worktree_path.clone(),
                    before,
                    paths,
                })
                .await?;
                Err(rejected(ReleaseRejection::ConflictOpen { branch, worktree_path }))
            }
        }
    }

    async fn tag(&mut self, action: ReleaseAction) -> Result<()> {
        let ReleaseAction::Tag { name, target, message, state } = action else {
            return Err(rejected(ReleaseRejection::PlanChanged {}));
        };
        let target = resolve(self.execution, &target)?;
        let existing = self.state("", &format!("{TAG_REF_PREFIX}{name}")).await?;
        let annotation = match message {
            Some(message) => message,
            None => name.clone(),
        };
        if let Some(object) = existing.local {
            let kept =
                matches!(&state, ReleaseTagState::KeepLocal { object: kept } if *kept == object);
            let ours = existing
                .tag_message
                .as_deref()
                .is_some_and(|found| found.trim() == annotation.trim());
            if existing.peeled.as_ref() != Some(&target) || !(kept || ours) {
                return Err(rejected(ReleaseRejection::TagExists { tag: name, object }));
            }
            return self
                .record(ReleaseEffect::Tagged { name, object, target, created: false })
                .await;
        }
        let outcome = self
            .host
            .tag(TagCreateRequest {
                tag_name: name.clone(),
                target_oid: target.clone(),
                annotation: Some(TagAnnotation { message: annotation }),
                sign: false,
            })
            .await?;
        let object = outcome.tag_oid;
        self.record(ReleaseEffect::Tagged { name, object, target, created: true }).await
    }

    fn pushed_object(&self, pushed: &ReleasePushRef) -> Result<String> {
        let approved = resolve(self.execution, &pushed.after)?;
        if !pushed.ref_name.starts_with(TAG_REF_PREFIX) {
            return Ok(approved);
        }
        run_of(self.execution)?
            .results
            .iter()
            .rev()
            .find_map(|result| match &result.effect {
                ReleaseEffect::Tagged { name, object, target, .. }
                    if pushed.ref_name == format!("{TAG_REF_PREFIX}{name}")
                        && *target == approved =>
                {
                    Some(object.clone())
                }
                _ => None,
            })
            .ok_or_else(|| rejected(ReleaseRejection::PlanChanged {}))
    }

    fn expected_on_server(&self, pushed: &ReleasePushRef) -> Result<Option<String>> {
        let run = run_of(self.execution)?;
        let earlier = run.approvals.iter().rev().find_map(|approval| {
            let steps = &approval.plan.steps;
            let at = steps.iter().position(|step| step.node_id == self.node_id)?;
            Some(&steps[..at])
        });
        let sent = run.results.iter().rev().find_map(|result| match &result.effect {
            ReleaseEffect::Pushed { ref_name, after, .. }
                if *ref_name == pushed.ref_name
                    && earlier.into_iter().flatten().any(|step| step.node_id == result.node_id) =>
            {
                Some(after.clone())
            }
            _ => None,
        });
        Ok(match sent {
            Some(after) => Some(after),
            None => pushed.before.clone(),
        })
    }

    async fn retag(&mut self, pushed: &ReleasePushRef, old: &str) -> Result<()> {
        let target = resolve(self.execution, &pushed.after)?;
        let name = pushed.ref_name.trim_start_matches(TAG_REF_PREFIX).to_owned();
        if self.pushed_object(pushed).is_ok() {
            return Ok(());
        }
        let existing = self.state("", &pushed.ref_name).await?;
        if existing.local.as_deref() == Some(old) {
            self.host.remove_tag(name.clone(), old.to_owned()).await?;
            let object = old.to_owned();
            self.record(ReleaseEffect::TagRemoved { name: name.clone(), object }).await?;
        }
        let message = run_of(self.execution)?
            .approvals
            .iter()
            .rev()
            .flat_map(|approval| &approval.plan.steps)
            .find_map(|step| match &step.action {
                ReleaseAction::Tag { message, .. } => Some(message.clone()),
                _ => None,
            })
            .flatten();
        let target = ReleaseObject::Known(target);
        let state = ReleaseTagState::Create {};
        self.tag(ReleaseAction::Tag { name, target, message, state }).await
    }

    async fn push(&mut self, action: ReleaseAction) -> Result<()> {
        let ReleaseAction::Push { address, refs, hook } = action else {
            return Err(rejected(ReleaseRejection::PlanChanged {}));
        };
        let remote = address.remote.clone();
        if self.host.push_hook(remote.clone()).await? != hook {
            return Err(rejected(ReleaseRejection::AddressChanged { remote }));
        }
        for pushed in refs {
            if let Some(old) = &pushed.replaces {
                self.retag(&pushed, old).await?;
            }
            let after = self.pushed_object(&pushed)?;
            let state = self.state(&remote, &pushed.ref_name).await?;
            let done = effects(self.execution, self.node_id)?.any(|effect| {
                matches!(effect, ReleaseEffect::Pushed { ref_name, after: sent, .. }
                    if *ref_name == pushed.ref_name && *sent == after)
            });
            if done
                && (pushed.ref_name.starts_with(TAG_REF_PREFIX)
                    || state.remote.as_ref() == Some(&after))
            {
                continue;
            }
            if let Some(found) = &pushed.found {
                if state.remote.as_ref() != Some(found) {
                    return Err(rejected(ReleaseRejection::Moved { ref_name: pushed.ref_name }));
                }
                self.record(ReleaseEffect::Pushed {
                    remote: remote.clone(),
                    ref_name: pushed.ref_name,
                    before: pushed.before,
                    after,
                    found_done: true,
                })
                .await?;
                continue;
            }
            if state.local.as_ref() != Some(&after) {
                return Err(rejected(ReleaseRejection::Moved { ref_name: pushed.ref_name }));
            }
            self.record(ReleaseEffect::PushUnknown {
                remote: remote.clone(),
                ref_name: pushed.ref_name.clone(),
                after: Some(after.clone()),
            })
            .await?;
            let expected = self.expected_on_server(&pushed)?;
            let request = PushRefspecRequest {
                expected_address_digest: Some(address.digest.clone()),
                skip_lfs_push: false,
                expected_local_oid: Some(after.clone()),
                remote_name: remote.clone(),
                source_branch: pushed.ref_name.clone(),
                destination_branch: pushed.ref_name.clone(),
                expected_remote_oid: expected.clone(),
                no_verify: false,
                lfs_allowed: Vec::new(),
            };
            let found_done = match self.host.push(request).await {
                Ok(outcome) => outcome.advertised_remote_oid.as_ref() == Some(&after),
                Err(Error::PushOverwriteRefused { observed_remote_oid, .. })
                    if observed_remote_oid.as_ref() == Some(&after) =>
                {
                    true
                }
                Err(error @ Error::PushHookRejected { .. }) => {
                    let ref_name = pushed.ref_name;
                    let detail = error.to_string();
                    self.record(ReleaseEffect::PushNotSent {
                        remote: remote.clone(),
                        ref_name: ref_name.clone(),
                        detail: detail.clone(),
                    })
                    .await?;
                    return Err(rejected(ReleaseRejection::HookRefused { ref_name, detail }));
                }
                Err(
                    error @ (Error::PushNonFastForward { .. } | Error::PushOverwriteRefused { .. }),
                ) => {
                    self.record(ReleaseEffect::PushNotSent {
                        remote: remote.clone(),
                        ref_name: pushed.ref_name,
                        detail: error.to_string(),
                    })
                    .await?;
                    return Err(error);
                }
                Err(error @ Error::PushRejected { .. }) => {
                    let ref_name = pushed.ref_name;
                    let detail = error.to_string();
                    self.record(ReleaseEffect::PushRefused {
                        remote: remote.clone(),
                        ref_name: ref_name.clone(),
                        detail: detail.clone(),
                    })
                    .await?;
                    return Err(rejected(ReleaseRejection::PushRefused { ref_name, detail }));
                }
                Err(error) => return Err(error),
            };
            self.record(ReleaseEffect::Pushed {
                remote: remote.clone(),
                ref_name: pushed.ref_name,
                before: expected,
                after,
                found_done,
            })
            .await?;
        }
        Ok(())
    }

    async fn command(&mut self, action: ReleaseAction) -> Result<()> {
        let ReleaseAction::Command { command, commit, isolation, timeout_secs } = action else {
            return Err(rejected(ReleaseRejection::PlanChanged {}));
        };
        let digest = command_digest(&command);
        let approved = run_of(self.execution)?
            .approvals
            .iter()
            .rev()
            .find(|approval| approval.plan.steps.iter().any(|step| step.node_id == self.node_id))
            .is_some_and(|approval| approval.commands.contains(&digest));
        if !approved {
            let node_id = self.node_id.to_owned();
            return Err(rejected(ReleaseRejection::CommandNotApproved { node_id, digest }));
        }
        let commit = resolve(self.execution, &commit)?;
        let request =
            ReleaseCommandRequest { commit: commit.clone(), command, isolation, timeout_secs };
        let result = self.host.run_command(request, self.progress).await?;
        let status = result.status;
        let passed = matches!(status, LocalCheckStatus::Passed);
        let output = excerpt(result.output_excerpt);
        self.record(ReleaseEffect::CommandRan { commit, status, output }).await?;
        if passed { Ok(()) } else { Err(rejected(ReleaseRejection::CommandFailed {})) }
    }

    async fn run(&mut self, node: &FlowNode) -> Result<()> {
        if node.kind != FlowNodeType::ReleasePush
            && effects(self.execution, &node.id)?.any(finished)
        {
            return Ok(());
        }
        let action = approved(self.execution, &node.id)?;
        match (node.kind, &node.settings.release, action) {
            (FlowNodeType::ReleaseFetch, _, ReleaseAction::Fetch { address }) => {
                self.fetch(address).await
            }
            (
                FlowNodeType::ReleasePromote,
                Some(shared_types::release_flow::FlowReleaseSettings::Promote { remote, .. }),
                action,
            ) => self.promote(remote, action).await,
            (FlowNodeType::ReleaseTag, _, action) => self.tag(action).await,
            (FlowNodeType::ReleasePush, _, action) => self.push(action).await,
            (FlowNodeType::ReleaseCommand, _, action) => self.command(action).await,
            _ => Err(rejected(ReleaseRejection::PlanChanged {})),
        }
    }
}

impl FlowNodeRunner for ReleaseFlowRunner {
    fn admit_repository(&self, repository_path: &str) -> Result<()> {
        git_engine::repository_metadata(repository_path).map(|_| ())
    }

    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async move {
            progress.ensure_active()?;
            if node.kind.is_release() {
                let mut step =
                    Step { host: self.host.as_ref(), node_id: &node.id, execution, progress };
                step.run(node).await?;
            } else if node.kind != FlowNodeType::DeliveryCleanup {
                return Err(mixed());
            }
            Ok(FlowNodeResult::new(OUTCOME_COMPLETED))
        })
    }

    fn integrate<'a>(
        &'a self,
        _execution: &'a FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { Err(mixed()) })
    }
}
