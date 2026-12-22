use sha2::{Digest, Sha256};
use shared_errors::{Result, TeamDocumentRejection};

use crate::document::{META, version_mark};
use crate::{
    DeviceId, ReplicaDocument, ReviewState, Schema, TeamDocument, TeamDocumentKind, Threads,
    rejected,
};

pub const REVIEW_ROTATION_BYTES: usize = 4 * 1024 * 1024;
const REVIEW_HISTORY_SHARE: usize = 2;
const SNAPSHOT_KEY_COPIES: usize = 2;
const RECORD_OVERHEAD_BYTES: usize = 16;

const COPY_CHUNK_RECORDS: usize = 512;
const FENCE_LAMPORTS: u32 = 513;
const REPLACED_VERSION: u32 = 0;
const READING_PEER: u64 = 0;
const PEER_BYTES: usize = 8;

const FENCE: &str = "fence";
const COPIED: &str = "copied";
const REMOVED: &str = "removed";
const MOVED: &str = "moved";

pub struct ReviewCarry<'a> {
    pub generation: &'a str,
    pub mover: Option<DeviceId>,
    pub earlier: &'a [Vec<u8>],
    pub later: &'a [Vec<u8>],
    pub arrived: &'a [Vec<u8>],
}

pub fn has_outgrown_review(stored_bytes: usize, document: &dyn ReplicaDocument) -> bool {
    let live = |key: &String| SNAPSHOT_KEY_COPIES * key.len() + RECORD_OVERHEAD_BYTES;
    stored_bytes >= REVIEW_ROTATION_BYTES
        && document.record_keys().iter().map(live).sum::<usize>()
            < stored_bytes / REVIEW_HISTORY_SHARE
}

pub fn carry_review(kind: TeamDocumentKind, carry: &ReviewCarry<'_>) -> Result<Option<Vec<u8>>> {
    match kind {
        TeamDocumentKind::Threads => carry_records::<Threads>(carry),
        TeamDocumentKind::ReviewState => carry_records::<ReviewState>(carry),
        _ => Err(rejected(TeamDocumentRejection::DocumentMismatch)),
    }
}

pub fn give_back_review(
    kind: TeamDocumentKind,
    earlier: &[Vec<u8>],
    withdrawn: &[Vec<u8>],
    peer: u64,
) -> Result<Option<Vec<u8>>> {
    match kind {
        TeamDocumentKind::Threads => give_back_records::<Threads>(earlier, withdrawn, peer),
        TeamDocumentKind::ReviewState => give_back_records::<ReviewState>(earlier, withdrawn, peer),
        _ => Err(rejected(TeamDocumentRejection::DocumentMismatch)),
    }
}

fn merged<'a, S: Schema>(
    peer: u64,
    updates: impl IntoIterator<Item = &'a Vec<u8>>,
) -> Result<TeamDocument<S>> {
    let document = TeamDocument::bare(None, peer)?;
    for update in updates {
        document.merge_stored(update)?;
    }
    Ok(document)
}

fn derived_peer<'a>(parts: impl IntoIterator<Item = &'a str>) -> u64 {
    let mut digest = Sha256::new();
    for part in parts {
        digest.update(Sha256::digest(part));
    }
    let leading = |peer: u64, byte: &u8| (peer << u8::BITS) | u64::from(*byte);
    digest.finalize().iter().take(PEER_BYTES).fold(0, leading) % u64::MAX
}

fn fence<S: Schema>(generation: &str) -> Result<TeamDocument<S>> {
    let current = version_mark::<S>(S::VERSION);
    let fence = TeamDocument::new(derived_peer([generation, FENCE, &current]))?;
    let replaced = version_mark::<S>(REPLACED_VERSION);
    for _ in 0..COPY_CHUNK_RECORDS / 2 {
        fence.put(META, &replaced)?;
        fence.remove(META, &replaced)?;
    }
    fence.commit();
    Ok(fence)
}

fn part<S: Schema>(
    generation: &str,
    action: &str,
    container: &str,
    keys: &[&String],
) -> Result<TeamDocument<S>> {
    let labels = [generation, action, container].into_iter();
    TeamDocument::bare(None, derived_peer(labels.chain(keys.iter().map(|key| key.as_str()))))
}

fn is_copied<S: Schema>(document: &TeamDocument<S>, container: &str, key: &str) -> Result<bool> {
    match document.last_editor(container, key) {
        Some(peer) => Ok(document.last_lamport(peer)? < FENCE_LAMPORTS),
        None => Ok(false),
    }
}

fn carry_records<S: Schema>(carry: &ReviewCarry<'_>) -> Result<Option<Vec<u8>>> {
    let generation = carry.generation;
    let source = merged::<S>(READING_PEER, carry.earlier)?;
    let target = merged::<S>(READING_PEER, carry.later.iter().chain(carry.arrived))?;
    let before = target.version();
    let fence = fence::<S>(generation)?;
    target.absorb(&fence)?;
    if let Some(mover) = carry.mover {
        let mark = version_mark::<S>(S::VERSION);
        let peer = derived_peer([generation, MOVED, &mark, &mover.to_hex()]);
        target.absorb(&TeamDocument::new(peer)?)?;
    }
    for shape in S::CONTAINERS {
        let container = shape.name;
        let (wanted, held) = (source.keys(container), target.keys(container));
        let missing: Vec<&String> =
            wanted.iter().filter(|key| target.last_editor(container, key).is_none()).collect();
        for keys in missing.chunks(COPY_CHUNK_RECORDS) {
            let copy = part::<S>(generation, COPIED, container, keys)?;
            keys.iter().try_for_each(|key| copy.put(container, key))?;
            copy.commit();
            target.absorb(&copy)?;
        }
        let mut removed = Vec::new();
        for key in &held {
            if wanted.binary_search(key).is_err()
                && source.last_editor(container, key).is_some()
                && is_copied(&target, container, key)?
            {
                removed.push(key);
            }
        }
        if !removed.is_empty() {
            let removal = part::<S>(generation, REMOVED, container, &removed)?;
            removal.absorb(&fence)?;
            removed.iter().try_for_each(|key| removal.remove(container, key))?;
            removal.commit();
            target.absorb(&removal)?;
        }
    }
    if carry.arrived.is_empty() && target.version() == before {
        return Ok(None);
    }
    target.verify_stored()?;
    target.snapshot().map(Some)
}

fn give_back_records<S: Schema>(
    earlier: &[Vec<u8>],
    withdrawn: &[Vec<u8>],
    peer: u64,
) -> Result<Option<Vec<u8>>> {
    let source = merged::<S>(READING_PEER, withdrawn)?;
    let target =
        if earlier.is_empty() { TeamDocument::<S>::new(peer)? } else { merged(peer, earlier)? };
    let before = target.version();
    for shape in S::CONTAINERS {
        let container = shape.name;
        let (wanted, held) = (source.keys(container), target.keys(container));
        for key in wanted.iter().filter(|key| held.binary_search(key).is_err()) {
            if target.last_editor(container, key).is_none() || !is_copied(&source, container, key)?
            {
                target.put(container, key)?;
            }
        }
        for key in held.iter().filter(|key| wanted.binary_search(key).is_err()) {
            if source.last_editor(container, key).is_some() {
                target.remove(container, key)?;
            }
        }
    }
    target.commit();
    if !earlier.is_empty() && target.version() == before {
        return Ok(None);
    }
    target.verify_stored()?;
    target.snapshot().map(Some)
}
