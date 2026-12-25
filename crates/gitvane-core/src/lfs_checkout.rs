use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use futures_util::{StreamExt, stream};
use git_engine::{
    CredentialRequest, CredentialSource, FailedObjects, GitCredential, LeftPointer, LfsObject,
    LfsObjectSource, LfsServer, RemoteIntent,
};
use providers::git_config_credentials::GitConfigCredentialSource;
use providers::lfs::checkout::{Authorization, LfsConnection, PlannedDownloads, SshAccess};
use providers::lfs::{DownloadAction, LfsProgress};
use shared_errors::{Error, LfsDownloadRefusal, MessageAudience, Result};
use shared_types::text_safety::sanitize;
use tokio::runtime::Runtime;
use tokio::sync::Semaphore;
use workspace_runtime::lfs_files::record_left_files;

use crate::lfs_download::{
    BATCH_CREDENTIAL_KINDS, MAX_CONCURRENT_LFS_DOWNLOADS, blocking_task_failed, cancelled,
    racing_cancel, run_blocking,
};
use crate::stack_submission_session::{StoreOpener, linked_repository_source};

const ALL_ROOM: u32 = MAX_CONCURRENT_LFS_DOWNLOADS as u32;
const ROOM_PER_OBJECT: u32 = 1;
const LARGE_OBJECT_BYTES: u64 = 64 * 1024 * 1024;
const OBJECTS_PER_REQUEST: usize = 100;
const MAX_NAMED_FILES: usize = 20;
const HTTPS: &str = "https";
const CHECKOUT_DOWNLOADS: &str = "lfs-checkout";

pub struct LfsReports {
    pub started: Box<dyn Fn(Arc<LfsTransfer>) + Send + Sync>,
    pub left: Box<dyn Fn(&Path, Vec<LeftPointer>) + Send + Sync>,
}

impl LfsReports {
    pub fn for_remote_apps() -> Self {
        Self {
            started: Box::new(|transfer| {
                tracing::info!(objects = transfer.objects, "Git LFS files are downloading");
            }),
            left: Box::new(|repository, files| {
                let lines = left_pointer_lines(&files);
                tracing::warn!(files = ?lines, "Git LFS files stayed pointers");
                if let Err(error) = record_left_files(repository, lines) {
                    tracing::warn!(%error, "the Git LFS files were not kept for the app");
                }
            }),
        }
    }
}

pub struct LfsTransfer {
    pub repository: PathBuf,
    pub objects: usize,
    pub bytes: u64,
    received: Arc<AtomicU64>,
    cancelled: AtomicBool,
    finished: AtomicBool,
}

impl LfsTransfer {
    fn new(repository: &str, objects: &[LfsObject]) -> Self {
        Self {
            repository: repository.into(),
            objects: objects.len(),
            bytes: objects.iter().map(LfsObject::size).fold(0, u64::saturating_add),
            received: Arc::default(),
            cancelled: AtomicBool::new(false),
            finished: AtomicBool::new(false),
        }
    }

    pub fn received(&self) -> &Arc<AtomicU64> {
        &self.received
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn outcome(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(cancelled(CHECKOUT_DOWNLOADS));
        }
        Ok(())
    }

    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }
}

struct Finish<'a>(&'a LfsTransfer);

impl Drop for Finish<'_> {
    fn drop(&mut self) {
        self.0.finished.store(true, Ordering::Release);
    }
}

type KnownAuthorization = (Weak<LfsServer>, Arc<Authorization>);

struct CheckoutObjects {
    open_store: Arc<StoreOpener>,
    interactive: bool,
    reports: LfsReports,
    known: Mutex<Option<KnownAuthorization>>,
}

pub fn install_lfs_checkout(
    open_store: StoreOpener,
    interactive: bool,
    reports: LfsReports,
) -> Result<()> {
    git_engine::configure_lfs_objects(Arc::new(CheckoutObjects {
        open_store: Arc::new(open_store),
        interactive,
        reports,
        known: Mutex::default(),
    }))
}

pub fn left_pointer_lines(files: &[LeftPointer]) -> Vec<String> {
    let mut lines: Vec<_> = files
        .iter()
        .take(MAX_NAMED_FILES)
        .map(|file| {
            let reason = file.reason.user_message(MessageAudience::Local);
            format!("{}: {}", sanitize(&file.path.to_string_lossy()), sanitize(&reason))
        })
        .collect();
    if files.len() > MAX_NAMED_FILES {
        lines.push(format!("and {} more", files.len() - MAX_NAMED_FILES));
    }
    lines
}

impl CheckoutObjects {
    fn known(&self) -> MutexGuard<'_, Option<KnownAuthorization>> {
        match self.known.lock() {
            Ok(known) => known,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn known_for(&self, server: &Arc<LfsServer>) -> Option<Arc<Authorization>> {
        self.known().as_ref().and_then(|(known, authorization)| {
            known
                .upgrade()
                .is_some_and(|known| Arc::ptr_eq(&known, server))
                .then(|| Arc::clone(authorization))
        })
    }
}

impl LfsObjectSource for CheckoutObjects {
    fn fetch(
        &self,
        server: &Arc<LfsServer>,
        objects: &[LfsObject],
        stopped: &AtomicBool,
    ) -> Result<FailedObjects> {
        let transfer = Arc::new(LfsTransfer::new(server.repo_path(), objects));
        let _finish = Finish(&transfer);
        (self.reports.started)(Arc::clone(&transfer));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| Error::Ipc { detail: error.to_string() })?;
        let stop = Stop { stopped, transfer: &transfer };
        let mut session = Session::open(self, server, &runtime, stop)?;
        let failed = session.fetch_all(objects)?;
        *self.known() = Some((Arc::downgrade(server), session.authorization));
        Ok(failed)
    }

    fn left_as_pointers(&self, repo_path: &Path, files: Vec<LeftPointer>) {
        (self.reports.left)(repo_path, files);
    }
}

#[derive(Clone, Copy)]
struct Stop<'a> {
    stopped: &'a AtomicBool,
    transfer: &'a LfsTransfer,
}

impl LfsProgress for Stop<'_> {
    fn received(&self, _bytes: u64) {}

    fn cancelled(&self) -> bool {
        self.stopped.load(Ordering::Relaxed) || self.transfer.cancelled.load(Ordering::Relaxed)
    }
}

struct ObjectProgress<'a> {
    stop: Stop<'a>,
    counted: AtomicU64,
}

impl ObjectProgress<'_> {
    fn forget(&self) {
        let counted = self.counted.swap(0, Ordering::Relaxed);
        self.stop.transfer.received.fetch_sub(counted, Ordering::Relaxed);
    }
}

impl LfsProgress for ObjectProgress<'_> {
    fn received(&self, bytes: u64) {
        let known = self.counted.swap(bytes, Ordering::Relaxed);
        self.stop.transfer.received.fetch_add(bytes.saturating_sub(known), Ordering::Relaxed);
    }

    fn cancelled(&self) -> bool {
        self.stop.cancelled()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Ssh,
    RenewedSsh,
    Stored,
    Asked,
}

struct Session<'a> {
    server: &'a Arc<LfsServer>,
    connection: LfsConnection,
    runtime: &'a Runtime,
    stop: Stop<'a>,
    credentials: Arc<dyn CredentialSource>,
    authorization: Arc<Authorization>,
    stage: Stage,
    ssh_failure: Option<Error>,
}

impl<'a> Session<'a> {
    fn open(
        objects: &CheckoutObjects,
        server: &'a Arc<LfsServer>,
        runtime: &'a Runtime,
        stop: Stop<'a>,
    ) -> Result<Self> {
        let repo_path = server.repo_path();
        let (metadata, _) = git_engine::repository_metadata_with_common_pin(repo_path)?;
        let open_store = Arc::clone(&objects.open_store);
        let helper =
            GitConfigCredentialSource::with_interaction(repo_path.into(), objects.interactive);
        let mut session = Self {
            server,
            connection: LfsConnection::new(Arc::clone(server)),
            runtime,
            stop,
            credentials: linked_repository_source(
                Box::new(move || open_store()),
                metadata.common().to_path_buf(),
                Arc::new(helper),
            ),
            authorization: Arc::new(Authorization::Anonymous),
            stage: Stage::Stored,
            ssh_failure: None,
        };
        match objects.known_for(server) {
            Some(known) => {
                if matches!(*known, Authorization::Ssh(_)) {
                    session.stage = Stage::Ssh;
                }
                session.authorization = known;
            }
            None if server.uses_ssh() => session.sign_in_over_ssh(Stage::Ssh)?,
            None => session.use_stored_credential(),
        }
        Ok(session)
    }

    fn sign_in_over_ssh(&mut self, stage: Stage) -> Result<()> {
        let answered = self
            .server
            .ssh_access(self.credentials.as_ref(), self.stop.stopped)
            .and_then(|answer| SshAccess::parse(&answer));
        match answered {
            Ok(access) => {
                self.authorization = Arc::new(Authorization::Ssh(access));
                self.stage = stage;
                Ok(())
            }
            Err(error) if self.server.address().is_none() || self.stop.cancelled() => Err(error),
            Err(error) => {
                tracing::debug!(%error, "the SSH server gave no Git LFS access");
                self.ssh_failure = Some(error);
                self.use_stored_credential();
                Ok(())
            }
        }
    }

    fn use_stored_credential(&mut self) {
        let stored = match self.embedded_credential() {
            Some(embedded) => Some(embedded),
            None => self
                .credential_request()
                .map(|request| self.credentials.stored_credential(&request))
                .and_then(usable),
        };
        self.authorization = Arc::new(match stored {
            Some(credential) => Authorization::Account(credential),
            None => Authorization::Anonymous,
        });
        self.stage = Stage::Stored;
    }

    fn embedded_credential(&self) -> Option<GitCredential> {
        let address = self.server.address()?;
        let secret = address.password()?.clone();
        let username = address.username()?.to_owned();
        Some(GitCredential::UserPassPlaintext { username, secret })
    }

    fn credential_request(&self) -> Option<CredentialRequest> {
        let address = self.server.address().filter(|address| address.url().scheme() == HTTPS)?;
        let request = CredentialRequest::for_remote_url(
            address.url().as_str(),
            address.username(),
            BATCH_CREDENTIAL_KINDS,
            RemoteIntent::Fetch,
        );
        match request {
            Ok(request) => Some(request),
            Err(error) => {
                tracing::debug!(%error, "no credential can be stored for the Git LFS server");
                None
            }
        }
    }

    fn after_refusal(&mut self) -> Result<bool> {
        match self.stage {
            Stage::Ssh => self.sign_in_over_ssh(Stage::RenewedSsh)?,
            Stage::RenewedSsh if self.server.address().is_some() => self.use_stored_credential(),
            Stage::Stored if self.server.may_ask() => {
                self.credentials.rejected();
                let asked = self
                    .credential_request()
                    .map(|request| self.credentials.credential(&request))
                    .and_then(usable);
                let Some(credential) = asked else { return Ok(false) };
                self.authorization = Arc::new(Authorization::Account(credential));
                self.stage = Stage::Asked;
            }
            Stage::RenewedSsh => return Ok(false),
            Stage::Stored | Stage::Asked => {
                self.credentials.rejected();
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn block_on<T>(&self, work: impl Future<Output = Result<T>>) -> Result<T> {
        self.runtime.block_on(racing_cancel(&self.stop, CHECKOUT_DOWNLOADS, work))
    }

    fn plan(&mut self, objects: &[LfsObject]) -> Result<PlannedDownloads> {
        if matches!(&*self.authorization, Authorization::Ssh(access) if access.is_expired()) {
            self.sign_in_over_ssh(Stage::Ssh)?;
        }
        loop {
            let planned = self.block_on(self.connection.plan(&self.authorization, objects));
            match planned {
                Err(refused) if is_sign_in_refusal(&refused) => {
                    if !self.after_refusal()? {
                        return Err(match self.ssh_failure.take() {
                            Some(ssh_failure) => ssh_failure,
                            None => refused,
                        });
                    }
                }
                Err(error) => return Err(error),
                Ok(planned) => {
                    if matches!(*self.authorization, Authorization::Account(_)) {
                        self.credentials.authenticated();
                    }
                    return Ok(planned);
                }
            }
        }
    }

    fn fetch_all(&mut self, objects: &[LfsObject]) -> Result<FailedObjects> {
        let mut failed = Vec::new();
        for objects in objects.chunks(OBJECTS_PER_REQUEST) {
            let passing = match self.plan(objects) {
                Err(error) if may_pass(&error) => objects.to_vec(),
                planned => {
                    let (passing, lasting): (Vec<_>, Vec<_>) = self
                        .download(planned?)?
                        .into_iter()
                        .partition(|(_, error)| may_pass(error));
                    failed.extend(lasting);
                    passing.into_iter().map(|(object, _)| object).collect()
                }
            };
            if passing.is_empty() {
                continue;
            }
            let planned = self.plan(&passing)?;
            for (object, error) in self.download(planned)? {
                if !concerns_one_object(&error) {
                    return Err(error);
                }
                failed.push((object, error));
            }
        }
        Ok(failed)
    }

    fn download(&self, planned: PlannedDownloads) -> Result<FailedObjects> {
        let room = Semaphore::new(MAX_CONCURRENT_LFS_DOWNLOADS);
        let room = &room;
        self.block_on(async {
            let mut running = stream::iter(planned)
                .map(|(object, action)| async move {
                    let stored = match action {
                        Ok(action) => self.fetch_and_store(&action, &object, room).await,
                        Err(error) => Err(error),
                    };
                    (object, stored)
                })
                .buffer_unordered(MAX_CONCURRENT_LFS_DOWNLOADS);
            let mut failed = Vec::new();
            while let Some((object, stored)) = running.next().await {
                match stored {
                    Ok(()) => {}
                    Err(error) if concerns_one_object(&error) || may_pass(&error) => {
                        failed.push((object, error));
                    }
                    Err(error) => return Err(error),
                }
            }
            Ok(failed)
        })
    }

    async fn fetch_and_store(
        &self,
        action: &DownloadAction,
        object: &LfsObject,
        room: &Semaphore,
    ) -> Result<()> {
        let share = if object.size() > LARGE_OBJECT_BYTES { ALL_ROOM } else { ROOM_PER_OBJECT };
        let _room = room.acquire_many(share).await.map_err(|_| blocking_task_failed())?;
        let progress = ObjectProgress { stop: self.stop, counted: AtomicU64::new(0) };
        let downloaded = self.connection.download(action, object, &progress).await;
        if downloaded.is_err() {
            progress.forget();
        }
        let bytes = downloaded?;
        let (repo_path, object) = (self.server.repo_path().to_owned(), object.clone());
        run_blocking(move || git_engine::store_lfs_object(&repo_path, &object, &bytes)).await
    }
}

fn usable(answered: Result<GitCredential>) -> Option<GitCredential> {
    match answered {
        Ok(credential @ GitCredential::UserPassPlaintext { .. }) => Some(credential),
        Ok(_) => None,
        Err(error) => {
            tracing::debug!(%error, "no credential for the Git LFS server");
            None
        }
    }
}

fn is_sign_in_refusal(error: &Error) -> bool {
    matches!(error, Error::LfsDownload { reason: LfsDownloadRefusal::SignInRefused, .. })
}

fn concerns_one_object(error: &Error) -> bool {
    matches!(
        error,
        Error::LfsDownload {
            reason: LfsDownloadRefusal::NotOnServer
                | LfsDownloadRefusal::StorageRefused
                | LfsDownloadRefusal::StorageAddressRefused
                | LfsDownloadRefusal::StorageHeadersRefused
                | LfsDownloadRefusal::ContentMismatch
                | LfsDownloadRefusal::AnswerInvalid,
            ..
        }
    )
}

fn may_pass(error: &Error) -> bool {
    matches!(
        error,
        Error::LfsDownload {
            reason: LfsDownloadRefusal::TimedOut
                | LfsDownloadRefusal::Unreachable
                | LfsDownloadRefusal::StorageRefused,
            ..
        }
    )
}
