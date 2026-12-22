use std::cmp::Reverse;
use std::collections::BTreeMap;

use shared_errors::Result;
use shared_types::{OperationSpan, QuotaClaim, SpaceRole};
use store::{SpaceHash, StoredSpaceEntry, StoredSpaceEntryKind, StoredSpaceEntryState};
use team_docs::{
    DeviceId, DocumentIdentity, HeldOperations, MAX_PAYLOAD_BYTES, RecordId, SpaceEntry, SpaceId,
    UpdateForm,
};

use crate::space_log::SpaceLog;
use crate::space_replica::{OpenSpace, SpaceReplica, accepted_record};
use crate::space_sync::{append_record, list_again};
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
    stored: u64,
    bytes: u64,
    largest: u64,
}

impl Stack {
    fn surplus_entries(&self) -> usize {
        self.entries.saturating_sub(1)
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

struct Replacement {
    entry: Vec<u8>,
    seqs: Vec<u64>,
}

fn charge(size: u64) -> u64 {
    size.saturating_add(ENTRY_OVERHEAD_BYTES)
}

fn merged_into(row: &StoredSpaceEntry) -> Option<&str> {
    row.document.as_deref().filter(|_| row.state == StoredSpaceEntryState::Merged)
}

fn spans_of(rows: &[&StoredSpaceEntry]) -> Vec<OperationSpan> {
    rows.iter().flat_map(|row| row.spans.iter().copied()).collect()
}

impl OpenSpace {
    fn is_garbage(&self, row: &StoredSpaceEntry) -> bool {
        matches!(row.state, StoredSpaceEntryState::Rejected(_))
            && self.keys.role_of(DeviceId::from_bytes(row.author)).is_none()
    }

    fn is_copy(&self, row: &StoredSpaceEntry) -> bool {
        row.kind == StoredSpaceEntryKind::FullExport
            && self.keys.role_of(DeviceId::from_bytes(row.author)).is_some_and(SpaceRole::is_admin)
    }

    fn own_copies<'a>(&self, rows: &[&'a StoredSpaceEntry]) -> Vec<&'a StoredSpaceEntry> {
        let own = *self.identity.device_id().as_bytes();
        let mut copies: Vec<&StoredSpaceEntry> = rows
            .iter()
            .copied()
            .filter(|row| self.is_copy(row) && row.author == own && !row.spans.is_empty())
            .collect();
        let mut index = 0;
        while index < copies.len() {
            let row = copies.remove(index);
            if !HeldOperations::of(&spans_of(&copies)).include(&row.spans) {
                copies.insert(index, row);
                index += 1;
            }
        }
        if copies.len() > DOCUMENT_ENTRIES {
            copies.clear();
        }
        copies
    }

    fn stacked<'a>(
        &self,
        rows: &'a [(u64, StoredSpaceEntry)],
        name: &str,
    ) -> (Vec<OperationSpan>, Vec<Loose<'a>>) {
        let merged: Vec<&(u64, StoredSpaceEntry)> =
            rows.iter().filter(|(_, row)| merged_into(row) == Some(name)).collect();
        let entries: Vec<&StoredSpaceEntry> = merged.iter().map(|(_, row)| row).collect();
        let copies = self.own_copies(&entries);
        let mut spans: BTreeMap<SpaceHash, &[OperationSpan]> = BTreeMap::new();
        for row in &entries {
            let held = spans.entry(row.hash).or_default();
            if !row.spans.is_empty() {
                *held = &row.spans;
            }
        }
        let loose = merged
            .iter()
            .filter(|(_, row)| !copies.iter().any(|copy| std::ptr::eq(*copy, row)))
            .filter_map(|(seq, row)| {
                let spans = spans.get(&row.hash).copied()?;
                Some(Loose { charge: charge(row.size), seq: *seq, spans })
            })
            .collect();
        (spans_of(&copies), loose)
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
        let retired = self.retired_programmes()?;
        let mut swept: Vec<(u64, u64)> = rows
            .iter()
            .filter(|(seq, row)| {
                self.is_garbage(row)
                    || merged_into(row).is_some_and(|name| retired.contains(name))
                    || (row.hash == head && *seq != first)
            })
            .map(|(seq, row)| (charge(row.size), *seq))
            .collect();
        for document in self.owned_documents()? {
            let (logged, loose) = self.stacked(&rows, &document.name());
            let held = HeldOperations::of(&logged);
            let covered = loose.iter().filter(|entry| held.include(entry.spans));
            swept.extend(covered.map(|entry| (entry.charge, entry.seq)));
        }
        swept.sort_unstable_by_key(|entry| Reverse(*entry));
        swept.truncate(MAX_REPLACED_ENTRIES);
        let freed: u64 = swept.iter().map(|(charge, _)| charge).sum();
        Ok((charge(record.len() as u64) < freed).then(|| Replacement {
            entry: record.to_vec(),
            seqs: swept.into_iter().map(|(_, seq)| seq).collect(),
        }))
    }

    fn replaceable(&self, full: bool) -> Result<Vec<DocumentIdentity>> {
        if !self.is_admin() {
            return Ok(Vec::new());
        }
        let rows = self.rows()?;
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
            let stacked = stack.entries > DOCUMENT_ENTRIES || stack.copies > DOCUMENT_ENTRIES;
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
        if self.owner(document)?.is_none() {
            return Ok(Vec::new());
        }
        let rows = self.rows()?;
        let (mut logged, mut loose) = self.stacked(&rows, &name);
        loose.sort_unstable_by_key(|entry| Reverse((entry.charge, entry.seq)));
        let mut replacements = Vec::new();
        let (mut added, mut freed) = (0, 0);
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
            replacements.push(Replacement { entry, seqs });
        }
        if added >= freed {
            replacements.clear();
        }
        Ok(replacements)
    }
}

async fn replace(
    space: SpaceId,
    log: &mut dyn SpaceLog,
    Replacement { entry, seqs }: Replacement,
) -> Result<usize> {
    let claim = QuotaClaim::OwnerReserve;
    if seqs.is_empty() {
        append_record(space, log, &entry, claim).await?;
    } else {
        log.replace(space, &entry, &seqs, claim).await?;
    }
    Ok(seqs.len())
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
    list_again(replica, log).await?;
    let mut replaced = 0;
    if let Some(swept) = replica.run(|open| open.sweep()).await? {
        replaced += replace(space, log, swept).await?;
        list_again(replica, log).await?;
    }
    for document in replica.run(move |open| open.replaceable(full)).await? {
        for part in replica.run(move |open| open.replacements(&document)).await? {
            replaced += replace(space, log, part).await?;
        }
    }
    if replaced > 0 {
        list_again(replica, log).await?;
    }
    Ok(replaced)
}
