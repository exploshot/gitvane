use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use shared_errors::Result;
use shared_types::QuotaClaim;
use store::{SpaceHash, SpaceRejection, StoredSpaceEntry, StoredSpaceEntryState};
use team_docs::{DeviceId, DocumentIdentity, SpaceEntry, UpdateForm};

use crate::space_log::SpaceLog;
use crate::space_programmes::{Lineage, stored_programme};
use crate::space_replica::{OpenSpace, SpaceReplica};
use crate::space_sync::{append_record, drain, list_again};
use crate::team_document_sync::NamedReplica;

const MAX_REPLACED_ENTRIES: usize = 1_000;
const DOCUMENT_ENTRIES: usize = 50;
const SURPLUS_ENTRIES: usize = 200;
const SURPLUS_BYTES: u64 = 8 * 1024 * 1024;
const ENTRY_OVERHEAD_BYTES: u64 = 1024;

#[derive(Default)]
struct Stack {
    entries: usize,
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
}

struct Replacement {
    first: Vec<u8>,
    later: Vec<Vec<u8>>,
    seqs: Vec<u64>,
}

fn charge(size: u64) -> u64 {
    size.saturating_add(ENTRY_OVERHEAD_BYTES)
}

fn merged_into(row: &StoredSpaceEntry) -> Option<&str> {
    row.document.as_deref().filter(|_| row.state == StoredSpaceEntryState::Merged)
}

impl OpenSpace {
    fn retired_programmes(&self, rows: &[(u64, StoredSpaceEntry)]) -> Result<BTreeSet<String>> {
        let logged: BTreeSet<&str> = rows.iter().filter_map(|(_, row)| merged_into(row)).collect();
        let members = self.members();
        let mut retired = BTreeSet::new();
        for Lineage { current, mut earlier, .. } in self.lineages()? {
            earlier.retain(|document| logged.contains(document.name().as_str()));
            if earlier.is_empty() {
                continue;
            }
            let arrived = stored_programme(&self.store, &current.name())?.present()?;
            for name in earlier.iter().map(DocumentIdentity::name) {
                let authors = stored_programme(&self.store, &name)?.present()?;
                let settled = authors
                    .iter()
                    .all(|author| arrived.contains(author) || !members.contains_key(author));
                if settled {
                    retired.insert(name);
                }
            }
        }
        Ok(retired)
    }

    fn garbage(&self, rows: &[(u64, StoredSpaceEntry)]) -> Result<BTreeSet<u64>> {
        let retired = self.retired_programmes(rows)?;
        Ok(rows
            .iter()
            .filter(|(_, row)| {
                self.is_unreadable(row)
                    || merged_into(row).is_some_and(|name| retired.contains(name))
            })
            .map(|(seq, _)| *seq)
            .collect())
    }

    fn is_unreadable(&self, row: &StoredSpaceEntry) -> bool {
        row.state == StoredSpaceEntryState::Rejected(SpaceRejection::UnknownAuthor)
            && self.keys.role_of(DeviceId::from_bytes(row.author)).is_none()
    }

    fn replaceable(&self, full: bool) -> Result<Vec<DocumentIdentity>> {
        if !self.is_admin() {
            return Ok(Vec::new());
        }
        let rows = self.rows()?;
        let mut stacks: BTreeMap<&str, Stack> = BTreeMap::new();
        for (_, row) in &rows {
            if let Some(document) = merged_into(row) {
                let stack = stacks.entry(document).or_default();
                let bytes = charge(row.size);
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
        let sweep = if full && !self.garbage(&rows)?.is_empty() {
            documents.iter().min_by_key(|(stack, _)| stack.bytes).map(|(_, held)| held.clone())
        } else {
            None
        };
        documents.sort_by_key(|(stack, _)| Reverse(stack.surplus_bytes()));
        let mut entries: usize = documents.iter().map(|(stack, _)| stack.surplus_entries()).sum();
        let mut bytes: u64 = documents.iter().map(|(stack, _)| stack.surplus_bytes()).sum();
        let crowded = entries > SURPLUS_ENTRIES || bytes > SURPLUS_BYTES;
        documents.retain(|(stack, _)| {
            let relieves = crowded && (entries > SURPLUS_ENTRIES / 2 || bytes > SURPLUS_BYTES / 2);
            let wanted = stack.surplus_entries() > 0
                && (full || relieves || stack.entries > DOCUMENT_ENTRIES);
            if wanted {
                entries -= stack.surplus_entries();
                bytes -= stack.surplus_bytes();
            }
            wanted
        });
        let sweep = sweep.filter(|_| documents.is_empty());
        Ok(documents.into_iter().map(|(_, document)| document).chain(sweep).collect())
    }

    fn replacement(
        &self,
        document: &DocumentIdentity,
        sweeps: bool,
    ) -> Result<Option<Replacement>> {
        let name = document.name();
        let replica = NamedReplica::stored(&self.store, &name)?;
        if self.owner(document)?.is_none() {
            return Ok(None);
        }
        let held = replica.document().held_operations();
        let rows = self.rows()?;
        let covered: BTreeSet<SpaceHash> = rows
            .iter()
            .map(|(_, row)| row)
            .filter(|row| merged_into(row) == Some(name.as_str()))
            .filter(|row| !row.spans.is_empty() && held.include(&row.spans))
            .map(|row| row.hash)
            .collect();
        let garbage = if sweeps { self.garbage(&rows)? } else { BTreeSet::new() };
        let mut listed: Vec<(u64, u64)> = rows
            .iter()
            .filter(|(seq, row)| covered.contains(&row.hash) || garbage.contains(seq))
            .map(|(seq, row)| (charge(row.size), *seq))
            .collect();
        listed.sort_unstable_by_key(|entry| Reverse(*entry));
        listed.truncate(MAX_REPLACED_ENTRIES);
        let form = UpdateForm::FullExport;
        let sealed = replica
            .document()
            .updates_since(&[])?
            .iter()
            .map(|payload| SpaceEntry::seal(&self.keys, &self.identity, document, form, payload))
            .collect::<Result<Vec<_>>>()?;
        let added: u64 = sealed.iter().map(|entry| charge(entry.len() as u64)).sum();
        let freed: u64 = listed.iter().map(|(charge, _)| charge).sum();
        let mut parts = sealed.into_iter();
        let Some(first) = parts.next().filter(|_| added < freed) else {
            return Ok(None);
        };
        let seqs = listed.into_iter().map(|(_, seq)| seq).collect();
        Ok(Some(Replacement { first, later: parts.collect(), seqs }))
    }
}

pub(crate) async fn compact(
    replica: &mut SpaceReplica,
    log: &mut dyn SpaceLog,
    full: bool,
) -> Result<usize> {
    if replica.run(move |open| open.replaceable(full)).await?.is_empty() {
        return Ok(0);
    }
    let space = replica.space();
    if !log.owns(space).await? {
        return Ok(0);
    }
    list_again(replica, log).await?;
    let mut replaced = 0;
    for document in replica.run(move |open| open.replaceable(full)).await? {
        let sweeps = replaced == 0;
        let replacement = replica.run(move |open| open.replacement(&document, sweeps)).await?;
        let Some(Replacement { first, later, seqs }) = replacement else {
            continue;
        };
        for part in &later {
            append_record(space, log, part, QuotaClaim::OwnerReserve).await?;
        }
        log.replace(space, &first, &seqs, QuotaClaim::OwnerReserve).await?;
        replaced += seqs.len();
    }
    if replaced > 0 {
        drain(replica, log).await?;
    }
    Ok(replaced)
}
