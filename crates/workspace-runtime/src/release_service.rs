use sha2::{Digest, Sha256};
use shared_errors::{Error, FlowRejection, ReleaseRejection, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::flow::{FlowDefinition, FlowExecution, FlowNodeType, FlowPackage};
use shared_types::release_flow::{
    FlowReleaseSettings, PromoteBranchChange, PromoteBranchRequest, PromotionChange, ReleaseAction,
    ReleaseApproval, ReleaseEffect, ReleasePlan, ReleasePlanRequest, ReleasePreview,
    ReleaseRecorded, ReleaseRecordedBranch, ReleaseRecordedTag, ReleaseResult, ReleaseRun,
    ReleaseStep,
};

use crate::flow_execution::{self, now_ms};
use crate::flow_service::FlowService;
use crate::flows;
use crate::release_host::ReleaseHost;

const LOCAL_BRANCH_PREFIX: &str = "refs/heads/";
const TAG_PREFIX: &str = "refs/tags/";

pub struct ReleaseStart {
    pub flow_id: String,
    pub version: u32,
    pub repository_path: String,
    pub tag_name: Option<String>,
    pub digest: String,
    pub commands: Vec<String>,
}

impl FlowService {
    pub async fn preview_release(
        &self,
        host: &dyn ReleaseHost,
        flow_id: String,
        version: u32,
        tag_name: Option<String>,
    ) -> Result<(ReleasePreview, String)> {
        let definition = self.saved_release(flow_id, version).await?;
        previewed(host, &definition, PreviewStart { tag_name, ..PreviewStart::default() }).await
    }

    pub async fn start_release(
        &self,
        host: &dyn ReleaseHost,
        request: ReleaseStart,
    ) -> Result<FlowExecution> {
        let ReleaseStart { flow_id, version, repository_path, tag_name, digest, commands } =
            request;
        let definition = self.saved_release(flow_id, version).await?;
        let start = PreviewStart { tag_name, ..PreviewStart::default() };
        let (preview, current) = previewed(host, &definition, start).await?;
        if current != digest {
            return Err(Error::Release { reason: ReleaseRejection::PlanChanged {} });
        }
        if let Some(block) = preview.blocks.into_iter().next() {
            return Err(Error::Release { reason: block.reason });
        }
        approved_commands(&preview.plan, &commands)?;
        let tag_name: Option<String> =
            preview.plan.steps.iter().find_map(|step| match &step.action {
                ReleaseAction::Tag { name, .. } => Some(name.clone()),
                _ => None,
            });
        let target_branch = release_steps(&definition)
            .into_iter()
            .rev()
            .find_map(|step| match step.settings {
                FlowReleaseSettings::Promote { to, .. } => Some(to),
                FlowReleaseSettings::Tag { branch, .. }
                | FlowReleaseSettings::Command { branch, .. } => Some(branch),
                FlowReleaseSettings::Fetch { .. } | FlowReleaseSettings::Push { .. } => None,
            })
            .ok_or(Error::Flow { reason: FlowRejection::Settings })?;
        let title = match &tag_name {
            Some(tag) => format!("{} {tag}", definition.name),
            None => definition.name.clone(),
        };
        let package = FlowPackage {
            repository_path,
            brief: title.clone(),
            title,
            target_branch,
            plan: None,
            multiplan_approval: None,
        };
        let now = now_ms()?;
        let run = ReleaseRun {
            tag_name,
            approvals: vec![ReleaseApproval {
                plan: preview.plan,
                digest,
                approved_at_ms: now,
                commands,
            }],
            results: Vec::new(),
        };
        let id = AgentRunId::generate()?.to_hex();
        let execution = flow_execution::start_release(id, version, definition, package, run, now)?;
        self.admit_and_drive(execution).await
    }

    pub async fn preview_remaining(
        &self,
        host: &dyn ReleaseHost,
        id: String,
    ) -> Result<(ReleasePreview, String)> {
        let execution = self.get(id).await?;
        let run = execution
            .release
            .as_deref()
            .ok_or(Error::Release { reason: ReleaseRejection::ApprovalNeeded {} })?;
        if let Some(remote) = release_remote(&execution.definition) {
            host.fetch(remote).await?;
        }
        let recorded = recorded(run, &execution.current_node_id);
        let start = PreviewStart {
            tag_name: run.tag_name.clone(),
            first_node_id: Some(execution.current_node_id),
            recorded,
        };
        previewed(host, &execution.definition, start).await
    }

    pub async fn resume_release(
        &self,
        host: &dyn ReleaseHost,
        id: String,
        expected_revision: u64,
        digest: Option<String>,
        commands: Vec<String>,
    ) -> Result<FlowExecution> {
        let Some(digest) = digest else {
            return self.resume(id, expected_revision).await;
        };
        let (preview, current) = self.preview_remaining(host, id.clone()).await?;
        if current != digest {
            return Err(Error::Release { reason: ReleaseRejection::PlanChanged {} });
        }
        if let Some(block) = preview.blocks.into_iter().next() {
            return Err(Error::Release { reason: block.reason });
        }
        approved_commands(&preview.plan, &commands)?;
        let mut execution = self.store.get_flow_execution(id.clone()).await?;
        if execution.revision != expected_revision {
            return Err(Error::Flow { reason: FlowRejection::ExecutionChanged });
        }
        let approved_at_ms = now_ms()?;
        execution
            .release
            .as_deref_mut()
            .ok_or(Error::Release { reason: ReleaseRejection::ApprovalNeeded {} })?
            .approvals
            .push(ReleaseApproval { plan: preview.plan, digest, approved_at_ms, commands });
        execution.revision = expected_revision
            .checked_add(1)
            .ok_or(Error::Flow { reason: FlowRejection::SimulationLimit })?;
        execution.updated_at_ms = approved_at_ms;
        let saved = self.store.update_flow_execution(execution, expected_revision).await?;
        self.resume(id, saved.revision).await
    }

    pub async fn close_release(
        &self,
        id: String,
        expected_revision: u64,
        restore: bool,
        host: &dyn ReleaseHost,
    ) -> Result<FlowExecution> {
        let _lock = self
            .store
            .try_lock_flow_execution_driver(&id)?
            .ok_or(Error::Flow { reason: FlowRejection::ExecutionUnavailable })?;
        let mut execution = self.store.get_flow_execution(id).await?;
        if execution.revision != expected_revision {
            return Err(Error::Flow { reason: FlowRejection::ExecutionChanged });
        }
        if restore {
            for result in put_backs(&execution)? {
                let undone = put_back(&result.effect, host).await?;
                let at_ms = now_ms()?;
                let revision = execution.revision;
                execution
                    .release
                    .as_deref_mut()
                    .ok_or(Error::Release { reason: ReleaseRejection::ApprovalNeeded {} })?
                    .results
                    .push(ReleaseResult { node_id: result.node_id, at_ms, effect: undone });
                execution.revision = revision
                    .checked_add(1)
                    .ok_or(Error::Flow { reason: FlowRejection::SimulationLimit })?;
                execution.updated_at_ms = at_ms;
                execution = self.store.update_flow_execution(execution, revision).await?;
            }
        }
        let revision = execution.revision;
        flow_execution::stop(&mut execution, now_ms()?)?;
        self.store.update_flow_execution(execution, revision).await
    }

    async fn saved_release(&self, flow_id: String, version: u32) -> Result<FlowDefinition> {
        flows::ensure_builtin(self.store.as_ref()).await?;
        let record = self.store.get_flow(flow_id).await?;
        if record.summary.archived {
            return Err(Error::Flow { reason: FlowRejection::Checkpoint });
        }
        record
            .versions
            .into_iter()
            .find(|saved| saved.number == version)
            .map(|saved| saved.definition)
            .ok_or(Error::Flow { reason: FlowRejection::VersionNotFound })
    }
}

#[derive(Default)]
struct PreviewStart {
    tag_name: Option<String>,
    first_node_id: Option<String>,
    recorded: ReleaseRecorded,
}

fn release_remote(definition: &FlowDefinition) -> Option<String> {
    release_steps(definition).into_iter().find_map(|step| match step.settings {
        FlowReleaseSettings::Fetch { remote }
        | FlowReleaseSettings::Promote { remote, .. }
        | FlowReleaseSettings::Push { remote } => Some(remote),
        FlowReleaseSettings::Tag { .. } | FlowReleaseSettings::Command { .. } => None,
    })
}

fn recorded_branch<'a>(
    branches: &'a mut Vec<ReleaseRecordedBranch>,
    reference: &str,
) -> Option<&'a mut ReleaseRecordedBranch> {
    let branch = reference.strip_prefix(LOCAL_BRANCH_PREFIX)?;
    let index = match branches.iter().position(|known| known.branch == branch) {
        Some(index) => index,
        None => {
            branches.push(ReleaseRecordedBranch {
                branch: branch.to_owned(),
                commit: None,
                publish: false,
                pushed: false,
                refused: false,
            });
            branches.len() - 1
        }
    };
    branches.get_mut(index)
}

fn moved(known: &mut ReleaseRecordedBranch) {
    known.commit = None;
    known.publish = true;
    known.pushed = false;
    known.refused = false;
}

fn recorded(run: &ReleaseRun, current_node_id: &str) -> ReleaseRecorded {
    let mut branches = Vec::new();
    let mut tag: Option<ReleaseRecordedTag> = None;
    for result in &run.results {
        match &result.effect {
            ReleaseEffect::Promoted { target_ref, after, .. } => {
                if let Some(known) = recorded_branch(&mut branches, target_ref) {
                    moved(known);
                    known.commit = Some(after.clone());
                }
            }
            ReleaseEffect::NothingToPromote { target_ref, tip } => {
                if let Some(known) = recorded_branch(&mut branches, target_ref) {
                    known.commit = Some(tip.clone());
                }
            }
            ReleaseEffect::ConflictOpened { session, .. } => {
                if let Some(known) = recorded_branch(&mut branches, &session.target_ref) {
                    moved(known);
                }
            }
            ReleaseEffect::Tagged { object, target, created, .. } => {
                tag = Some(ReleaseRecordedTag {
                    commit: target.clone(),
                    object: object.clone(),
                    created: *created,
                    pushed: false,
                });
            }
            ReleaseEffect::Pushed { ref_name, .. } if ref_name.starts_with(TAG_PREFIX) => {
                if let Some(tag) = &mut tag {
                    tag.pushed = true;
                }
            }
            ReleaseEffect::Pushed { ref_name, .. } => {
                if let Some(known) = recorded_branch(&mut branches, ref_name) {
                    known.pushed = true;
                }
            }
            ReleaseEffect::PushRefused { ref_name, .. } => {
                if let Some(known) = recorded_branch(&mut branches, ref_name) {
                    known.refused = true;
                }
            }
            _ => {}
        }
    }
    let unrecorded = run
        .approvals
        .iter()
        .rev()
        .find_map(|approval| {
            approval.plan.steps.iter().find(|step| step.node_id == current_node_id)
        })
        .and_then(|step| match &step.action {
            ReleaseAction::Promote { change: PromotionChange::Nothing {}, .. } => None,
            ReleaseAction::Promote { target_ref, .. } => Some(target_ref),
            _ => None,
        });
    if let Some(known) = unrecorded.and_then(|target| recorded_branch(&mut branches, target)) {
        moved(known);
    }
    ReleaseRecorded { branches, tag }
}

async fn previewed(
    host: &dyn ReleaseHost,
    definition: &FlowDefinition,
    start: PreviewStart,
) -> Result<(ReleasePreview, String)> {
    flows::validate(definition)?;
    let steps = release_steps(definition);
    let PreviewStart { tag_name, first_node_id, recorded } = start;
    let first_node_id = match first_node_id {
        Some(node) => node,
        None => steps
            .first()
            .map(|step| step.node_id.clone())
            .ok_or(Error::Flow { reason: FlowRejection::Settings })?,
    };
    let commands = definition.nodes.iter().any(|node| node.kind == FlowNodeType::ReleaseCommand);
    let isolation = if commands { Some(host.isolation().await?) } else { None };
    let request = ReleasePlanRequest { steps, first_node_id, tag_name, isolation, recorded };
    let preview = host.preview(request).await?;
    let plan = serde_json::to_vec(&preview.plan)
        .map_err(|_| Error::Flow { reason: FlowRejection::Settings })?;
    let digest = Sha256::digest(plan).iter().map(|byte| format!("{byte:02x}")).collect();
    Ok((preview, digest))
}

fn unknown_push_of(effect: &ReleaseEffect, reference: &str) -> bool {
    matches!(effect, ReleaseEffect::PushUnknown { ref_name, .. } if ref_name == reference)
}

pub fn settled_results(run: &ReleaseRun) -> Vec<&ReleaseResult> {
    let mut settled: Vec<&ReleaseResult> = Vec::with_capacity(run.results.len());
    for result in &run.results {
        match &result.effect {
            ReleaseEffect::Pushed { ref_name, .. } => {
                settled.retain(|earlier| !unknown_push_of(&earlier.effect, ref_name));
            }
            ReleaseEffect::PushRefused { ref_name, .. }
            | ReleaseEffect::PushNotSent { ref_name, .. } => {
                let attempt =
                    settled.iter().rposition(|earlier| unknown_push_of(&earlier.effect, ref_name));
                if let Some(attempt) = attempt {
                    settled.remove(attempt);
                }
            }
            _ => {}
        }
        settled.push(result);
    }
    settled
}

pub fn put_backs(execution: &FlowExecution) -> Result<Vec<ReleaseResult>> {
    let run = execution
        .release
        .as_deref()
        .ok_or(Error::Release { reason: ReleaseRejection::ApprovalNeeded {} })?;
    let pushed: Vec<&str> = settled_results(run)
        .into_iter()
        .filter_map(|result| match &result.effect {
            ReleaseEffect::Pushed { ref_name, .. }
            | ReleaseEffect::PushUnknown { ref_name, .. } => Some(ref_name.as_str()),
            _ => None,
        })
        .collect();
    let undone = |wanted: &ReleaseEffect| {
        run.results.iter().any(|result| match (&result.effect, wanted) {
            (
                ReleaseEffect::PutBack { target_ref, from, .. },
                ReleaseEffect::Promoted { target_ref: target, after, .. },
            ) => target_ref == target && from == after,
            (
                ReleaseEffect::TagRemoved { object, .. },
                ReleaseEffect::Tagged { object: created, .. },
            ) => object == created,
            _ => false,
        })
    };
    Ok(run
        .results
        .iter()
        .rev()
        .filter(|result| match &result.effect {
            ReleaseEffect::Promoted { target_ref, .. } => !pushed.contains(&target_ref.as_str()),
            ReleaseEffect::Tagged { name, created: true, .. } => {
                !pushed.contains(&format!("refs/tags/{name}").as_str())
            }
            _ => false,
        })
        .filter(|result| !undone(&result.effect))
        .cloned()
        .collect())
}

async fn put_back(effect: &ReleaseEffect, host: &dyn ReleaseHost) -> Result<ReleaseEffect> {
    match effect {
        ReleaseEffect::Promoted { target_ref, before, after } => {
            host.promote(PromoteBranchRequest {
                target_ref: target_ref.clone(),
                expected_oid: Some(after.clone()),
                source_ref: target_ref.clone(),
                change: PromoteBranchChange::PutBack { to: before.clone() },
            })
            .await?;
            Ok(ReleaseEffect::PutBack {
                target_ref: target_ref.clone(),
                from: after.clone(),
                to: before.clone(),
            })
        }
        ReleaseEffect::Tagged { name, object, .. } => {
            host.remove_tag(name.clone(), object.clone()).await?;
            Ok(ReleaseEffect::TagRemoved { name: name.clone(), object: object.clone() })
        }
        _ => Err(Error::Release { reason: ReleaseRejection::PlanChanged {} }),
    }
}

fn release_steps(definition: &FlowDefinition) -> Vec<ReleaseStep> {
    let mut steps = Vec::new();
    let mut current = definition
        .nodes
        .iter()
        .find(|node| node.kind == FlowNodeType::PackageReceived)
        .map(|node| node.id.as_str());
    for _ in &definition.nodes {
        let Some(edge) = definition.edges.iter().find(|edge| Some(edge.from.as_str()) == current)
        else {
            break;
        };
        current = Some(edge.to.as_str());
        steps.extend(definition.nodes.iter().filter(|node| node.id == edge.to).filter_map(
            |node| {
                let settings = node.settings.release.clone()?;
                Some(ReleaseStep { node_id: node.id.clone(), settings })
            },
        ));
    }
    steps
}

pub fn command_digest(command: &str) -> String {
    Sha256::digest(command.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn approved_commands(plan: &ReleasePlan, commands: &[String]) -> Result<()> {
    for step in &plan.steps {
        let ReleaseAction::Command { command, .. } = &step.action else {
            continue;
        };
        let digest = command_digest(command);
        if !commands.contains(&digest) {
            let node_id = step.node_id.clone();
            return Err(Error::Release {
                reason: ReleaseRejection::CommandNotApproved { node_id, digest },
            });
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleasePullRequestOffer {
    pub remote: String,
    pub source_branch: String,
    pub target_branch: String,
}

pub fn pull_request_offer(execution: &FlowExecution) -> Option<ReleasePullRequestOffer> {
    let run = execution.release.as_deref()?;
    let ReleaseEffect::PushRefused { remote, ref_name, .. } = &run.results.last()?.effect else {
        return None;
    };
    let target_branch = ref_name.strip_prefix(LOCAL_BRANCH_PREFIX)?.to_owned();
    let source_branch =
        run.approvals.iter().rev().flat_map(|approval| &approval.plan.steps).find_map(|step| {
            match &step.action {
                ReleaseAction::Promote { source_ref, target_ref, .. } if target_ref == ref_name => {
                    source_ref.strip_prefix(LOCAL_BRANCH_PREFIX).map(str::to_owned)
                }
                _ => None,
            }
        })?;
    Some(ReleasePullRequestOffer { remote: remote.clone(), source_branch, target_branch })
}
