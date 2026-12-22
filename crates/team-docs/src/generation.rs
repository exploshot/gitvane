use shared_errors::{Result, TeamDocumentRejection};

use crate::{ReviewState, Schema, TeamDocument, TeamDocumentKind, Threads, rejected};

pub const REVIEW_ROTATION_BYTES: usize = 4 * 1024 * 1024;
pub const REVIEW_HISTORY_SHARE: usize = 2;

const COPY_PEER_SHIFT: u32 = 48;
const COPY_PEER_TAG: u64 = 0xC09E;
const COPY_PEER_MASK: u64 = (1 << COPY_PEER_SHIFT) - 1;

pub struct ReviewCarry<'a> {
    pub earlier: &'a [Vec<u8>],
    pub later: &'a [Vec<u8>],
    pub arrived: &'a [Vec<u8>],
}

pub fn carry_review(
    kind: TeamDocumentKind,
    carry: &ReviewCarry<'_>,
    entropy: u64,
) -> Result<Option<Vec<u8>>> {
    match kind {
        TeamDocumentKind::Threads => carry_records::<Threads>(carry, entropy),
        TeamDocumentKind::ReviewState => carry_records::<ReviewState>(carry, entropy),
        TeamDocumentKind::ReadMarks
        | TeamDocumentKind::Multiplan
        | TeamDocumentKind::PullRequestThreads => {
            Err(rejected(TeamDocumentRejection::DocumentMismatch))
        }
    }
}

fn carry_records<S: Schema>(carry: &ReviewCarry<'_>, entropy: u64) -> Result<Option<Vec<u8>>> {
    let source = TeamDocument::<S>::bare(None, entropy)?;
    for update in carry.earlier {
        source.merge_stored(update)?;
    }
    let peer = COPY_PEER_TAG << COPY_PEER_SHIFT | entropy & COPY_PEER_MASK;
    let fresh = carry.later.is_empty() && carry.arrived.is_empty();
    let target =
        if fresh { TeamDocument::<S>::new(peer)? } else { TeamDocument::<S>::bare(None, peer)? };
    for update in carry.later.iter().chain(carry.arrived) {
        target.merge_stored(update)?;
    }
    let mut changed = fresh || !carry.arrived.is_empty();
    for shape in S::CONTAINERS {
        changed |= carry_container(&source, &target, shape.name)?;
    }
    if !changed {
        return Ok(None);
    }
    target.commit();
    target.verify_stored()?;
    target.snapshot().map(Some)
}

fn carry_container<S: Schema>(
    source: &TeamDocument<S>,
    target: &TeamDocument<S>,
    container: &str,
) -> Result<bool> {
    let (wanted, held) = (source.keys(container), target.keys(container));
    let undecided = |key: &str| {
        target
            .last_editor(container, key)
            .is_none_or(|peer| peer >> COPY_PEER_SHIFT == COPY_PEER_TAG)
    };
    let mut changed = false;
    for key in &wanted {
        if held.binary_search(key).is_err() && undecided(key) {
            target.put(container, key)?;
            changed = true;
        }
    }
    for key in &held {
        let removed = wanted.binary_search(key).is_err()
            && source.last_editor(container, key).is_some()
            && undecided(key);
        if removed {
            target.remove(container, key)?;
            changed = true;
        }
    }
    Ok(changed)
}
