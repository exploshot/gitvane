use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use shared_errors::{Error, RemoteCloneRefusal, Result};
use shared_types::remote_clone::{
    CloneCancelOutcome, CloneCompletion, CloneDestination, CloneStartOutcome, RemoteCloneRequest,
    consent_declined, unknown_clone_job,
};
use shared_types::remote_protocol::RemoteCloneJobId;

use crate::clone_operation::{CloneJobRegistry, CloneProgressPublisher};
use crate::operational_repository::record_repository_grant_for_grantee;
use crate::repository_scope::{RepositoryScope, repository_identity_from_directory};

const LOCAL_CLONE_JOB_ID_PREFIX: &str = "local-clone-";
const LOCAL_CLONE_JOB_ID_RANDOM_BYTES: usize = 16;
const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
const HEX_CHARS_PER_BYTE: usize = 2;
const HEX_HIGH_NIBBLE_BITS: u32 = 4;
const HEX_NIBBLE_MASK: u8 = 0x0f;
const LOCAL_CLONE_JOB_ID_RANDOM_FAILED: &str = "local clone job id generation failed";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalCloneConsent {
    Granted,
    Declined,
}

pub struct LocalCloneRegistry {
    jobs: Arc<CloneJobRegistry>,
    scope: Arc<RepositoryScope>,
}

impl LocalCloneRegistry {
    pub fn new(scope: Arc<RepositoryScope>) -> Self {
        Self { jobs: Arc::new(CloneJobRegistry::new()), scope }
    }

    pub fn start(
        &self,
        request: RemoteCloneRequest,
        publisher: Arc<dyn CloneProgressPublisher>,
        consent: LocalCloneConsent,
    ) -> Result<CloneStartOutcome> {
        self.start_inner(request, publisher, consent, None)
    }

    pub fn start_with_store(
        &self,
        request: RemoteCloneRequest,
        publisher: Arc<dyn CloneProgressPublisher>,
        consent: LocalCloneConsent,
        sql_store: Arc<store::SqlStore>,
        grantee: store::DurableGrantee,
    ) -> Result<CloneStartOutcome> {
        self.start_inner(request, publisher, consent, Some((sql_store, grantee)))
    }

    // see NGG-346 (G1)
    fn start_inner(
        &self,
        request: RemoteCloneRequest,
        publisher: Arc<dyn CloneProgressPublisher>,
        consent: LocalCloneConsent,
        persisted_grant: Option<(Arc<store::SqlStore>, store::DurableGrantee)>,
    ) -> Result<CloneStartOutcome> {
        if consent != LocalCloneConsent::Granted {
            return Err(consent_declined());
        }
        if destination_overlaps_granted_checkout(&self.scope, request.destination())? {
            return Err(invalid_destination());
        }
        if let Some((sql_store, _)) = persisted_grant.as_ref()
            && destination_overlaps_recorded_checkout(sql_store, request.destination())?
        {
            return Err(invalid_destination());
        }
        let job_id = next_local_clone_job_id()?;
        let scope = Arc::clone(&self.scope);
        self.jobs.start_with_run(job_id, request, publisher, move |process, progress| {
            let completion = process.run_with_parent_guard(progress, |destination, parent| {
                scope.guard_clone_destination(Path::new(destination.as_str()), parent)
            })?;
            if let (CloneCompletion::Succeeded { destination, .. }, Some((sql_store, grantee))) =
                (&completion, persisted_grant.as_ref())
            {
                grant_cloned_repository(&scope, sql_store, destination, *grantee)?;
            }
            Ok(completion)
        })
    }

    // see NGG-346
    pub fn cancel(&self, job_id: &RemoteCloneJobId) -> Result<CloneCancelOutcome> {
        let outcome = self.jobs.cancel(job_id)?;
        if outcome.accepted { Ok(outcome) } else { Err(unknown_clone_job()) }
    }

    pub fn active_job_count(&self) -> Result<usize> {
        self.jobs.active_job_count()
    }

    pub fn cancel_all_and_join(&self) -> Result<()> {
        self.jobs.cancel_all_and_join()
    }
}

// see NGG-346
fn next_local_clone_job_id() -> Result<RemoteCloneJobId> {
    let mut bytes = [0u8; LOCAL_CLONE_JOB_ID_RANDOM_BYTES];
    getrandom::fill(&mut bytes)
        .map_err(|_| Error::Validation { reason: LOCAL_CLONE_JOB_ID_RANDOM_FAILED.to_owned() })?;
    let mut suffix = String::with_capacity(bytes.len() * HEX_CHARS_PER_BYTE);
    for byte in bytes {
        suffix.push(HEX_DIGITS[(byte >> HEX_HIGH_NIBBLE_BITS) as usize] as char);
        suffix.push(HEX_DIGITS[(byte & HEX_NIBBLE_MASK) as usize] as char);
    }
    RemoteCloneJobId::try_from(format!("{LOCAL_CLONE_JOB_ID_PREFIX}{suffix}"))
}

// see NGG-346
fn canonicalize_destination(destination: &CloneDestination) -> Result<PathBuf> {
    let canonical_parent =
        Path::new(destination.parent()).canonicalize().map_err(|_| invalid_destination())?;
    Ok(canonical_parent.join(destination.final_segment()))
}

// see NGG-346
fn destination_overlaps_granted_checkout(
    scope: &RepositoryScope,
    destination: &CloneDestination,
) -> Result<bool> {
    let entries = scope.list()?;
    let canonical_destination = canonicalize_destination(destination)?;
    Ok(entries.iter().any(|(_, entry)| {
        canonical_destination.starts_with(&entry.canonical)
            || entry.canonical.starts_with(&canonical_destination)
    }))
}

fn destination_overlaps_recorded_checkout(
    sql_store: &store::SqlStore,
    destination: &CloneDestination,
) -> Result<bool> {
    let canonical_destination = canonicalize_destination(destination)?;
    for grantee in [store::DurableGrantee::Gui, store::DurableGrantee::Cli] {
        let load = store::load_authorized_repositories(sql_store, grantee)?;
        if let Some(recovery) = load.recoveries.into_iter().next() {
            return Err(recovery);
        }
        for grant in load.grants {
            let granted_path = Path::new(&grant.canonical_path);
            if !granted_path.is_absolute()
                || granted_path
                    .components()
                    .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
            {
                return Err(invalid_destination());
            }
            if canonical_destination.starts_with(granted_path)
                || granted_path.starts_with(&canonical_destination)
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn grant_cloned_repository(
    scope: &RepositoryScope,
    sql_store: &store::SqlStore,
    destination: &CloneDestination,
    grantee: store::DurableGrantee,
) -> Result<()> {
    let canonical =
        Path::new(destination.as_str()).canonicalize().map_err(|_| invalid_destination())?;
    canonical.to_str().ok_or_else(invalid_destination)?;
    let identity = repository_identity_from_directory(&canonical)?;
    record_repository_grant_for_grantee(sql_store, scope, identity, &canonical, grantee)
}

fn invalid_destination() -> Error {
    Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination }
}
