use std::collections::BTreeSet;

use serde::Serialize;
use shared_errors::{Error, RelaySpaceError, Result};
use shared_types::QuotaClaim;
use store::SpaceHash;
use team_docs::{SpaceId, refuse};

use crate::multiplan::now_ms;
use crate::space_compaction::compact;
use crate::space_log::SpaceLog;
use crate::space_programmes::{local_programmes, state_programmes};
use crate::space_replica::{Arrival, Outgoing, PullOutcome, SpaceReplica};

const BATCH_BYTES: usize = 16 * 1024 * 1024;
const BATCH_ENTRIES: usize = 100;
const MAX_LISTED_ENTRIES: usize = 1 << 20;
const MAX_LISTINGS: usize = 4;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishOutcome {
    pub pulled: PullOutcome,
    pub published: usize,
    pub held: Vec<String>,
    pub facts_wait: bool,
    pub unread: BTreeSet<String>,
    pub oversized: BTreeSet<String>,
    pub replaced: usize,
}

fn malformed() -> Error {
    refuse(RelaySpaceError::Malformed)
}

pub async fn pull(replica: &mut SpaceReplica, log: &mut dyn SpaceLog) -> Result<PullOutcome> {
    drain(replica, log).await?;
    replica.run(|open| open.finish()).await
}

pub async fn publish(replica: &mut SpaceReplica, log: &mut dyn SpaceLog) -> Result<PublishOutcome> {
    let mut outcome = send(replica, log, false).await?;
    outcome.replaced = compact(replica, log, false).await?;
    outcome.pulled = replica.run(|open| open.finish()).await?;
    Ok(outcome)
}

pub async fn make_room(
    replica: &mut SpaceReplica,
    log: &mut dyn SpaceLog,
) -> Result<PublishOutcome> {
    drain(replica, log).await?;
    let replaced = compact(replica, log, true).await?;
    let mut outcome = publish(replica, log).await?;
    outcome.replaced += replaced;
    Ok(outcome)
}

pub(crate) async fn send(
    replica: &mut SpaceReplica,
    log: &mut dyn SpaceLog,
    exports_only: bool,
) -> Result<PublishOutcome> {
    let space = replica.space();
    drain(replica, log).await?;
    let mut outcome = PublishOutcome::default();
    if !exports_only {
        let store = replica.store()?;
        let programmes = local_programmes(&store, space, now_ms()?).await?;
        let stated = replica.run(move |open| state_programmes(open, programmes)).await?;
        outcome.held = stated.held;
        outcome.facts_wait = stated.facts_wait;
        outcome.unread = stated.unread;
        outcome.oversized = stated.oversized;
    }
    for document in replica.run(|open| open.owned_documents()).await? {
        let name = document.name();
        match replica.run(move |open| open.outgoing(&document, exports_only)).await? {
            Outgoing::Held => outcome.held.push(name),
            Outgoing::Entries { sealed, claim } => {
                for bytes in &sealed {
                    let hash = log.put(space, bytes, claim).await?;
                    log.append(space, hash, claim).await?;
                    outcome.published += 1;
                }
            }
        }
    }
    if outcome.published > 0 {
        drain(replica, log).await?;
    }
    Ok(outcome)
}

pub(crate) async fn drain(replica: &mut SpaceReplica, log: &mut dyn SpaceLog) -> Result<()> {
    let space = replica.space();
    let store = replica.store()?;
    let _puller = store.lock_space(space.as_bytes()).await?;
    for _ in 0..MAX_LISTINGS {
        if advance(replica, log).await? && !replica.run(|open| Ok(open.must_list_again())).await? {
            return replica.run(|open| open.count_unsaved()).await;
        }
        restore(replica, log).await?;
    }
    Err(malformed())
}

pub(crate) async fn list_again(replica: &mut SpaceReplica, log: &mut dyn SpaceLog) -> Result<()> {
    replica
        .run(|open| {
            open.doubt_list();
            Ok(())
        })
        .await?;
    drain(replica, log).await
}

async fn advance(replica: &mut SpaceReplica, log: &mut dyn SpaceLog) -> Result<bool> {
    let space = replica.space();
    let (cursor, held) = replica.run(|open| open.position()).await?;
    let mut tail = list_log(space, log, cursor.saturating_sub(1)).await?;
    if cursor > 0 {
        if held.is_none_or(|hash| tail.first() != Some(&(cursor, hash))) {
            return Ok(false);
        }
        tail.remove(0);
    }
    read(replica, log, cursor, &tail).await?;
    if !retry_due(replica, log).await? {
        return Ok(false);
    }
    if !replica.run(|open| open.waits_for_missing()).await? {
        return Ok(true);
    }
    let listed = list_log(space, log, 0).await?;
    let Some(absent) = replica.run(move |open| open.absent(listed)).await? else {
        return Ok(false);
    };
    read(replica, log, 0, &absent).await?;
    retry_due(replica, log).await
}

async fn read(
    replica: &mut SpaceReplica,
    log: &mut dyn SpaceLog,
    mut after: u64,
    listed: &[(u64, SpaceHash)],
) -> Result<()> {
    for part in listed.chunks(BATCH_ENTRIES) {
        let entries = part.to_vec();
        let known = replica.run(move |open| open.known(&entries)).await?;
        after = take(replica, log, after, part, &known).await?;
    }
    Ok(())
}

async fn retry_due(replica: &mut SpaceReplica, log: &mut dyn SpaceLog) -> Result<bool> {
    let space = replica.space();
    loop {
        let due = replica.run(|open| open.due()).await?;
        if due.is_empty() {
            return Ok(true);
        }
        for group in due {
            for entry in &group {
                let page = log.entries_after(space, entry.0.saturating_sub(1)).await?;
                if page.first() != Some(entry) {
                    return Ok(false);
                }
            }
            take(replica, log, 0, &group, &BTreeSet::new()).await?;
        }
    }
}

async fn take(
    replica: &mut SpaceReplica,
    log: &mut dyn SpaceLog,
    mut after: u64,
    listed: &[(u64, SpaceHash)],
    known: &BTreeSet<SpaceHash>,
) -> Result<u64> {
    let space = replica.space();
    let mut seen = BTreeSet::new();
    let (once, repeated): (Vec<_>, Vec<_>) =
        listed.iter().copied().partition(|(_, hash)| seen.insert(*hash));
    let mut arrivals = Vec::new();
    let mut size = 0;
    for (index, &(seq, hash)) in once.iter().enumerate() {
        let bytes = if known.contains(&hash) { None } else { Some(log.get(space, hash).await?) };
        size += bytes.as_ref().map_or(0, Vec::len);
        arrivals.push(Arrival { seq, hash, bytes });
        if size >= BATCH_BYTES || arrivals.len() >= BATCH_ENTRIES || index + 1 == once.len() {
            let batch = std::mem::take(&mut arrivals);
            size = 0;
            replica.run(move |open| open.ingest(after, batch)).await?;
            after = seq;
        }
    }
    for part in repeated.chunks(BATCH_ENTRIES) {
        let rows = part.iter().map(|&(seq, hash)| Arrival { seq, hash, bytes: None }).collect();
        replica.run(move |open| open.ingest(0, rows)).await?;
    }
    Ok(listed.last().map_or(after, |(seq, _)| *seq))
}

pub(crate) async fn list_log(
    space: SpaceId,
    log: &mut dyn SpaceLog,
    mut after: u64,
) -> Result<Vec<(u64, SpaceHash)>> {
    let mut listed: Vec<(u64, SpaceHash)> = Vec::new();
    loop {
        let page = log.entries_after(space, after).await?;
        if page.is_empty() {
            return Ok(listed);
        }
        after = page
            .iter()
            .try_fold(after, |last, (seq, _)| (*seq > last).then_some(*seq))
            .filter(|_| listed.len() + page.len() <= MAX_LISTED_ENTRIES)
            .ok_or_else(malformed)?;
        listed.extend(page);
    }
}

pub(crate) async fn append_record(
    space: SpaceId,
    log: &mut dyn SpaceLog,
    record: &[u8],
    claim: QuotaClaim,
) -> Result<(u64, SpaceHash)> {
    let hash = log.put(space, record, claim).await?;
    Ok((log.append(space, hash, claim).await?, hash))
}

async fn restore(replica: &mut SpaceReplica, log: &mut dyn SpaceLog) -> Result<()> {
    let space = replica.space();
    let mut listed = list_log(space, log, 0).await?;
    let present: BTreeSet<SpaceHash> = listed.iter().map(|(_, hash)| *hash).collect();
    let missing = replica.run(move |open| open.missing_records(&present)).await?;
    let lost = !missing.records.is_empty();
    for record in missing.records {
        let (seq, hash) = append_record(space, log, &record, missing.claim).await?;
        if listed.last().is_some_and(|(last, _)| seq <= *last) {
            return Err(malformed());
        }
        listed.push((seq, hash));
    }
    replica.run(move |open| open.rewind(&listed, lost)).await
}
