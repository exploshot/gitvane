use std::collections::BTreeSet;

use shared_errors::{Error, RelaySpaceError, Result};
use shared_types::QuotaClaim;
use store::SpaceHash;
use team_docs::SpaceId;

use crate::space_log::SpaceLog;
use crate::space_replica::{Arrival, Outgoing, PullOutcome, SpaceReplica};

const BATCH_BYTES: usize = 16 * 1024 * 1024;
const BATCH_ENTRIES: usize = 100;
const MAX_LISTED_ENTRIES: usize = 1 << 20;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PublishOutcome {
    pub pulled: PullOutcome,
    pub published: usize,
    pub held: Vec<String>,
}

fn malformed() -> Error {
    Error::RelaySpace { reason: RelaySpaceError::Malformed }
}

pub async fn pull(replica: &mut SpaceReplica, log: &mut dyn SpaceLog) -> Result<PullOutcome> {
    drain(replica, log).await?;
    replica.run(|open| open.finish()).await
}

pub async fn publish(replica: &mut SpaceReplica, log: &mut dyn SpaceLog) -> Result<PublishOutcome> {
    let mut outcome = send(replica, log, false).await?;
    outcome.pulled = replica.run(|open| open.finish()).await?;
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
    let mut rewound = false;
    let (mut after, tail) = loop {
        let (cursor, held) = replica.run(|open| open.position()).await?;
        let mut tail = list_log(space, log, cursor.saturating_sub(1)).await?;
        if cursor > 0 {
            if held.is_none_or(|hash| tail.first() != Some(&(cursor, hash))) {
                if rewound {
                    return Err(malformed());
                }
                rewound = true;
                restore(replica, log).await?;
                continue;
            }
            tail.remove(0);
        }
        break (cursor, tail);
    };
    for part in tail.chunks(BATCH_ENTRIES) {
        let listed = part.to_vec();
        let known = replica.run(move |open| open.known(&listed)).await?;
        after = take(replica, log, after, part, &known).await?;
    }
    loop {
        let due = replica.run(|open| open.due()).await?;
        if due.is_empty() {
            return Ok(());
        }
        for group in due {
            let mut listed = Vec::new();
            for (seq, hash) in group {
                let first = log.entries_after(space, seq.saturating_sub(1)).await?;
                if first.first() == Some(&(seq, hash)) {
                    listed.push((seq, hash));
                } else {
                    replica.run(move |open| open.forget(seq, &hash)).await?;
                }
            }
            take(replica, log, 0, &listed, &BTreeSet::new()).await?;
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
    let mut arrivals = Vec::new();
    let mut size = 0;
    for (index, &(seq, hash)) in listed.iter().enumerate() {
        let bytes = if known.contains(&hash) { None } else { Some(log.get(space, hash).await?) };
        size += bytes.as_ref().map_or(0, Vec::len);
        arrivals.push(Arrival { seq, hash, bytes });
        if size >= BATCH_BYTES || arrivals.len() >= BATCH_ENTRIES || index + 1 == listed.len() {
            let batch = std::mem::take(&mut arrivals);
            size = 0;
            replica.run(move |open| open.ingest(after, batch)).await?;
            after = seq;
        }
    }
    Ok(after)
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
    for record in missing.records {
        let (seq, hash) = append_record(space, log, &record, missing.claim).await?;
        if listed.last().is_some_and(|(last, _)| seq <= *last) {
            return Err(malformed());
        }
        listed.push((seq, hash));
    }
    replica.run(move |open| open.rewind(&listed)).await
}
