use std::collections::BTreeSet;

use shared_errors::{ConflictAgentRefusal, Error, Result};
use shared_types::{ConflictAgentBundle, ConflictAgentProposal, ConflictResolution};

pub fn validate_conflict_agent_proposal(
    bundle: &ConflictAgentBundle,
    proposal: &ConflictAgentProposal,
) -> Result<()> {
    if bundle.node() != &proposal.node {
        return Err(refused(ConflictAgentRefusal::NodeMismatch));
    }
    let allowed: BTreeSet<&str> = bundle.paths().iter().map(|entry| entry.path.as_str()).collect();
    let mut proposed = BTreeSet::new();
    if proposal.resolutions.iter().any(|resolution| {
        !allowed.contains(resolution.path.as_str()) || !proposed.insert(resolution.path.as_str())
    }) {
        return Err(refused(ConflictAgentRefusal::OutsideConflictSet));
    }
    git_engine::validate_conflict_resolutions(&proposal.resolutions)?;
    Ok(())
}

pub fn accept_conflict_agent_proposal(
    bundle: &ConflictAgentBundle,
    proposal: ConflictAgentProposal,
    accepted: bool,
) -> Result<Vec<ConflictResolution>> {
    validate_conflict_agent_proposal(bundle, &proposal)?;
    if !accepted {
        return Err(refused(ConflictAgentRefusal::AcceptanceRequired));
    }
    Ok(proposal.resolutions)
}

fn refused(reason: ConflictAgentRefusal) -> Error {
    Error::ConflictAgentRefused { reason }
}
