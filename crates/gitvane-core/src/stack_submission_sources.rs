use std::collections::BTreeMap;

use providers::contract::dto::{ChangeRequest, ChangeRequestState};
use providers::contract::identity::RemoteRepositoryId;
use shared_errors::{Error, Result, StackRejection};
use shared_types::provider::ProviderRequestState;
use shared_types::{Stack, StackProviderBinding};

const MISSING_SOURCE: &str = "fork change request has no source repository";
const INCONSISTENT_SOURCE: &str = "provider fork flag disagrees with repository identities";
const DUPLICATE_OBSERVATION: &str = "provider change request was observed more than once";

fn stale(stack: &Stack) -> Error {
    Error::Stack {
        reason: StackRejection::StackSubmissionPreviewStale {
            stack_id: stack.id.as_str().to_string(),
        },
    }
}

fn request_state(state: ChangeRequestState) -> ProviderRequestState {
    match state {
        ChangeRequestState::Open => ProviderRequestState::Open,
        ChangeRequestState::Closed => ProviderRequestState::Closed,
        ChangeRequestState::Merged => ProviderRequestState::Merged,
        ChangeRequestState::Locked => ProviderRequestState::Locked,
    }
}

fn observed_source(
    stack: &Stack,
    binding: &StackProviderBinding,
    request: &ChangeRequest,
) -> Result<Option<String>> {
    let target = request.target.repository_id.as_ref().ok_or_else(|| stale(stack))?;
    RemoteRepositoryId::new(target.as_str())?;
    if target.as_str() != binding.remote_repository_id {
        return Err(stale(stack));
    }
    let source = request.source.repository_id.as_ref();
    if request.from_fork && source.is_none() {
        return Err(Error::Validation { reason: MISSING_SOURCE.to_string() });
    }
    let source = source.map(|id| RemoteRepositoryId::new(id.as_str())).transpose()?;
    if request.from_fork != source.as_ref().is_some_and(|id| id != target) {
        return Err(Error::Validation { reason: INCONSISTENT_SOURCE.to_string() });
    }
    let origin = source.filter(|id| id != target).map(|id| id.as_str().to_string());
    if binding
        .source_repository_id
        .as_ref()
        .is_some_and(|saved| origin.as_deref() != Some(saved.as_str()))
    {
        return Err(stale(stack));
    }
    Ok(origin)
}

fn enriched_stack(stack: &Stack, observations: &[(String, ChangeRequest)]) -> Result<Stack> {
    let mut requests = BTreeMap::new();
    for (branch, request) in observations {
        if requests.insert(branch.as_str(), request).is_some() {
            return Err(Error::Validation { reason: DUPLICATE_OBSERVATION.to_string() });
        }
    }
    let mut enriched = stack.clone();
    let mut bound_count = 0usize;
    for node in &mut enriched.nodes {
        let Some(binding) = &mut node.provider_binding else { continue };
        bound_count += 1;
        let request = requests.get(node.branch_name.as_str()).ok_or_else(|| stale(stack))?;
        if request.number != binding.change_request_number
            || request.head_oid != binding.last_seen_head_oid
            || request.source.ref_name != node.branch_name
            || request_state(request.state) != binding.state
        {
            return Err(stale(stack));
        }
        binding.source_repository_id = observed_source(stack, binding, request)?;
    }
    if bound_count != requests.len() {
        return Err(stale(stack));
    }
    Ok(enriched)
}

pub async fn persist_observed_sources(
    store: &store::SqlStore,
    stack: &Stack,
    observations: &[(String, ChangeRequest)],
    decode: fn(store::StackWithImport) -> Result<Stack>,
    updated_at_unix_ms: i64,
) -> Result<Stack> {
    let enriched = enriched_stack(stack, observations)?;
    if enriched == *stack {
        return Ok(enriched);
    }
    let mut stored = store
        .load_stack_with_import(stack.id.as_str().to_string(), stack.repository_identity.clone())
        .await?
        .ok_or_else(|| stale(stack))?;
    if decode(stored.clone())? != *stack {
        return Err(stale(stack));
    }
    for (saved, observed) in stored.stack.nodes.iter_mut().zip(&enriched.nodes) {
        if let (Some(saved_binding), Some(observed_binding)) =
            (&mut saved.provider_binding, &observed.provider_binding)
        {
            saved_binding.source_repository_id = observed_binding.source_repository_id.clone();
        }
    }
    stored.stack.updated_at_unix_ms = updated_at_unix_ms;
    match stored.import {
        Some(import) => store.import_stack(stored.stack, import).await?,
        None => store.write_stack(stored.stack).await?,
    }
    Ok(enriched)
}
