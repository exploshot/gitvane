use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result, TeamDocumentRejection};

use super::team_docs::{TEAM_SNAPSHOT_ID, changes_in, has_changes_in, identifier};
use crate::engine::{
    RecordKey, RecordVersion, Snapshot, TEAM_CHANGE_LOG, TEAM_DOCUMENT_BINDINGS,
    TEAM_DOCUMENT_CONTESTS, TEAM_DOCUMENT_GENERATIONS, WriteSet,
};
use crate::sql::worker::SqlStore;

const GENERATION_RETENTION_MS: i64 = 90 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredGeneration {
    pub base: String,
    pub root: String,
    pub scope: String,
    pub next: String,
    pub number: u32,
    pub rotated_at_ms: i64,
    pub moved: BTreeSet<String>,
    pub retired: bool,
    pub copied: Option<[u8; 32]>,
}

pub struct GenerationStep<'a> {
    pub repository: &'a str,
    pub opened: Option<StoredGeneration>,
    pub moved: BTreeSet<String>,
    pub expected: Option<&'a BTreeSet<String>>,
    pub now_ms: i64,
}

pub fn team_document_generations(store: &SqlStore) -> Result<BTreeMap<String, StoredGeneration>> {
    let mut generations = BTreeMap::new();
    for (key, record) in store.durable().scan(&TEAM_DOCUMENT_GENERATIONS)? {
        let earlier = key.texts()?.pop();
        let earlier = earlier.ok_or_else(|| rejected(TeamDocumentRejection::Decode))?;
        generations.insert(earlier, record.value);
    }
    Ok(generations)
}

fn rejected(reason: TeamDocumentRejection) -> Error {
    Error::TeamDocument { reason }
}

fn stage_snapshot(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    document: &str,
    bytes: Vec<u8>,
) -> Result<()> {
    let key = RecordKey::new().text(document).text(TEAM_SNAPSHOT_ID);
    let version = snapshot.version(&TEAM_CHANGE_LOG, &key)?;
    writes.put_if(&TEAM_CHANGE_LOG, &key, version, &bytes)
}

fn stage_binding(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    document: &str,
    repository: &str,
) -> Result<()> {
    let binding = RecordKey::new().text(document);
    let contested = snapshot.get(&TEAM_DOCUMENT_CONTESTS, &binding)?.is_some();
    match snapshot.get(&TEAM_DOCUMENT_BINDINGS, &binding)? {
        Some(owner) if owner.value == repository && !contested => Ok(()),
        None if !has_changes_in(snapshot, document)? => {
            let absent = RecordVersion::ABSENT;
            writes.put_if(&TEAM_DOCUMENT_BINDINGS, &binding, absent, &repository.to_owned())
        }
        _ => Err(rejected(TeamDocumentRejection::OwnedElsewhere)),
    }
}

fn stage_removal(snapshot: &Snapshot, writes: &mut WriteSet, document: &RecordKey) -> Result<()> {
    for (change, record) in snapshot.scan_prefix(&TEAM_CHANGE_LOG, document)? {
        writes.delete_if(&TEAM_CHANGE_LOG, &change, record.version)?;
    }
    Ok(())
}

fn follows_unretired(snapshot: &Snapshot, document: &str) -> Result<bool> {
    let generations = snapshot.scan_prefix(&TEAM_DOCUMENT_GENERATIONS, &RecordKey::new())?;
    Ok(generations.iter().any(|(_, held)| held.value.next == document && !held.value.retired))
}

fn digest_of(changes: &[Vec<u8>]) -> [u8; 32] {
    let digests = changes.iter().map(Sha256::digest);
    digests.fold(Sha256::new(), |all, change| all.chain_update(change)).finalize().into()
}

pub fn advance_generation(
    store: &SqlStore,
    earlier: &str,
    step: &GenerationStep<'_>,
    mut carry: impl FnMut(&str, &[Vec<u8>], &[Vec<u8>]) -> Result<Option<Vec<u8>>>,
) -> Result<Option<StoredGeneration>> {
    identifier(earlier)?;
    identifier(step.repository)?;
    let key = RecordKey::new().text(earlier);
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let held = snapshot.get(&TEAM_DOCUMENT_GENERATIONS, &key)?;
        let version = held.as_ref().map_or(RecordVersion::ABSENT, |record| record.version);
        let held = held.map(|record| record.value);
        let mut generation = match (&held, &step.opened) {
            (None, None) => return Ok((writes, None)),
            (Some(held), None) if held.retired && !has_changes_in(snapshot, earlier)? => {
                return Ok((writes, Some(held.clone())));
            }
            (Some(held), None) => held.clone(),
            (None, Some(opened)) => opened.clone(),
            (Some(held), Some(opened)) if held.next == opened.next => held.clone(),
            (Some(_), Some(_)) => return Err(rejected(TeamDocumentRejection::ChangeLogMoved)),
        };
        identifier(&generation.next)?;
        stage_binding(snapshot, &mut writes, &generation.next, step.repository)?;
        let source = changes_in(snapshot, earlier)?;
        let digest = Some(digest_of(&source));
        generation.moved.extend(step.moved.iter().cloned());
        let age = step.now_ms.saturating_sub(generation.rotated_at_ms);
        let finished = step.expected.is_some_and(|expected| {
            expected.is_subset(&generation.moved) || age >= GENERATION_RETENTION_MS
        });
        if finished && !follows_unretired(snapshot, earlier)? {
            generation.retired = true;
        }
        if step.opened.is_some() || generation.retired || generation.copied != digest {
            let later = changes_in(snapshot, &generation.next)?;
            if let Some(merged) = carry(&generation.next, &source, &later)? {
                stage_snapshot(snapshot, &mut writes, &generation.next, merged)?;
            }
            generation.copied = digest;
        }
        if generation.retired {
            stage_removal(snapshot, &mut writes, &key)?;
        }
        if held.as_ref() != Some(&generation) {
            writes.put_if(&TEAM_DOCUMENT_GENERATIONS, &key, version, &generation)?;
        }
        Ok((writes, Some(generation)))
    })
}

pub fn forget_generation_copy(store: &SqlStore, earlier: &str) -> Result<()> {
    identifier(earlier)?;
    let key = RecordKey::new().text(earlier);
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let Some(held) = snapshot.get(&TEAM_DOCUMENT_GENERATIONS, &key)? else {
            return Ok((writes, ()));
        };
        if held.value.copied.is_none() {
            return Ok((writes, ()));
        }
        let generation = StoredGeneration { copied: None, ..held.value };
        writes.put_if(&TEAM_DOCUMENT_GENERATIONS, &key, held.version, &generation)?;
        Ok((writes, ()))
    })
}

pub fn withdraw_generation(
    store: &SqlStore,
    earlier: &str,
    mut give_back: impl FnMut(&[Vec<u8>], &[Vec<u8>]) -> Result<Option<Vec<u8>>>,
) -> Result<()> {
    identifier(earlier)?;
    let key = RecordKey::new().text(earlier);
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let Some(held) = snapshot.get(&TEAM_DOCUMENT_GENERATIONS, &key)? else {
            return Ok((writes, ()));
        };
        let withdrawn = changes_in(snapshot, &held.value.next)?;
        if let Some(merged) = give_back(&changes_in(snapshot, earlier)?, &withdrawn)? {
            stage_snapshot(snapshot, &mut writes, earlier, merged)?;
        }
        let withdrawn = RecordKey::new().text(&held.value.next);
        stage_removal(snapshot, &mut writes, &withdrawn)?;
        if let Some(owner) = snapshot.get(&TEAM_DOCUMENT_BINDINGS, &withdrawn)? {
            writes.delete_if(&TEAM_DOCUMENT_BINDINGS, &withdrawn, owner.version)?;
        }
        writes.delete_if(&TEAM_DOCUMENT_GENERATIONS, &key, held.version)?;
        Ok((writes, ()))
    })
}
