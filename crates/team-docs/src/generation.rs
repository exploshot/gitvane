use std::collections::BTreeMap;

use sha2::{Digest, Sha256};
use shared_errors::{Error, Result, TeamDocumentRejection};

use crate::document::{META, version_mark};
use crate::{
    DeviceId, ReplicaDocument, ReviewState, Schema, TeamDocument, TeamDocumentKind, Threads,
    rejected,
};

pub const REVIEW_ROTATION_BYTES: usize = 4 * 1024 * 1024;
const REVIEW_HISTORY_SHARE: usize = 2;
const SNAPSHOT_KEY_COPIES: usize = 2;
const RECORD_OVERHEAD_BYTES: usize = 16;

const COPY_LAMPORTS: u32 = 512;
const COPY_CHUNK_RECORDS: usize = COPY_LAMPORTS as usize;
const FENCE_LAMPORTS: u32 = 1 + 2 * COPY_LAMPORTS;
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
    for constant in [COPY_LAMPORTS, FENCE_LAMPORTS, REPLACED_VERSION] {
        digest.update(constant.to_be_bytes());
    }
    for part in parts {
        digest.update(Sha256::digest(part));
    }
    let leading = |peer: u64, byte: &u8| (peer << u8::BITS) | u64::from(*byte);
    digest.finalize().iter().take(PEER_BYTES).fold(0, leading) % u64::MAX
}

fn fence<S: Schema>(generation: &str, lamports: u32) -> Result<TeamDocument<S>> {
    let current = version_mark::<S>(S::VERSION);
    let fence = TeamDocument::new(derived_peer([generation, FENCE, &current]))?;
    let replaced = version_mark::<S>(REPLACED_VERSION);
    for lamport in 1..lamports {
        if lamport % 2 == 1 {
            fence.put(META, &replaced)?;
        } else {
            fence.remove(META, &replaced)?;
        }
    }
    fence.commit();
    Ok(fence)
}

fn part_peer(
    generation: &str,
    action: &str,
    container: &str,
    lamport: u32,
    keys: &[&String],
) -> u64 {
    let lamport = lamport.to_string();
    let labels = [generation, action, container, lamport.as_str()].into_iter();
    derived_peer(labels.chain(keys.iter().map(|key| key.as_str())))
}

fn is_edited<S: Schema>(document: &TeamDocument<S>, container: &str, key: &str) -> Result<bool> {
    match document.last_editor(container, key) {
        Some(peer) => Ok(document.last_lamport(peer)? >= FENCE_LAMPORTS),
        None => Ok(false),
    }
}

fn absent<'a>(keys: &'a [String], others: &'a [String]) -> impl Iterator<Item = &'a String> {
    keys.iter().filter(|key| others.binary_search(key).is_err())
}

fn copy_unknown<S: Schema>(
    generation: &str,
    source: &TeamDocument<S>,
    target: &TeamDocument<S>,
) -> Result<()> {
    let occupied = target.version();
    let mut copies = Vec::new();
    for shape in S::CONTAINERS {
        let container = shape.name;
        let wanted = source.keys(container);
        let unknown: Vec<&String> =
            wanted.iter().filter(|key| target.last_editor(container, key).is_none()).collect();
        for keys in unknown.chunks(COPY_CHUNK_RECORDS) {
            let peer = part_peer(generation, COPIED, container, 0, keys);
            if !occupied.contains_key(&peer) {
                let copy = TeamDocument::<S>::bare(None, peer)?;
                keys.iter().try_for_each(|key| copy.put(container, key))?;
                copy.commit();
                copies.push(copy.all_updates()?);
            }
        }
    }
    target.absorb(&copies)
}

fn carry_changes<S: Schema>(
    generation: &str,
    source: &TeamDocument<S>,
    target: &TeamDocument<S>,
) -> Result<()> {
    let occupied = target.version();
    let mut changes: BTreeMap<u32, Vec<(&str, &str, String)>> = BTreeMap::new();
    for shape in S::CONTAINERS {
        let container = shape.name;
        let (wanted, held) = (source.keys(container), target.keys(container));
        let added = absent(&wanted, &held).map(|key| (COPIED, key, FENCE_LAMPORTS));
        let removed = absent(&held, &wanted)
            .filter(|key| source.last_editor(container, key).is_some())
            .map(|key| (REMOVED, key, FENCE_LAMPORTS - 1));
        for (action, key, end) in added.chain(removed) {
            if is_edited(target, container, key)? {
                continue;
            }
            let first = match target.last_editor(container, key) {
                Some(peer) => COPY_LAMPORTS.max(target.last_lamport(peer)? + 1),
                None => COPY_LAMPORTS,
            };
            let free = (first..end).find(|lamport| {
                let peer = part_peer(generation, action, container, *lamport, &[key]);
                !occupied.contains_key(&peer)
            });
            match free {
                Some(lamport) => {
                    let change = (action, container, key.clone());
                    changes.entry(lamport).or_default().push(change);
                }
                None if action == COPIED => {
                    return Err(rejected(TeamDocumentRejection::ReusedOperationId));
                }
                None => {}
            }
        }
    }
    let mut parts = Vec::new();
    for (lamport, changes) in changes {
        let before = [fence::<S>(generation, lamport)?.all_updates()?];
        for (action, container, key) in changes {
            let peer = part_peer(generation, action, container, lamport, &[&key]);
            let change = TeamDocument::<S>::bare(None, peer)?;
            change.absorb(&before)?;
            if action == COPIED {
                change.put(container, &key)?;
            } else {
                change.remove(container, &key)?;
            }
            change.commit();
            parts.push(change.all_updates()?);
        }
    }
    target.absorb(&parts)
}

fn carry_records<S: Schema>(carry: &ReviewCarry<'_>) -> Result<Option<Vec<u8>>> {
    let generation = carry.generation;
    let source = merged::<S>(READING_PEER, carry.earlier)?;
    let target = merged::<S>(READING_PEER, carry.later)?;
    let before = target.version();
    let mut own = vec![fence::<S>(generation, FENCE_LAMPORTS)?.all_updates()?];
    if let Some(mover) = carry.mover {
        let mark = version_mark::<S>(S::VERSION);
        let peer = derived_peer([generation, MOVED, &mark, &mover.to_hex()]);
        own.push(TeamDocument::<S>::new(peer)?.all_updates()?);
    }
    target.absorb(&own)?;
    copy_unknown(generation, &source, &target)?;
    for update in carry.arrived {
        match target.merge_stored(update) {
            Err(Error::TeamDocument { reason: TeamDocumentRejection::ReusedOperationId }) => {}
            outcome => outcome?,
        }
    }
    carry_changes(generation, &source, &target)?;
    if target.version() == before {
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
        for key in absent(&wanted, &held) {
            if target.last_editor(container, key).is_none() || is_edited(&source, container, key)? {
                target.put(container, key)?;
            }
        }
        for key in absent(&held, &wanted) {
            if is_edited(&source, container, key)? {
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
