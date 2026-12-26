use sha2::{Digest, Sha256};
use shared_errors::{Error, FlowRejection, ReleaseRejection, Result};
use std::path::Path;
use std::sync::Arc;

use shared_types::agent_runtime::{AgentRunId, IsolationClass};
use shared_types::flow::{FlowDefinition, FlowExecution, FlowNodeType, FlowPackage};
use shared_types::release_flow::{
    FlowReleaseSettings, PromoteBranchChange, PromoteBranchRequest, ReleaseAction, ReleaseApproval,
    ReleaseEffect, ReleasePlan, ReleasePlanRequest, ReleasePreview, ReleaseResult, ReleaseRun,
    ReleaseStep,
};

use crate::agent_runs::resolve_repository_choice;
use crate::blocking::run_blocking;
use crate::flow_execution::{self, now_ms};
use crate::flow_service::FlowService;
use crate::flows;
use crate::release_host::ReleaseHost;
use crate::repository_scope::RepositoryScope;

const PREVIEW_OPERATION: &str = "release_preview";
const LOCAL_BRANCH_PREFIX: &str = "refs/heads/";

impl FlowService {
    pub async fn preview_release(
        &self,
        flow_id: String,
        version: u32,
        repository_path: String,
        tag_name: Option<String>,
    ) -> Result<(ReleasePreview, String)> {
        let definition = self
            .store
            .get_flow(flow_id)
            .await?
            .versions
            .into_iter()
            .find(|saved| saved.number == version)
            .ok_or(Error::Flow { reason: FlowRejection::NotFound })?
            .definition;
        self.previewed(definition, repository_path, tag_name, None).await
    }

    pub async fn start_release(
        &self,
        flow_id: String,
        version: u32,
        repository_path: String,
        tag_name: Option<String>,
        digest: String,
        commands: Vec<String>,
    ) -> Result<FlowExecution> {
        let definition = self.saved_release(flow_id, version).await?;
        let (preview, current) =
            self.previewed(definition.clone(), repository_path.clone(), tag_name, None).await?;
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
            approvals: vec![ReleaseApproval { plan: preview.plan, digest, approved_at_ms: now }],
            results: Vec::new(),
        };
        let id = AgentRunId::generate()?.to_hex();
        let execution = flow_execution::start_release(id, version, definition, package, run, now)?;
        self.admit_and_drive(execution).await
    }

    pub async fn preview_remaining(&self, id: String) -> Result<(ReleasePreview, String)> {
        let execution = self.get(id).await?;
        let tag_name = execution
            .release
            .as_deref()
            .ok_or(Error::Release { reason: ReleaseRejection::ApprovalNeeded {} })?
            .tag_name
            .clone();
        self.previewed(
            execution.definition,
            execution.package.repository_path,
            tag_name,
            Some(execution.current_node_id),
        )
        .await
    }

    pub async fn resume_release(
        &self,
        id: String,
        expected_revision: u64,
        digest: Option<String>,
        commands: Vec<String>,
    ) -> Result<FlowExecution> {
        let Some(digest) = digest else {
            return self.resume(id, expected_revision).await;
        };
        let (preview, current) = self.preview_remaining(id.clone()).await?;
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
        put_back: bool,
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
        let at_ms = now_ms()?;
        if put_back {
            let run = execution
                .release
                .as_deref_mut()
                .ok_or(Error::Release { reason: ReleaseRejection::ApprovalNeeded {} })?;
            for result in put_back_results(run, host).await? {
                run.results.push(ReleaseResult { at_ms, ..result });
            }
        }
        flow_execution::stop(&mut execution, at_ms)?;
        self.store.update_flow_execution(execution, expected_revision).await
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

    async fn previewed(
        &self,
        definition: FlowDefinition,
        repository_path: String,
        tag_name: Option<String>,
        first_node_id: Option<String>,
    ) -> Result<(ReleasePreview, String)> {
        let store = Arc::clone(&self.store);
        run_blocking(PREVIEW_OPERATION, move || {
            let commands =
                definition.nodes.iter().any(|node| node.kind == FlowNodeType::ReleaseCommand);
            let isolation = if commands {
                let admission = RepositoryScope::default().admit(Path::new(&repository_path))?;
                Some(resolve_repository_choice(store.as_ref(), admission.common())?)
            } else {
                None
            };
            let request = ReleaseRequest { tag_name, first_node_id, isolation };
            preview_definition(&definition, &repository_path, request)
        })
        .await
    }
}

async fn put_back_results(run: &ReleaseRun, host: &dyn ReleaseHost) -> Result<Vec<ReleaseResult>> {
    let pushed: Vec<&str> = run
        .results
        .iter()
        .filter_map(|result| match &result.effect {
            ReleaseEffect::Pushed { ref_name, .. }
            | ReleaseEffect::PushUnknown { ref_name, .. } => Some(ref_name.as_str()),
            _ => None,
        })
        .collect();
    let mut done = Vec::new();
    for result in run.results.iter().rev() {
        let effect = match &result.effect {
            ReleaseEffect::Promoted { target_ref, before, after }
                if !pushed.contains(&target_ref.as_str()) =>
            {
                host.promote(PromoteBranchRequest {
                    target_ref: target_ref.clone(),
                    expected_oid: Some(after.clone()),
                    source_ref: target_ref.clone(),
                    change: PromoteBranchChange::PutBack { to: before.clone() },
                })
                .await?;
                ReleaseEffect::PutBack {
                    target_ref: target_ref.clone(),
                    from: after.clone(),
                    to: before.clone(),
                }
            }
            ReleaseEffect::Tagged { name, object, created: true, .. }
                if !pushed.contains(&format!("refs/tags/{name}").as_str()) =>
            {
                host.remove_tag(name.clone(), object.clone()).await?;
                ReleaseEffect::TagRemoved { name: name.clone(), object: object.clone() }
            }
            _ => continue,
        };
        done.push(ReleaseResult { node_id: result.node_id.clone(), at_ms: result.at_ms, effect });
    }
    Ok(done)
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

pub struct ReleaseRequest {
    pub tag_name: Option<String>,
    pub first_node_id: Option<String>,
    pub isolation: Option<IsolationClass>,
}

pub fn preview_definition(
    definition: &FlowDefinition,
    repository_path: &str,
    options: ReleaseRequest,
) -> Result<(ReleasePreview, String)> {
    flows::validate(definition)?;
    let steps = release_steps(definition);
    let ReleaseRequest { tag_name, first_node_id, isolation } = options;
    let first_node_id = match first_node_id {
        Some(node) => node,
        None => steps
            .first()
            .map(|step| step.node_id.clone())
            .ok_or(Error::Flow { reason: FlowRejection::Settings })?,
    };
    let request = ReleasePlanRequest { steps, first_node_id, tag_name, isolation };
    let preview = git_engine::release_preview(
        repository_path,
        &request,
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )?;
    let plan = serde_json::to_vec(&preview.plan)
        .map_err(|_| Error::Flow { reason: FlowRejection::Settings })?;
    let digest = Sha256::digest(plan).iter().map(|byte| format!("{byte:02x}")).collect();
    Ok((preview, digest))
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
