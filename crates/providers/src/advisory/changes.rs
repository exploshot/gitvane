use std::collections::BTreeSet;
use std::time::Duration;

use futures_util::stream::{self, StreamExt};
use reqwest::{StatusCode, Url, header::HeaderMap};
use sha2::{Digest, Sha256};
use shared_errors::Result;
use shared_types::dependency_insights::{
    AdvisoryChanges, AdvisoryFreshness, AdvisoryProvenance, Ecosystem,
    MAX_ADVISORY_ARCHIVE_ENTRY_BYTES,
};

use super::download::accepted;
use super::record::{ImportedRecord, identifier, import_record};
use super::{
    ADVISORY_BUNDLE_DEADLINE_SECONDS, AdvisoryResponse, AdvisoryTransport,
    OSV_BULK_ORIGIN_ALLOWLIST, invalid,
};
use crate::transport::origin::InstanceOrigin;

const MAX_INCREMENTAL_CHANGES: usize = 3_000;
const MAX_INCREMENTAL_AGE_MILLIS: i64 = 30 * 24 * 3_600_000;
const CHANGE_OVERLAP_MILLIS: i64 = 48 * 3_600_000;
const MAX_CHANGE_LINE_BYTES: usize = 384;
const RECORD_REQUESTS: usize = 8;
const CHANGE_LIST_FILE: &str = "modified_id.csv";
const CHANGE_LIST_ID: &str = "osv-change-list";
const REVISION_DOMAIN: &[u8] = b"gitvane-advisory-changes-v1";

pub struct ChangeRequest {
    ecosystem: Ecosystem,
    byte_budget: u64,
    fetched_at_millis: i64,
    base_revision: String,
    base_fetched_at_millis: i64,
}

impl ChangeRequest {
    pub fn ecosystem(&self) -> Ecosystem {
        self.ecosystem
    }

    pub fn since(
        previous: &AdvisoryProvenance,
        ecosystem: Ecosystem,
        byte_budget: u64,
        fetched_at_millis: i64,
    ) -> Option<Self> {
        let base_fetched_at_millis = previous.fetched_at_millis?;
        let age = fetched_at_millis.checked_sub(base_fetched_at_millis)?;
        if previous.freshness == AdvisoryFreshness::Invalid
            || !(0..=MAX_INCREMENTAL_AGE_MILLIS).contains(&age)
        {
            return None;
        }
        Some(Self {
            ecosystem,
            byte_budget,
            fetched_at_millis,
            base_revision: previous.bundle_revision_sha256.clone()?,
            base_fetched_at_millis,
        })
    }
}

pub async fn download_changes(
    transport: &dyn AdvisoryTransport,
    request: ChangeRequest,
) -> Result<Option<AdvisoryChanges>> {
    tokio::time::timeout(
        Duration::from_secs(ADVISORY_BUNDLE_DEADLINE_SECONDS),
        changes(transport, request),
    )
    .await
    .map_err(|_| invalid(CHANGE_LIST_ID, "change deadline exceeded"))?
}

async fn changes(
    transport: &dyn AdvisoryTransport,
    request: ChangeRequest,
) -> Result<Option<AdvisoryChanges>> {
    let origin = InstanceOrigin::parse(OSV_BULK_ORIGIN_ALLOWLIST[0])?;
    let ecosystem = request.ecosystem;
    let cutoff = request.base_fetched_at_millis.saturating_sub(CHANGE_OVERLAP_MILLIS);
    let list = origin.resolve(&[ecosystem.osv_name(), CHANGE_LIST_FILE], &[])?;
    let Some(identifiers) = changed_identifiers(transport, list, cutoff).await? else {
        return Ok(None);
    };
    let requests: Vec<_> = identifiers
        .iter()
        .cloned()
        .map(|id| fetch_record(transport, &origin, ecosystem, id))
        .collect();
    let mut records = stream::iter(requests).buffered(RECORD_REQUESTS);
    let mut hash = Sha256::new();
    hash.update(REVISION_DOMAIN);
    hash.update(request.base_revision.as_bytes());
    let mut transferred = 0_u64;
    let mut packages = Vec::new();
    let mut rejected = Vec::new();
    let mut rejected_records = 0;
    while let Some(record) = records.next().await {
        let Some((id, bytes)) = record? else {
            return Ok(None);
        };
        transferred = transferred.saturating_add(bytes.len() as u64);
        if transferred > request.byte_budget {
            return Ok(None);
        }
        hash.update(id.as_bytes());
        hash.update(Sha256::digest(&bytes));
        match import_record(&format!("{id}.json"), &bytes, ecosystem)? {
            ImportedRecord::Accepted(accepted) => {
                if accepted.iter().any(|package| package.finding.identifier.primary != id) {
                    return Ok(None);
                }
                packages.extend(accepted);
            }
            ImportedRecord::Rejected { markers, .. } => {
                rejected_records += 1;
                rejected.extend(markers.into_iter().map(|mut marker| {
                    marker.identifier.clone_from(&id);
                    marker
                }));
            }
        }
    }
    Ok(Some(AdvisoryChanges {
        revision: format!("{:x}", hash.finalize()),
        base_revision: request.base_revision,
        fetched_at_millis: request.fetched_at_millis,
        identifiers,
        packages,
        rejected,
        rejected_records,
    }))
}

async fn published(
    transport: &dyn AdvisoryTransport,
    url: Url,
) -> Result<Option<AdvisoryResponse>> {
    let response = transport.get(url, HeaderMap::new()).await?;
    if response.status == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    accepted(&response)?;
    Ok(Some(response))
}

async fn changed_identifiers(
    transport: &dyn AdvisoryTransport,
    url: Url,
    cutoff: i64,
) -> Result<Option<BTreeSet<String>>> {
    let Some(mut response) = published(transport, url).await? else {
        return Ok(None);
    };
    let mut identifiers = BTreeSet::new();
    let mut pending = Vec::new();
    let mut lines = 0;
    while let Some(chunk) = response.body.next_chunk().await? {
        pending.extend_from_slice(&chunk);
        let mut start = 0;
        while let Some(length) = pending[start..].iter().position(|byte| *byte == b'\n') {
            let Some((modified, id)) = parse_change(&pending[start..start + length]) else {
                return Ok(None);
            };
            if modified < cutoff {
                return Ok(Some(identifiers));
            }
            lines += 1;
            if lines > MAX_INCREMENTAL_CHANGES {
                return Ok(None);
            }
            identifiers.insert(id);
            start += length + 1;
        }
        pending.drain(..start);
        if pending.len() > MAX_CHANGE_LINE_BYTES {
            return Ok(None);
        }
    }
    Ok(None)
}

fn parse_change(line: &[u8]) -> Option<(i64, String)> {
    let text = std::str::from_utf8(line).ok()?;
    let (modified, id) = text.trim_end_matches('\r').split_once(',')?;
    let modified = chrono::DateTime::parse_from_rfc3339(modified).ok()?;
    identifier(CHANGE_LIST_ID, id).ok()?;
    (line.len() <= MAX_CHANGE_LINE_BYTES).then(|| (modified.timestamp_millis(), id.to_owned()))
}

async fn fetch_record(
    transport: &dyn AdvisoryTransport,
    origin: &InstanceOrigin,
    ecosystem: Ecosystem,
    id: String,
) -> Result<Option<(String, Vec<u8>)>> {
    let url = origin.resolve(&[ecosystem.osv_name(), &format!("{id}.json")], &[])?;
    let Some(mut response) = published(transport, url).await? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    while let Some(chunk) = response.body.next_chunk().await? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() as u64 > MAX_ADVISORY_ARCHIVE_ENTRY_BYTES {
            return Ok(None);
        }
    }
    if response.content_length.is_some_and(|length| length != bytes.len() as u64) {
        return Err(invalid(&id, "record content length mismatch"));
    }
    Ok(Some((id, bytes)))
}
