use std::collections::BTreeMap;

use providers::contract::dto::ChangeRequest;
use shared_errors::{Error, Result, StackRejection};
use shared_types::{Stack, StackProviderBinding};

const INCONSISTENT_SOURCE: &str = "provider fork flag disagrees with repository identities";
const DUPLICATE_OBSERVATION: &str = "provider change request was observed more than once";

enum ObservedSource {
    Available(Option<String>),
    Unavailable,
}

pub fn stale(stack: &Stack) -> Error {
    Error::Stack {
        reason: StackRejection::StackSubmissionPreviewStale {
            stack_id: stack.id.as_str().to_string(),
        },
    }
}

fn observed_source(
    stack: &Stack,
    binding: &StackProviderBinding,
    request: &ChangeRequest,
) -> Result<ObservedSource> {
    let target = request.target.repository_id.as_ref().ok_or_else(|| stale(stack))?;
    if target.as_str() != binding.remote_repository_id {
        return Err(stale(stack));
    }
    let source = match request.source.repository_id.as_ref() {
        Some(source) => source,
        None => return Ok(ObservedSource::Unavailable),
    };
    let is_fork = source != target;
    if request.from_fork != is_fork {
        return Err(Error::Validation { reason: INCONSISTENT_SOURCE.to_string() });
    }
    let origin = is_fork.then(|| source.as_str().to_string());
    if binding
        .source_repository_id
        .as_ref()
        .is_some_and(|saved| origin.as_deref() != Some(saved.as_str()))
    {
        return Err(stale(stack));
    }
    Ok(ObservedSource::Available(origin))
}

pub fn enrich_observed_sources(
    stack: &Stack,
    observations: &[(String, ChangeRequest)],
) -> Result<Stack> {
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
        if let ObservedSource::Available(source) = observed_source(stack, binding, request)? {
            binding.source_repository_id = source;
        }
    }
    if bound_count != requests.len() {
        return Err(stale(stack));
    }
    Ok(enriched)
}

pub async fn persist_observed_sources(
    store: &store::SqlStore,
    stack: &Stack,
    enriched: &Stack,
    decode: fn(store::StackWithImport) -> Result<Stack>,
    updated_at_unix_ms: i64,
) -> Result<()> {
    if enriched == stack {
        return Ok(());
    }
    let mut stored = store
        .load_stack_with_import(stack.id.as_str().to_string(), stack.repository_identity.clone())
        .await?
        .ok_or_else(|| stale(stack))?;
    if decode(stored.clone())? != *stack {
        return Err(stale(stack));
    }
    let expected = stored.clone();
    for (saved, observed) in stored.stack.nodes.iter_mut().zip(&enriched.nodes) {
        match (&mut saved.provider_binding, &observed.provider_binding) {
            (Some(saved_binding), Some(observed_binding)) => {
                saved_binding.source_repository_id = observed_binding.source_repository_id.clone();
            }
            (None, Some(found)) => {
                saved.provider_binding =
                    Some(crate::stack_convert::provider_binding_to_stored(found)?);
            }
            (_, None) => {}
        }
    }
    stored.stack.updated_at_unix_ms = updated_at_unix_ms;
    store.replace_stack_if_unchanged(expected, stored.stack).await?;
    Ok(())
}
