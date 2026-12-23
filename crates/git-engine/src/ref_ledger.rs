use std::time::{SystemTime, UNIX_EPOCH};

use git2::{ErrorCode, Oid, Reference, Repository};
use shared_errors::Error;

use crate::repository::git_err;

const LEDGER: &str = "ref_ledger";
const LEDGER_REF_NAME_NOT_UTF8: &str = "ledger ref name is not valid UTF-8";

pub(crate) fn unix_now() -> Result<i64, Error> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .map_err(|error| Error::Validation { reason: error.to_string() })
}

/// The next unused sequence number under `prefix`, so entries are named
/// `<prefix><n>` and read back oldest-first by that number.
pub(crate) fn next_sequence(repo: &Repository, prefix: &str) -> Result<u128, Error> {
    let glob = format!("{prefix}*");
    let mut highest: Option<u128> = None;
    for reference in repo.references_glob(&glob).map_err(|err| git_err(LEDGER, err))? {
        let reference = reference.map_err(|err| git_err(LEDGER, err))?;
        let Some(name) = reference.name() else { continue };
        let Some(suffix) = name.strip_prefix(prefix) else { continue };
        let Ok(sequence) = suffix.parse::<u128>() else { continue };
        highest = Some(match highest {
            Some(current) => current.max(sequence),
            None => sequence,
        });
    }
    Ok(match highest {
        Some(value) => value.saturating_add(1),
        None => 0,
    })
}

pub(crate) struct LedgerEntryRef<'repo> {
    pub id: String,
    pub reference: Reference<'repo>,
}

/// Every ref under `prefix`, each carrying the id parsed from its own name,
/// capped at `max_entries` so a huge ledger cannot make a caller unbounded.
pub(crate) fn all_entries<'repo>(
    repo: &'repo Repository,
    prefix: &str,
    max_entries: usize,
) -> Result<Vec<LedgerEntryRef<'repo>>, Error> {
    let glob = format!("{prefix}*");
    let mut entries = Vec::new();
    for reference in repo.references_glob(&glob).map_err(|err| git_err(LEDGER, err))? {
        let reference = reference.map_err(|err| git_err(LEDGER, err))?;
        let name = reference
            .name()
            .ok_or_else(|| Error::Validation { reason: LEDGER_REF_NAME_NOT_UTF8.to_owned() })?;
        let id = name.strip_prefix(prefix).unwrap_or(name).to_owned();
        entries.push(LedgerEntryRef { id, reference });
        if entries.len() >= max_entries {
            break;
        }
    }
    Ok(entries)
}

pub(crate) enum PublishOutcome {
    Published,
    Collision,
}

/// Publishes `ref_name` to `commit_oid` only if it does not already exist,
/// so two writers racing for the same id never silently overwrite a ledger
/// entry; the caller maps `Collision` to its own typed refusal.
pub(crate) fn publish_entry(
    repo: &Repository,
    ref_name: &str,
    commit_oid: Oid,
    message: &str,
) -> Result<PublishOutcome, Error> {
    match repo.reference(ref_name, commit_oid, false, message) {
        Ok(_) => Ok(PublishOutcome::Published),
        Err(error) if matches!(error.code(), ErrorCode::Exists | ErrorCode::Locked) => {
            Ok(PublishOutcome::Collision)
        }
        Err(error) => Err(git_err(LEDGER, error)),
    }
}

/// Splits ledger handles into expired and kept, oldest first by time then
/// by size budget. Pure decision logic shared by any time-and-size-bounded
/// ledger (discards now; the undo/redo journal, NGG-4364, later).
pub(crate) fn partition_expired<T>(
    mut entries: Vec<(T, i64, u64)>,
    now: i64,
    retention_seconds: i64,
    max_total_bytes: u64,
) -> (Vec<T>, Vec<T>) {
    entries.sort_by_key(|(_, created_at, _)| *created_at);
    let mut expired = Vec::new();
    let mut survivors = Vec::new();
    for (handle, created_at, size_bytes) in entries {
        if now.saturating_sub(created_at) > retention_seconds {
            expired.push(handle);
        } else {
            survivors.push((handle, size_bytes));
        }
    }
    let mut used: u64 = survivors.iter().map(|(_, size_bytes)| *size_bytes).sum();
    let mut kept = Vec::new();
    for (handle, size_bytes) in survivors {
        if used > max_total_bytes {
            used = used.saturating_sub(size_bytes);
            expired.push(handle);
        } else {
            kept.push(handle);
        }
    }
    (expired, kept)
}
