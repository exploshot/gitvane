use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use engine_lore_wire::LoreServer;
use shared_errors::{Error, LoreRefusal, RemoteCloneRefusal, Result};
use shared_types::remote_clone::{
    CloneCancelOutcome, CloneCompletion, CloneDestination, CloneStartOutcome, CloneTransport,
    RemoteCloneRequest, consent_declined,
};
use shared_types::remote_protocol::RemoteCloneJobId;

use crate::clone_operation::{CloneJobRegistry, CloneProgressPublisher};
use crate::lore_sync;
use crate::operational_repository::record_repository_grant_for_grantee;
use crate::repository_scope::{RepositoryScope, repository_identity_from_directory};

const LOCAL_CLONE_JOB_ID_PREFIX: &str = "local-clone-";
const LOCAL_CLONE_JOB_ID_RANDOM_BYTES: usize = 16;
const LOCAL_CLONE_JOB_ID_RANDOM_FAILED: &str = "local clone job id generation failed";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalCloneConsent {
    Granted,
    Declined,
}

pub struct LocalCloneRegistry {
    jobs: Arc<CloneJobRegistry>,
    scope: Arc<RepositoryScope>,
    credentials: Arc<dyn engine_git::RepositoryCredentials>,
    missing_folders: MissingFolders,
    made_folders: MadeFolders,
    lore_server: Option<LoreServer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MissingFolders {
    Refuse,
    Create,
}

type MadeFolders = Arc<Mutex<HashMap<PathBuf, usize>>>;

struct CreatedFolders {
    made: MadeFolders,
    claimed: Vec<PathBuf>,
}

impl CreatedFolders {
    fn none(made: &MadeFolders) -> Self {
        Self { made: Arc::clone(made), claimed: Vec::new() }
    }

    fn create(folder: &str, made: &MadeFolders) -> Result<Self> {
        let path = Path::new(folder);
        if path.components().any(|part| part == Component::ParentDir) {
            return Err(invalid_destination());
        }
        let refused = || Error::CloneFolderMissing { folder: folder.to_owned() };
        let mut created = Self::none(made);
        let mut folders = made.lock().map_err(|_| refused())?;
        let mut wanted = Vec::new();
        for ancestor in path.ancestors() {
            if !folders.contains_key(ancestor) && ancestor.try_exists().map_err(|_| refused())? {
                break;
            }
            wanted.push(ancestor);
        }
        for folder in wanted.into_iter().rev() {
            match fs::create_dir(folder) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    if !folders.contains_key(folder) {
                        continue;
                    }
                }
                Err(_) => return Err(refused()),
            }
            *folders.entry(folder.to_path_buf()).or_insert(0) += 1;
            created.claimed.push(folder.to_path_buf());
        }
        drop(folders);
        Ok(created)
    }

    fn keep(&mut self) {
        let claimed = std::mem::take(&mut self.claimed);
        match self.made.lock() {
            Ok(mut folders) => {
                for folder in claimed {
                    folders.remove(&folder);
                }
            }
            Err(error) => eprintln!("clone folder claims stay: {error}"),
        }
    }
}

impl Drop for CreatedFolders {
    fn drop(&mut self) {
        let mut folders = match self.made.lock() {
            Ok(folders) => folders,
            Err(error) => {
                eprintln!("clone folders stay: {error}");
                return;
            }
        };
        for folder in self.claimed.iter().rev() {
            let Some(claims) = folders.get_mut(folder) else {
                continue;
            };
            *claims -= 1;
            if *claims > 0 {
                continue;
            }
            folders.remove(folder);
            if let Err(error) = fs::remove_dir(folder) {
                eprintln!("clone folder {} stays: {error}", folder.display());
            }
        }
    }
}

pub fn clone_folder_is_missing(folder: &str) -> bool {
    let path = Path::new(folder);
    path.is_absolute() && matches!(path.try_exists(), Ok(false))
}

impl LocalCloneRegistry {
    pub fn new(
        scope: Arc<RepositoryScope>,
        credentials: Arc<dyn engine_git::RepositoryCredentials>,
    ) -> Self {
        Self {
            jobs: Arc::new(CloneJobRegistry::new(Arc::clone(&credentials))),
            scope,
            credentials,
            missing_folders: MissingFolders::Refuse,
            made_folders: MadeFolders::default(),
            lore_server: None,
        }
    }

    pub fn creating_missing_folders(self) -> Self {
        Self { missing_folders: MissingFolders::Create, ..self }
    }

    pub fn with_credentials(
        &self,
        credentials: Arc<dyn engine_git::RepositoryCredentials>,
    ) -> Self {
        Self {
            jobs: Arc::clone(&self.jobs),
            scope: Arc::clone(&self.scope),
            credentials,
            missing_folders: self.missing_folders,
            made_folders: Arc::clone(&self.made_folders),
            lore_server: self.lore_server.clone(),
        }
    }

    pub fn with_lore_server(&self, server: LoreServer) -> Self {
        let kept = self.with_credentials(Arc::clone(&self.credentials));
        Self { lore_server: Some(server), ..kept }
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
        let mut created = match self.missing_folders {
            MissingFolders::Create => {
                CreatedFolders::create(request.destination().parent(), &self.made_folders)?
            }
            MissingFolders::Refuse => CreatedFolders::none(&self.made_folders),
        };
        if destination_overlaps_granted_checkout(&self.scope, request.destination())? {
            return Err(invalid_destination());
        }
        if let Some((sql_store, _)) = persisted_grant.as_ref()
            && destination_overlaps_recorded_checkout(sql_store, request.destination())?
        {
            return Err(invalid_destination());
        }
        let job_id = next_local_clone_job_id()?;
        if request.url().transport() == CloneTransport::Lore {
            return self.start_lore(job_id, request, publisher, persisted_grant, created);
        }
        let scope = Arc::clone(&self.scope);
        let credentials = Arc::clone(&self.credentials);
        self.jobs.start_with_credentials(
            job_id,
            request,
            credentials,
            publisher,
            move |process, progress| {
                let completion =
                    process.run_with_parent_guard(progress, |destination, parent| {
                        scope.guard_clone_destination(Path::new(destination.as_str()), parent)
                    })?;
                if let (
                    CloneCompletion::Succeeded { destination, .. },
                    Some((sql_store, grantee)),
                ) = (&completion, persisted_grant.as_ref())
                {
                    grant_cloned_repository(&scope, sql_store, destination, *grantee)?;
                }
                if matches!(completion, CloneCompletion::Succeeded { .. }) {
                    created.keep();
                }
                Ok(completion)
            },
        )
    }

    fn start_lore(
        &self,
        job_id: RemoteCloneJobId,
        request: RemoteCloneRequest,
        publisher: Arc<dyn CloneProgressPublisher>,
        persisted_grant: Option<(Arc<store::SqlStore>, store::DurableGrantee)>,
        mut created: CreatedFolders,
    ) -> Result<CloneStartOutcome> {
        let server = self.lore_server.clone().ok_or_else(|| {
            engine_lore_wire::refused(LoreRefusal::NoServer, request.url().as_str())
        })?;
        let data_dir = crate::app_data::app_data_dir()?;
        let (asked, scope) = (request.clone(), Arc::clone(&self.scope));
        self.jobs.start_with_run(job_id, request, publisher, move |process, progress| {
            let handle = process.cancel_handle();
            let is_stopped = || handle.is_cancelled();
            let cloned =
                lore_sync::clone(&asked, server, &scope, &data_dir, &is_stopped, progress)?;
            if let CloneCompletion::Succeeded { destination, .. } = &cloned {
                created.keep();
                if let Some((sql_store, grantee)) = &persisted_grant {
                    grant_cloned_repository(&scope, sql_store, destination, *grantee)?;
                }
            }
            Ok(cloned)
        })
    }

    pub fn cancel(&self, job_id: &RemoteCloneJobId) -> Result<CloneCancelOutcome> {
        self.jobs.cancel(job_id)
    }

    pub fn active_job_count(&self) -> Result<usize> {
        self.jobs.active_job_count()
    }

    pub fn cancel_all_and_join(&self) -> Result<()> {
        self.jobs.cancel_all_and_join()
    }
}

fn next_local_clone_job_id() -> Result<RemoteCloneJobId> {
    let suffix = crate::random_hex::random_hex::<LOCAL_CLONE_JOB_ID_RANDOM_BYTES>()
        .map_err(|_| Error::Validation { reason: LOCAL_CLONE_JOB_ID_RANDOM_FAILED.to_owned() })?;
    RemoteCloneJobId::try_from(format!("{LOCAL_CLONE_JOB_ID_PREFIX}{suffix}"))
}

pub fn canonicalize_clone_destination(destination: &CloneDestination) -> Result<PathBuf> {
    let folder = destination.parent();
    let canonical_parent =
        Path::new(folder).canonicalize().map_err(|error| match error.kind() {
            ErrorKind::NotFound => Error::CloneFolderMissing { folder: folder.to_owned() },
            _ => invalid_destination(),
        })?;
    Ok(canonical_parent.join(destination.final_segment()))
}

fn destination_overlaps_granted_checkout(
    scope: &RepositoryScope,
    destination: &CloneDestination,
) -> Result<bool> {
    let entries = scope.list()?;
    let canonical_destination = canonicalize_clone_destination(destination)?;
    Ok(entries.iter().any(|(_, entry)| {
        canonical_destination.starts_with(&entry.canonical)
            || entry.canonical.starts_with(&canonical_destination)
    }))
}

fn destination_overlaps_recorded_checkout(
    sql_store: &store::SqlStore,
    destination: &CloneDestination,
) -> Result<bool> {
    let canonical_destination = canonicalize_clone_destination(destination)?;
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
