use std::cmp::Ordering;
use std::collections::BTreeSet;

use shared_errors::{Error, Result};
use shared_types::history_purge::RefScope;
use shared_types::repository_insights::{
    HistorySizeOutcome, HistorySizeReport, HistorySizeUnavailable, LargeHistoryBlob,
    SIZE_INSIGHT_LIMIT, SIZE_INSIGHT_SCHEMA_VERSION,
};

pub fn audit(
    repo_path: &str,
    scope: &RefScope,
    cache: Option<&store::engine::Engine>,
    checkpoint: &impl Fn() -> Result<()>,
) -> Result<HistorySizeOutcome> {
    let snapshot =
        match git_engine::history_blob_headers::capture_history_blob_snapshot(repo_path, scope) {
            Ok(snapshot) => snapshot,
            Err(
                Error::Git { .. }
                | Error::Repo { .. }
                | Error::RepositoryNotFound { .. }
                | Error::RepositoryPathUnavailable { .. },
            ) => {
                return Ok(HistorySizeOutcome::Unavailable {
                    reason: HistorySizeUnavailable::Repository,
                });
            }
            Err(error) => return Err(error),
        };
    if snapshot.head_oid.is_none() {
        return Ok(HistorySizeOutcome::Unavailable { reason: HistorySizeUnavailable::Head });
    }
    if snapshot.shallow {
        return Ok(HistorySizeOutcome::Unavailable { reason: HistorySizeUnavailable::ScanLimit });
    }
    if let Some(database) = cache
        && let Some(report) =
            store::get_history_size_report(database, &snapshot.repository_id, &snapshot.digest)?
    {
        return Ok(HistorySizeOutcome::Ready(report));
    }
    let mut blobs: Vec<LargeHistoryBlob> = Vec::with_capacity(SIZE_INSIGHT_LIMIT);
    let mut reachable_at_head = BTreeSet::new();
    let complete = git_engine::history_blob_headers::walk_history_blob_headers(
        repo_path,
        &snapshot,
        checkpoint,
        &mut |header| {
            let oid = header.oid.to_string();
            if header.reachable_at_head {
                reachable_at_head.insert(oid.clone());
            }
            if let Some(existing) =
                blobs.iter_mut().find(|row| row.path == header.path && row.oid == oid)
            {
                existing.last_commit = header.commit_oid.to_string();
                existing.at_head |= header.at_head;
                existing.retained_at_head |= header.reachable_at_head;
                return Ok(());
            }
            let candidate = LargeHistoryBlob {
                path: header.path.to_owned(),
                oid,
                size_bytes: header.size_bytes,
                first_commit: header.commit_oid.to_string(),
                last_commit: header.commit_oid.to_string(),
                at_head: header.at_head,
                retained_at_head: header.reachable_at_head,
            };
            if blobs.len() < SIZE_INSIGHT_LIMIT {
                blobs.push(candidate);
            } else if let Some((worst, row)) =
                blobs.iter().enumerate().max_by(|(_, left), (_, right)| rank(left, right))
                && rank(&candidate, row) == Ordering::Less
            {
                blobs[worst] = candidate;
            }
            Ok(())
        },
    );
    let complete = match complete {
        Ok(complete) => complete,
        Err(Error::Validation { reason })
            if reason == git_engine::history_blob_headers::PATH_UNAVAILABLE =>
        {
            return Ok(HistorySizeOutcome::Unavailable { reason: HistorySizeUnavailable::Path });
        }
        Err(error) => return Err(error),
    };
    if !complete {
        return Ok(HistorySizeOutcome::Unavailable { reason: HistorySizeUnavailable::ScanLimit });
    }
    let current =
        match git_engine::history_blob_headers::capture_history_blob_snapshot(repo_path, scope) {
            Ok(snapshot) => snapshot,
            Err(
                Error::Git { .. }
                | Error::Repo { .. }
                | Error::RepositoryNotFound { .. }
                | Error::RepositoryPathUnavailable { .. },
            ) => {
                return Ok(HistorySizeOutcome::Unavailable {
                    reason: HistorySizeUnavailable::Repository,
                });
            }
            Err(error) => return Err(error),
        };
    if current != snapshot {
        return Ok(HistorySizeOutcome::Unavailable { reason: HistorySizeUnavailable::Changed });
    }
    blobs.sort_by(rank);
    let mut counted = BTreeSet::new();
    let estimated_reclaimable_bytes = blobs.iter().fold(0u64, |total, row| {
        if !reachable_at_head.contains(&row.oid) && counted.insert(row.oid.as_str()) {
            total.saturating_add(row.size_bytes)
        } else {
            total
        }
    });
    let report = HistorySizeReport {
        schema_version: SIZE_INSIGHT_SCHEMA_VERSION,
        snapshot: snapshot.digest,
        blobs,
        estimated_reclaimable_bytes,
    };
    if let Some(database) = cache {
        store::put_history_size_report(database, &snapshot.repository_id, &report)?;
    }
    Ok(HistorySizeOutcome::Ready(report))
}

fn rank(left: &LargeHistoryBlob, right: &LargeHistoryBlob) -> Ordering {
    right
        .size_bytes
        .cmp(&left.size_bytes)
        .then_with(|| left.path.cmp(&right.path))
        .then_with(|| left.oid.cmp(&right.oid))
}
