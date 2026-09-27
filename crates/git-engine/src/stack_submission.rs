use std::collections::{BTreeMap, BTreeSet};

use shared_errors::{Error, StackRejection};
use shared_types::{
    StackProjectedChain, StackProviderBinding, StackProviderProjection, StackSubmissionAction,
    StackSubmissionLayer, StackSubmissionObservedTip, StackSubmissionPreview,
    StackSubmissionRemoteTip,
};

use crate::{
    ref_prefixes::LOCAL_BRANCH_REF_PREFIX,
    remotes::{find_remote, local_branch_oid, validated_remote_name},
    repository::{open_repository, repository_identity},
    stack_export_projection::{ChangeRequestKey, StackProviderSyncPlan, StackProviderSyncStep},
    stack_graph::{rejected, stack_subtree_branches, ValidatedStack},
    validation::{canonical_oid, validated_oid},
};

const CROSS_SCOPE_NATIVE_CHAIN: &str =
    "native stack creation includes branches outside the selected subtree";
const MISSING_REMOTE_TIP: &str = "submission preview has no observation for a stack branch";
const DUPLICATE_REMOTE_TIP: &str = "submission preview has duplicate remote observations";
const INVALID_REMOTE_TIP: &str = "submission preview remote tip is not a canonical object ID";
const MISSING_PROJECTED_BASE: &str = "submission sync step has no projected base";
const MISSING_PROJECTED_CHAIN: &str = "submission sync step has no projected native chain";

pub fn plan_stack_submission(
    validated: &ValidatedStack,
    projection: &StackProviderProjection,
    sync: &StackProviderSyncPlan,
    remote_name: &str,
    remote_tips: &[StackSubmissionObservedTip],
) -> Result<StackSubmissionPreview, Error> {
    plan_stack_subtree_submission(validated, projection, sync, remote_name, remote_tips, None)
}

pub fn plan_stack_subtree_submission(
    validated: &ValidatedStack,
    projection: &StackProviderProjection,
    sync: &StackProviderSyncPlan,
    remote_name: &str,
    remote_tips: &[StackSubmissionObservedTip],
    root_branch: Option<&str>,
) -> Result<StackSubmissionPreview, Error> {
    let selected = stack_subtree_branches(validated, root_branch)?;
    if let Some(reason) = sync.rejections.first() {
        return Err(rejected(reason.clone()));
    }
    let remote_name = validated_remote_name(remote_name)?;
    let stack = validated.stack();
    if projection.stack_id != stack.id {
        return Err(stale(validated));
    }
    let tips: BTreeMap<&str, &StackSubmissionRemoteTip> =
        remote_tips.iter().map(|entry| (entry.branch_name.as_str(), &entry.tip)).collect();
    if tips.len() != remote_tips.len() {
        return Err(Error::Validation { reason: DUPLICATE_REMOTE_TIP.to_string() });
    }
    for tip in tips.values() {
        if let StackSubmissionRemoteTip::AtOid { oid } = tip {
            canonical_oid(oid, INVALID_REMOTE_TIP)?;
        }
    }
    let layers_bottom_to_top: Vec<StackSubmissionLayer> = validated
        .ordered_nodes()
        .iter()
        .filter(|node| selected.contains(&node.branch_name))
        .map(submission_layer)
        .collect();
    if tips.len() != validated.ordered_nodes().len() {
        return Err(stale(validated));
    }
    let mut planned_actions = Vec::new();
    for layer in &layers_bottom_to_top {
        let lease_fence = tips
            .get(layer.branch_name.as_str())
            .ok_or_else(|| Error::Validation { reason: MISSING_REMOTE_TIP.to_string() })?;
        if *lease_fence != &(StackSubmissionRemoteTip::AtOid { oid: layer.tip_oid.clone() }) {
            planned_actions.push(StackSubmissionAction::LeasePush {
                layer: layer.clone(),
                lease_fence: (*lease_fence).clone(),
            });
        }
    }
    let mut provider_sync_steps = Vec::new();
    for step in &sync.steps {
        let action = map_step(validated, projection, step)?;
        if action_in_scope(&action, &selected)? {
            planned_actions.push(action);
            provider_sync_steps.push(step.clone());
        }
    }
    if planned_actions.is_empty() {
        return Err(rejected(StackRejection::StackSubmissionNothingToSubmit {
            stack_id: stack.id.as_str().to_string(),
        }));
    }
    Ok(StackSubmissionPreview {
        root_branch: root_branch.map(str::to_string),
        repository_identity: stack.repository_identity.clone(),
        stack_id: stack.id.clone(),
        stack_schema_version: stack.schema_version,
        trunk_branch: stack.trunk_branch.clone(),
        remote_name,
        layers_bottom_to_top,
        observed_remote_tips: remote_tips.to_vec(),
        provider_sync_steps,
        planned_actions,
        provider_projection: projection.clone(),
    })
}

pub fn verify_submission_preview_is_current(
    repo_path: &str,
    validated: &ValidatedStack,
    projection: &StackProviderProjection,
    current_sync: &StackProviderSyncPlan,
    preview: &StackSubmissionPreview,
    expected_remote_name: &str,
) -> Result<(), Error> {
    if preview.remote_name != expected_remote_name {
        return Err(stale(validated));
    }
    let repo = open_repository(repo_path)?;
    let identity = repository_identity(repo_path)?;
    let stack = validated.stack();
    let layers: Vec<StackSubmissionLayer> =
        validated.ordered_nodes().iter().map(submission_layer).collect();
    if identity.to_str() != Some(preview.repository_identity.as_str())
        || stack.repository_identity != preview.repository_identity
        || stack.id != preview.stack_id
        || stack.schema_version != preview.stack_schema_version
        || stack.trunk_branch != preview.trunk_branch
        || validated_remote_name(&preview.remote_name).is_err()
        || find_remote(&repo, &preview.remote_name).is_err()
        || *projection != preview.provider_projection
        || projection.stack_id != stack.id
        || !current_sync.rejections.is_empty()
    {
        return Err(stale(validated));
    }
    for layer in &layers {
        let oid = validated_oid(&layer.tip_oid).map_err(|_| stale(validated))?;
        let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{}", layer.branch_name);
        let current = local_branch_oid(&repo, &branch_ref).map_err(|_| stale(validated))?;
        if current != oid {
            return Err(stale(validated));
        }
    }
    let rebuilt = plan_stack_subtree_submission(
        validated,
        projection,
        current_sync,
        &preview.remote_name,
        &preview.observed_remote_tips,
        preview.root_branch.as_deref(),
    )
    .map_err(|_| stale(validated))?;
    if rebuilt != *preview {
        return Err(stale(validated));
    }
    Ok(())
}

fn action_in_scope(
    action: &StackSubmissionAction,
    selected: &BTreeSet<String>,
) -> Result<bool, Error> {
    match action {
        StackSubmissionAction::LeasePush { layer, .. } => Ok(selected.contains(&layer.branch_name)),
        StackSubmissionAction::RetargetBase { branch_name, .. }
        | StackSubmissionAction::UnstackPullRequest { branch_name, .. }
        | StackSubmissionAction::AddToNativeStack { branch_name, .. } => {
            Ok(selected.contains(branch_name))
        }
        StackSubmissionAction::CreateNativeStack { projected_chain, .. } => {
            let branches = &projected_chain.bottom_to_top_branches;
            let included = branches.iter().filter(|branch| selected.contains(*branch)).count();
            if included > 0 && included != branches.len() {
                return Err(Error::Validation { reason: CROSS_SCOPE_NATIVE_CHAIN.to_string() });
            }
            Ok(included > 0)
        }
    }
}

fn submission_layer(node: &shared_types::StackNode) -> StackSubmissionLayer {
    StackSubmissionLayer {
        branch_name: node.branch_name.clone(),
        tip_oid: node.tip_oid.clone(),
        provider_binding: node.provider_binding.clone(),
    }
}

fn map_step(
    validated: &ValidatedStack,
    projection: &StackProviderProjection,
    step: &StackProviderSyncStep,
) -> Result<StackSubmissionAction, Error> {
    match step {
        StackProviderSyncStep::RetargetChangeRequestBase {
            change_request,
            branch_name,
            target_branch,
        } => {
            let (branch, binding) = bound_layer(validated, change_request)?;
            if branch != *branch_name {
                return Err(stale(validated));
            }
            let base = projection
                .change_request_bases
                .iter()
                .find(|base| base.branch_name == branch && base.target_branch == *target_branch)
                .ok_or_else(|| Error::Validation { reason: MISSING_PROJECTED_BASE.to_string() })?;
            Ok(StackSubmissionAction::RetargetBase {
                branch_name: branch,
                binding,
                projected_base: base.clone(),
            })
        }
        StackProviderSyncStep::UnstackPullRequest { pull_request, .. } => {
            let (branch, binding) = bound_layer(validated, pull_request)?;
            let chain = projected_chain(projection, &branch).ok_or_else(|| stale(validated))?;
            Ok(StackSubmissionAction::UnstackPullRequest {
                branch_name: branch,
                binding,
                projected_chain: chain,
            })
        }
        StackProviderSyncStep::AddToNativeStack { pull_request, .. } => {
            let (branch, binding) = bound_layer(validated, pull_request)?;
            let chain = projection
                .native_chains
                .iter()
                .find(|chain| chain.bottom_to_top_branches.contains(&branch))
                .ok_or_else(|| Error::Validation { reason: MISSING_PROJECTED_CHAIN.to_string() })?;
            Ok(StackSubmissionAction::AddToNativeStack {
                branch_name: branch,
                binding,
                projected_chain: chain.clone(),
            })
        }
        StackProviderSyncStep::CreateNativeStack { repository, pull_requests_bottom_to_top } => {
            let mut bindings = Vec::with_capacity(pull_requests_bottom_to_top.len());
            let mut branches = Vec::with_capacity(pull_requests_bottom_to_top.len());
            for number in pull_requests_bottom_to_top {
                let key = ChangeRequestKey { repository: repository.clone(), number: *number };
                let (branch, binding) = bound_layer(validated, &key)?;
                branches.push(branch);
                bindings.push(binding);
            }
            let chain = projection
                .native_chains
                .iter()
                .find(|chain| chain.bottom_to_top_branches == branches)
                .ok_or_else(|| Error::Validation { reason: MISSING_PROJECTED_CHAIN.to_string() })?;
            Ok(StackSubmissionAction::CreateNativeStack {
                projected_chain: chain.clone(),
                bindings,
            })
        }
    }
}

fn bound_layer(
    validated: &ValidatedStack,
    key: &ChangeRequestKey,
) -> Result<(String, StackProviderBinding), Error> {
    validated
        .ordered_nodes()
        .iter()
        .filter_map(|node| node.provider_binding.as_ref().map(|binding| (node, binding)))
        .find(|(_, binding)| {
            binding.provider == key.repository.provider
                && binding.remote_repository_id == key.repository.remote_repository_id
                && binding.change_request_number == key.number
        })
        .map(|(node, binding)| (node.branch_name.clone(), binding.clone()))
        .ok_or_else(|| {
            rejected(StackRejection::StackSubmissionUnboundChangeRequest {
                change_request_number: key.number,
            })
        })
}

fn projected_chain(
    projection: &StackProviderProjection,
    branch: &str,
) -> Option<StackProjectedChain> {
    projection
        .native_chains
        .iter()
        .chain(&projection.base_chains)
        .find(|chain| chain.bottom_to_top_branches.iter().any(|name| name == branch))
        .cloned()
}

fn stale(validated: &ValidatedStack) -> Error {
    rejected(StackRejection::StackSubmissionPreviewStale {
        stack_id: validated.stack().id.as_str().to_string(),
    })
}
