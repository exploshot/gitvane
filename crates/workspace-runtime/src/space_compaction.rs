use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use shared_errors::{RelaySpaceError, Result};
use shared_types::{OperationSpan, QuotaClaim, SpaceRole};
use store::{SpaceHash, StoredSpaceEntry, StoredSpaceEntryKind, StoredSpaceEntryState};
use team_docs::{
    DeviceId, DocumentIdentity, HeldOperations, MAX_PAYLOAD_BYTES, RecordId, SpaceEntry, SpaceId,
    UpdateForm, refuse,
};

use crate::space_log::{Replacement, SpaceLog};
use crate::space_programmes::MAX_FIRST_GENERATION;
use crate::space_replica::{OpenSpace, SpaceReplica, accepted_record};
use crate::space_sync::{append_record, list_again};
use crate::team_document_generations::Generations;
use crate::team_document_sync::NamedReplica;

const MAX_REPLACED_ENTRIES: usize = 1_000;
const DOCUMENT_ENTRIES: usize = 50;
const SURPLUS_ENTRIES: usize = 200;
const SURPLUS_BYTES: u64 = 8 * 1024 * 1024;
const ENTRY_OVERHEAD_BYTES: u64 = 1024;

#[derive(Default)]
struct Stack {
    copies: usize,
    entries: usize,
    retired: usize,
    stored: u64,
    bytes: u64,
    largest: u64,
}

impl Stack {
    fn surplus_entries(&self) -> usize {
        self.entries.saturating_sub(1) + self.retired
    }

    fn surplus_bytes(&self) -> u64 {
        self.bytes - self.largest
    }

    fn needs_parts(&self) -> bool {
        self.stored > MAX_PAYLOAD_BYTES as u64
    }
}

struct Loose<'a> {
    charge: u64,
    seq: u64,
    spans: &'a [OperationSpan],
}

struct Stacked<'a> {
    copies: Vec<u64>,
    logged: Vec<OperationSpan>,
    loose: Vec<Loose<'a>>,
}

fn charge(size: u64) -> u64 {
    size.saturating_add(ENTRY_OVERHEAD_BYTES)
}

fn merged_into(row: &StoredSpaceEntry) -> Option<&str> {
    row.document.as_deref().filter(|_| row.state == StoredSpaceEntryState::Merged)
}

fn spans_of(rows: &[&(u64, StoredSpaceEntry)]) -> Vec<OperationSpan> {
    rows.iter().flat_map(|(_, row)| row.spans.iter().copied()).collect()
}

impl OpenSpace {
    fn is_garbage(&self, row: &StoredSpaceEntry) -> bool {
        matches!(row.state, StoredSpaceEntryState::Rejected(_))
            && self.keys.role_of(DeviceId::from_bytes(row.author)).is_none()
    }

    fn is_copy(&self, row: &StoredSpaceEntry) -> bool {
        row.kind == StoredSpaceEntryKind::FullExport && self.is_from_admin(row)
    }

    fn is_from_admin(&self, row: &StoredSpaceEntry) -> bool {
        self.keys.role_of(DeviceId::from_bytes(row.author)).is_some_and(SpaceRole::is_admin)
    }

    fn own_copies<'a>(
        &self,
        rows: &[&'a (u64, StoredSpaceEntry)],
    ) -> Vec<&'a (u64, StoredSpaceEntry)> {
        let own = *self.identity.device_id().as_bytes();
        let mut copies: Vec<&(u64, StoredSpaceEntry)> = rows
            .iter()
            .copied()
            .filter(|(_, row)| self.is_copy(row) && row.author == own && !row.spans.is_empty())
            .collect();
        let mut index = 0;
        while index < copies.len() {
            let copy = copies.remove(index);
            if !HeldOperations::of(&spans_of(&copies)).include(&copy.1.spans) {
                copies.insert(index, copy);
                index += 1;
            }
        }
        if copies.len() > DOCUMENT_ENTRIES {
            copies.clear();
        }
        copies
    }

    fn stacked<'a>(&self, rows: &'a [(u64, StoredSpaceEntry)], name: &str) -> Stacked<'a> {
        let merged: Vec<&(u64, StoredSpaceEntry)> =
            rows.iter().filter(|(_, row)| merged_into(row) == Some(name)).collect();
        let own = self.own_copies(&merged);
        let copies: Vec<u64> = own.iter().map(|(seq, _)| *seq).collect();
        let mut spans: BTreeMap<SpaceHash, &[OperationSpan]> = BTreeMap::new();
        for (_, row) in merged.iter().copied() {
            let held = spans.entry(row.hash).or_default();
            if !row.spans.is_empty() {
                *held = &row.spans;
            }
        }
        let loose = merged
            .iter()
            .filter(|(seq, _)| !copies.contains(seq))
            .filter_map(|(seq, row)| {
                let spans = spans.get(&row.hash).copied()?;
                Some(Loose { charge: charge(row.size), seq: *seq, spans })
            })
            .collect();
        Stacked { copies, logged: spans_of(&own), loose }
    }

    fn retired_entries(
        &self,
        rows: &[(u64, StoredSpaceEntry)],
    ) -> Result<BTreeMap<String, Vec<(u64, u64)>>> {
        let logged: BTreeSet<&str> = rows.iter().filter_map(|(_, row)| merged_into(row)).collect();
        let mut retired = BTreeMap::new();
        for (current, generations) in
            self.retired_programmes(&logged)?.into_iter().chain(self.retired_reviews()?)
        {
            let mut entries = Vec::new();
            for document in generations {
                let name = document.name();
                let links_later = document
                    .programme_in(self.space)
                    .is_some_and(|(_, generation)| generation >= MAX_FIRST_GENERATION);
                let mut held: Vec<&(u64, StoredSpaceEntry)> = rows
                    .iter()
                    .filter(|(_, row)| merged_into(row) == Some(name.as_str()))
                    .collect();
                if links_later {
                    let links = held
                        .iter()
                        .filter(|(_, row)| self.keys.was_admin(DeviceId::from_bytes(row.author)));
                    let link = links
                        .min_by_key(|(_, row)| (!self.is_from_admin(row), row.size))
                        .map(|(seq, _)| *seq);
                    held.retain(|(seq, _)| Some(*seq) != link);
                }
                entries.extend(held.into_iter().map(|(seq, row)| (charge(row.size), *seq)));
            }
            if !entries.is_empty() {
                retired.insert(current, entries);
            }
        }
        Ok(retired)
    }

    fn is_complete(&self, name: &str, logged: &[OperationSpan]) -> Result<bool> {
        let replica = NamedReplica::stored(&self.store, name)?;
        Ok(replica.document().updates_since(logged)?.is_empty())
    }

    fn sweep(&self) -> Result<Option<Replacement>> {
        if !self.is_admin() {
            return Ok(None);
        }
        let rows = self.rows()?;
        let recorded = rows.iter().find_map(|(seq, row)| {
            let record = accepted_record(row)?;
            (RecordId::of(record) == self.keys.head()).then_some((*seq, row.hash, record))
        });
        let Some((first, head, record)) = recorded else {
            return Ok(None);
        };
        let mut retired = self.retired_entries(&rows)?;
        let (mut outlived, mut relies_on) = (Vec::new(), Vec::new());
        let mut swept: Vec<(u64, u64)> = rows
            .iter()
            .filter(|(seq, row)| self.is_garbage(row) || (row.hash == head && *seq != first))
            .map(|(seq, row)| (charge(row.size), *seq))
            .collect();
        for document in self.owned_documents()? {
            let name = document.name();
            let Stacked { copies, logged, loose } = self.stacked(&rows, &name);
            if relies_on.len() + copies.len() > MAX_REPLACED_ENTRIES {
                break;
            }
            let held = HeldOperations::of(&logged);
            let covered = loose.iter().filter(|entry| held.include(entry.spans));
            swept.extend(covered.map(|entry| (entry.charge, entry.seq)));
            if let Some(entries) = retired.remove(&name)
                && self.is_complete(&name, &logged)?
            {
                outlived.extend(entries);
            }
            relies_on.extend(copies);
        }
        swept.sort_unstable_by_key(|entry| Reverse(*entry));
        outlived.append(&mut swept);
        let mut swept = outlived;
        swept.truncate(MAX_REPLACED_ENTRIES);
        let freed: u64 = swept.iter().map(|(charge, _)| charge).sum();
        Ok((charge(record.len() as u64) < freed).then(|| Replacement {
            entry: record.to_vec(),
            seqs: swept.into_iter().map(|(_, seq)| seq).collect(),
            relies_on,
        }))
    }

    fn replaceable(&self, full: bool) -> Result<Vec<DocumentIdentity>> {
        if !self.is_admin() {
            return Ok(Vec::new());
        }
        let rows = self.rows()?;
        let retired = self.retired_entries(&rows)?;
        let mut stacks: BTreeMap<&str, Stack> = BTreeMap::new();
        for (_, row) in &rows {
            let Some(document) = merged_into(row) else { continue };
            let stack = stacks.entry(document).or_default();
            let bytes = charge(row.size);
            stack.stored = stack.stored.saturating_add(bytes);
            if self.is_copy(row) {
                stack.copies += 1;
            } else {
                stack.entries += 1;
                stack.bytes = stack.bytes.saturating_add(bytes);
                stack.largest = stack.largest.max(bytes);
            }
        }
        for (current, entries) in &retired {
            let stack = stacks.entry(current).or_default();
            stack.retired = entries.len();
            stack.bytes += entries.iter().map(|(charge, _)| charge).sum::<u64>();
        }
        let mut documents: Vec<(Stack, DocumentIdentity)> = self
            .owned_documents()?
            .into_iter()
            .filter_map(|document| Some((stacks.remove(document.name().as_str())?, document)))
            .collect();
        documents.sort_by_key(|(stack, _)| (stack.needs_parts(), Reverse(stack.surplus_bytes())));
        let mut entries: usize = documents.iter().map(|(stack, _)| stack.surplus_entries()).sum();
        let mut bytes: u64 = documents.iter().map(|(stack, _)| stack.surplus_bytes()).sum();
        let crowded = entries > SURPLUS_ENTRIES || bytes > SURPLUS_BYTES;
        documents.retain(|(stack, _)| {
            let relieves = crowded && (entries > SURPLUS_ENTRIES / 2 || bytes > SURPLUS_BYTES / 2);
            let stacked =
                stack.entries + stack.retired > DOCUMENT_ENTRIES || stack.copies > DOCUMENT_ENTRIES;
            let wanted = stacked || (stack.surplus_entries() > 0 && (full || relieves));
            if wanted {
                entries -= stack.surplus_entries();
                bytes -= stack.surplus_bytes();
            }
            wanted
        });
        Ok(documents.into_iter().map(|(_, document)| document).collect())
    }

    fn replacements(&self, document: &DocumentIdentity) -> Result<Vec<Replacement>> {
        let name = document.name();
        let replica = NamedReplica::stored(&self.store, &name)?;
        if self.owner(&Generations::load(&self.store)?, document)?.is_none() {
            return Ok(Vec::new());
        }
        let rows = self.rows()?;
        let retired = self.retired_entries(&rows)?.remove(&name);
        let Stacked { copies, mut logged, mut loose } = self.stacked(&rows, &name);
        loose.sort_unstable_by_key(|entry| Reverse((entry.charge, entry.seq)));
        let mut replacements = Vec::new();
        let mut added = 0;
        let mut freed: u64 = retired.iter().flatten().map(|(charge, _)| charge).sum();
        for payload in replica.document().updates_since(&logged)? {
            let form = UpdateForm::FullExport;
            let entry = SpaceEntry::seal(&self.keys, &self.identity, document, form, &payload)?;
            logged.extend(SpaceEntry::open(&entry, &self.keys)?.spans()?);
            let held = HeldOperations::of(&logged);
            let mut seqs = Vec::new();
            loose.retain(|entry| {
                let covered = seqs.len() < MAX_REPLACED_ENTRIES && held.include(entry.spans);
                if covered {
                    seqs.push(entry.seq);
                    freed += entry.charge;
                }
                !covered
            });
            added += charge(entry.len() as u64);
            replacements.push(Replacement { entry, seqs, relies_on: copies.clone() });
        }
        if added >= freed {
            replacements.clear();
        }
        Ok(replacements)
    }
}

async fn replace(space: SpaceId, log: &mut dyn SpaceLog, replacement: &Replacement) -> Result<u64> {
    let claim = QuotaClaim::OwnerReserve;
    if replacement.seqs.is_empty() {
        return Ok(append_record(space, log, &replacement.entry, claim).await?.0);
    }
    log.replace(space, replacement, claim).await
}

async fn sweep(replica: &mut SpaceReplica, log: &mut dyn SpaceLog) -> Result<usize> {
    let Some(swept) = replica.run(|open| open.sweep()).await? else {
        return Ok(0);
    };
    replace(replica.space(), log, &swept).await?;
    list_again(replica, log).await?;
    Ok(swept.seqs.len())
}

pub(crate) async fn compact(
    replica: &mut SpaceReplica,
    log: &mut dyn SpaceLog,
    full: bool,
) -> Result<usize> {
    let crowded = replica
        .run(move |open| {
            Ok(!open.replaceable(full)?.is_empty() || (full && open.sweep()?.is_some()))
        })
        .await?;
    let space = replica.space();
    if !crowded || !log.owns(space).await? {
        return Ok(0);
    }
    if !log.checks_relied_entries() {
        return if full { Err(refuse(RelaySpaceError::OutdatedRelay)) } else { Ok(0) };
    }
    list_again(replica, log).await?;
    let mut replaced = sweep(replica, log).await?;
    let mut exported = false;
    for document in replica.run(move |open| open.replaceable(full)).await? {
        let mut sent = Vec::new();
        for mut part in replica.run(move |open| open.replacements(&document)).await? {
            part.relies_on.extend(&sent);
            sent.push(replace(space, log, &part).await?);
            replaced += part.seqs.len();
        }
        exported |= !sent.is_empty();
    }
    if exported {
        list_again(replica, log).await?;
        replaced += sweep(replica, log).await?;
    }
    Ok(replaced)
}
