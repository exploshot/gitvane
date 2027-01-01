use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::Duration;

use futures_util::{StreamExt, stream};
use git_engine::{
    CredentialRequest, CredentialSource, FailedObjects, GitCredential, LeftPointer, LfsFile,
    LfsLock, LfsObject, LfsObjectSource, LfsPermission, LfsServer, TransferAgent,
};
use providers::git_config_credentials::{CredentialOperationGuard, GitConfigCredentialSource};
use providers::lfs::agent::{AgentProcess, is_program_failure};
use providers::lfs::checkout::{
    Authorization, LfsConnection, PlannedDownload, PlannedDownloads, SshAccess,
};
use providers::lfs::{BatchResponseAction, DownloadAction, LfsProgress};
use shared_errors::{Error, LfsDownloadRefusal, MessageAudience, Result};
use shared_types::LeftLfsFile;
use shared_types::text_safety::sanitize;
use tokio::runtime::Runtime;
use tokio::sync::Semaphore;
use workspace_runtime::lfs_files::record_left_files;

use crate::lfs_download::{
    BATCH_CREDENTIAL_KINDS, MAX_CONCURRENT_LFS_DOWNLOADS, cancelled, racing_cancel, room_for,
    run_blocking,
};
use crate::stack_submission_session::{StoreOpener, linked_repository_source};

const OBJECTS_PER_REQUEST: usize = 100;
const MAX_NAMED_FILES: usize = 20;
const CHECKOUT_DOWNLOADS: &str = "lfs-checkout";
const CANCEL_POLL: Duration = Duration::from_millis(20);
const OUTCOME_POISONED: &str = "the Git LFS download outcome is unavailable";

type AgentDownloads = Vec<(LfsObject, Option<BatchResponseAction>)>;
type Started = Box<dyn Fn(Arc<LfsTransfer>) + Send + Sync>;
type Left = Box<dyn Fn(&Path, Vec<LeftPointer>) + Send + Sync>;
type Ask = fn(&dyn CredentialSource, &CredentialRequest) -> Result<GitCredential>;

pub struct LfsReports {
    pub started: Started,
    pub left: Left,
}

struct UndownloadedObjects;

impl LfsObjectSource for UndownloadedObjects {
    fn fetch(
        &self,
        _server: &Arc<LfsServer>,
        _objects: &[LfsObject],
        _stopped: &AtomicBool,
    ) -> Result<FailedObjects> {
        Err(Error::LfsDownload { host: None, reason: LfsDownloadRefusal::RemoteWorkspace })
    }

    fn upload(
        &self,
        server: &Arc<LfsServer>,
        objects: &[LfsObject],
        stopped: &AtomicBool,
    ) -> Result<FailedObjects> {
        let access = Access { interactive: false, link: None, known: None };
        crate::lfs_push::upload(access, server, objects, stopped, &|_| {})
    }

    fn missing(
        &self,
        server: &Arc<LfsServer>,
        objects: &[LfsObject],
        stopped: &AtomicBool,
    ) -> Result<Vec<LfsObject>> {
        let access = Access { interactive: false, link: None, known: None };
        crate::lfs_push::missing(access, server, objects, stopped)
    }

    fn foreign_locks(
        &self,
        server: &Arc<LfsServer>,
        ref_name: &str,
        stopped: &AtomicBool,
    ) -> Result<Option<Vec<LfsLock>>> {
        let access = Access { interactive: false, link: None, known: None };
        crate::lfs_push::foreign_locks(access, server, ref_name, stopped)
    }

    fn left_as_pointers(&self, repo_path: &Path, files: Vec<LeftPointer>) {
        tracing::warn!(files = ?left_pointer_lines(&files), "Git LFS files stayed pointers");
        let named = files
            .into_iter()
            .map(|LeftPointer { file, reason }| LeftLfsFile {
                path: file.path.to_string_lossy().into_owned(),
                oid: file.object.oid().to_owned(),
                size: file.object.size(),
                blob_oid: file.blob_oid,
                reason: (!is_left_to_the_app(&reason))
                    .then(|| reason.user_message(MessageAudience::Remote)),
            })
            .collect();
        if let Err(error) = record_left_files(repo_path, named) {
            tracing::warn!(%error, "the Git LFS files were not kept for the app");
        }
    }
}

pub fn leave_lfs_files_to_the_app() -> Result<()> {
    git_engine::configure_lfs_objects(Arc::new(UndownloadedObjects))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LfsQuestion {
    pub permission: LfsPermission,
    pub files: Vec<LfsFile>,
}

pub fn split_questions(files: Vec<LeftPointer>) -> (Vec<LfsQuestion>, Vec<LeftPointer>) {
    let mut questions: BTreeMap<LfsPermission, Vec<LfsFile>> = BTreeMap::new();
    let mut others = Vec::new();
    for left in files {
        match LfsPermission::asked_by(&left.reason) {
            Some(permission) => questions.entry(permission).or_default().push(left.file),
            None => others.push(left),
        }
    }
    let questions =
        questions.into_iter().map(|(permission, files)| LfsQuestion { permission, files });
    (questions.collect(), others)
}

pub struct LfsTransfer {
    pub repository: PathBuf,
    pub objects: usize,
    pub bytes: u64,
    received: Arc<AtomicU64>,
    pub sends: bool,
    cancelled: AtomicBool,
    failure: Mutex<Option<Error>>,
    finished: AtomicBool,
}

impl LfsTransfer {
    pub(crate) fn new(repository: &str, objects: &[LfsObject], sends: bool) -> Self {
        Self {
            sends,
            repository: repository.into(),
            objects: objects.len(),
            bytes: objects.iter().map(LfsObject::size).fold(0, u64::saturating_add),
            received: Arc::default(),
            cancelled: AtomicBool::new(false),
            failure: Mutex::default(),
            finished: AtomicBool::new(false),
        }
    }

    pub fn received(&self) -> &Arc<AtomicU64> {
        &self.received
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn outcome(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(cancelled(CHECKOUT_DOWNLOADS));
        }
        let failure =
            self.failure.lock().map_err(|_| Error::Ipc { detail: OUTCOME_POISONED.to_owned() })?;
        failure.clone().map_or(Ok(()), Err)
    }

    pub(crate) fn settle(&self, fetched: &Result<FailedObjects>) -> Result<()> {
        let failure = match fetched {
            Ok(failed) => failed.first().map(|(_, error)| error.clone()),
            Err(error) => Some(error.clone()),
        };
        *self.failure.lock().map_err(|_| Error::Ipc { detail: OUTCOME_POISONED.to_owned() })? =
            failure;
        Ok(())
    }

    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }
}

pub(crate) struct Finish<'a>(pub(crate) &'a LfsTransfer);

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
    named_lines(files.iter().map(|LeftPointer { file, reason }| {
        (file.path.to_string_lossy().into_owned(), reason.user_message(MessageAudience::Local))
    }))
}

pub(crate) fn named_lines(files: impl IntoIterator<Item = (String, String)>) -> Vec<String> {
    let mut files = files.into_iter();
    let mut lines: Vec<_> = files
        .by_ref()
        .take(MAX_NAMED_FILES)
        .map(|(path, reason)| format!("{}: {}", sanitize(&path), sanitize(&reason)))
        .collect();
    let others = files.count();
    if others > 0 {
        lines.push(texts::copy::common_and_more(others));
    }
    lines
}

impl CheckoutObjects {
    fn push_access(&self) -> Access<'_> {
        Access { interactive: self.interactive, link: Some(&self.open_store), known: None }
    }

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

    fn fetch_from(
        &self,
        server: &Arc<LfsServer>,
        objects: &[LfsObject],
        stop: Stop<'_>,
    ) -> Result<FailedObjects> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| Error::Ipc { detail: error.to_string() })?;
        if let Some(agent) = server.standalone_agent() {
            let waiting = objects.iter().map(|object| (object.clone(), None)).collect();
            let run = run_agent(server, agent, waiting, stop);
            return runtime.block_on(racing_cancel(&stop, CHECKOUT_DOWNLOADS, run));
        }
        let access = Access {
            interactive: self.interactive,
            link: Some(&self.open_store),
            known: self.known_for(server),
        };
        let (failed, authorization) =
            signed_in(access, server, &runtime, stop, |session| session.fetch_all(objects))?;
        *self.known() = Some((Arc::downgrade(server), authorization));
        Ok(failed)
    }
}

pub(crate) struct Access<'a> {
    pub(crate) interactive: bool,
    pub(crate) link: Option<&'a Arc<StoreOpener>>,
    pub(crate) known: Option<Arc<Authorization>>,
}

pub(crate) fn signed_in<T>(
    access: Access<'_>,
    server: &Arc<LfsServer>,
    runtime: &Runtime,
    stop: Stop<'_>,
    work: impl FnOnce(&mut Session<'_>) -> Result<T>,
) -> Result<(T, Arc<Authorization>)> {
    let helper =
        GitConfigCredentialSource::with_interaction(server.repo_path().into(), access.interactive);
    let guard = helper.operation_guard();
    let helper: Arc<dyn CredentialSource> = Arc::new(helper);
    let credentials = match access.link {
        Some(open_store) => {
            let (metadata, _) =
                git_engine::repository_metadata_with_common_pin(server.repo_path())?;
            let open_store = Arc::clone(open_store);
            linked_repository_source(
                Box::new(move || open_store()),
                metadata.common().to_path_buf(),
                helper,
            )
        }
        None => helper,
    };
    thread::scope(|scope| {
        let (running, ended) = mpsc::channel::<()>();
        scope.spawn(move || release_when_cancelled(guard, stop, &ended));
        let _running = running;
        let mut session = Session::open(server, credentials, access.known, runtime, stop)?;
        let done = work(&mut session)?;
        Ok((done, session.authorization))
    })
}

fn release_when_cancelled(
    guard: CredentialOperationGuard,
    stop: Stop<'_>,
    ended: &mpsc::Receiver<()>,
) {
    let _guard = guard;
    while matches!(ended.recv_timeout(CANCEL_POLL), Err(RecvTimeoutError::Timeout)) {
        if stop.cancelled() {
            return;
        }
    }
}

impl LfsObjectSource for CheckoutObjects {
    fn fetch(
        &self,
        server: &Arc<LfsServer>,
        objects: &[LfsObject],
        stopped: &AtomicBool,
    ) -> Result<FailedObjects> {
        let transfer = Arc::new(LfsTransfer::new(server.repo_path(), objects, false));
        let _finish = Finish(&transfer);
        (self.reports.started)(Arc::clone(&transfer));
        let fetched = self.fetch_from(server, objects, Stop { stopped, transfer: &transfer });
        transfer.settle(&fetched)?;
        fetched
    }

    fn upload(
        &self,
        server: &Arc<LfsServer>,
        objects: &[LfsObject],
        stopped: &AtomicBool,
    ) -> Result<FailedObjects> {
        let access = self.push_access();
        crate::lfs_push::upload(access, server, objects, stopped, &self.reports.started)
    }

    fn missing(
        &self,
        server: &Arc<LfsServer>,
        objects: &[LfsObject],
        stopped: &AtomicBool,
    ) -> Result<Vec<LfsObject>> {
        crate::lfs_push::missing(self.push_access(), server, objects, stopped)
    }

    fn foreign_locks(
        &self,
        server: &Arc<LfsServer>,
        ref_name: &str,
        stopped: &AtomicBool,
    ) -> Result<Option<Vec<LfsLock>>> {
        crate::lfs_push::foreign_locks(self.push_access(), server, ref_name, stopped)
    }

    fn left_as_pointers(&self, repo_path: &Path, files: Vec<LeftPointer>) {
        (self.reports.left)(repo_path, files);
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Stop<'a> {
    pub(crate) stopped: &'a AtomicBool,
    pub(crate) transfer: &'a LfsTransfer,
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

pub(crate) struct Session<'a> {
    server: &'a Arc<LfsServer>,
    pub(crate) connection: LfsConnection,
    runtime: &'a Runtime,
    stop: Stop<'a>,
    credentials: Arc<dyn CredentialSource>,
    authorization: Arc<Authorization>,
    stage: Stage,
    sign_in_failure: Option<Error>,
}

impl<'a> Session<'a> {
    fn open(
        server: &'a Arc<LfsServer>,
        credentials: Arc<dyn CredentialSource>,
        known: Option<Arc<Authorization>>,
        runtime: &'a Runtime,
        stop: Stop<'a>,
    ) -> Result<Self> {
        let mut session = Self {
            server,
            connection: LfsConnection::new(Arc::clone(server)),
            runtime,
            stop,
            credentials,
            authorization: Arc::new(Authorization::Anonymous),
            stage: Stage::Stored,
            sign_in_failure: None,
        };
        match known {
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
            .ssh_access(self.credentials.as_ref(), &|| self.stop.cancelled())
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
                self.sign_in_failure = Some(error);
                self.use_stored_credential();
                Ok(())
            }
        }
    }

    fn use_stored_credential(&mut self) {
        let stored = match self.embedded_credential() {
            Some(embedded) => Some(embedded),
            None => self.ask(|source, request| source.stored_credential(request)),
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

    fn credential_request(&self) -> Result<Option<CredentialRequest>> {
        self.server
            .address()
            .filter(|_| self.server.may_sign_in())
            .map(|address| {
                CredentialRequest::for_lfs_server(
                    address.url().as_str(),
                    address.username(),
                    BATCH_CREDENTIAL_KINDS,
                )
            })
            .transpose()
    }

    fn ask(&mut self, ask: Ask) -> Option<GitCredential> {
        let answered = self.credential_request().and_then(|request| {
            request.map(|request| ask(self.credentials.as_ref(), &request)).transpose()
        });
        match answered {
            Ok(Some(credential @ GitCredential::UserPassPlaintext { .. })) => Some(credential),
            Ok(_) | Err(Error::MissingCredential { .. }) => None,
            Err(error) => {
                tracing::debug!(%error, "no credential for the Git LFS server");
                self.sign_in_failure.get_or_insert(error);
                None
            }
        }
    }

    fn after_refusal(&mut self) -> Result<bool> {
        match self.stage {
            Stage::Ssh => self.sign_in_over_ssh(Stage::RenewedSsh)?,
            Stage::RenewedSsh if self.server.address().is_some() => self.use_stored_credential(),
            Stage::Stored if !self.server.may_sign_in() => return Ok(false),
            Stage::Stored => {
                self.credentials.rejected();
                let asked = self.ask(|source, request| source.credential(request));
                let Some(credential) = asked else { return Ok(false) };
                self.authorization = Arc::new(Authorization::Account(credential));
                self.stage = Stage::Asked;
            }
            Stage::RenewedSsh => return Ok(false),
            Stage::Asked => {
                self.credentials.rejected();
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn block_on<T>(&self, work: impl Future<Output = Result<T>>) -> Result<T> {
        if self.stop.cancelled() {
            return Err(cancelled(CHECKOUT_DOWNLOADS));
        }
        self.runtime.block_on(racing_cancel(&self.stop, CHECKOUT_DOWNLOADS, work))
    }

    fn plan(&mut self, objects: &[LfsObject]) -> Result<PlannedDownloads> {
        self.signed(async |connection, authorization| connection.plan(authorization, objects).await)
    }

    pub(crate) fn repo_path(&self) -> &str {
        self.server.repo_path()
    }

    pub(crate) fn signed<T>(
        &mut self,
        request: impl AsyncFn(&LfsConnection, &Authorization) -> Result<T>,
    ) -> Result<T> {
        if matches!(&*self.authorization, Authorization::Ssh(access) if access.is_expired()) {
            self.sign_in_over_ssh(Stage::Ssh)?;
        }
        loop {
            let planned = self.block_on(request(&self.connection, &self.authorization));
            match planned {
                Err(refused) if is_sign_in_refusal(&refused) => {
                    if !self.after_refusal()? {
                        return Err(match self.sign_in_failure.take() {
                            Some(sign_in_failure) => sign_in_failure,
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
        let mut basic = Vec::new();
        let mut by_agent: BTreeMap<String, (TransferAgent, AgentDownloads)> = BTreeMap::new();
        for (object, action) in planned {
            match action {
                Ok(PlannedDownload::Agent(agent, action)) => by_agent
                    .entry(agent.name().to_owned())
                    .or_insert_with(|| (agent, Vec::new()))
                    .1
                    .push((object, Some(action))),
                Ok(PlannedDownload::Basic(action)) => basic.push((object, Ok(action))),
                Err(error) => basic.push((object, Err(error))),
            }
        }
        let mut failed = self.download_basic(basic)?;
        for (agent, waiting) in by_agent.into_values() {
            failed.extend(self.block_on(run_agent(self.server, &agent, waiting, self.stop))?);
        }
        Ok(failed)
    }

    fn download_basic(
        &self,
        planned: Vec<(LfsObject, Result<DownloadAction>)>,
    ) -> Result<FailedObjects> {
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
        let _room = room_for(room, object).await?;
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

async fn run_agent(
    server: &LfsServer,
    agent: &TransferAgent,
    waiting: AgentDownloads,
    stop: Stop<'_>,
) -> Result<FailedObjects> {
    let mut process = AgentProcess::start(server, agent).await?;
    let mut failed = Vec::new();
    for (object, action) in waiting {
        let progress = ObjectProgress { stop, counted: AtomicU64::new(0) };
        let stored = match process.download(&object, action.as_ref(), &progress).await? {
            Ok(file) => {
                let (repo_path, object) = (server.repo_path().to_owned(), object.clone());
                run_blocking(move || git_engine::take_lfs_file(&repo_path, &object, &file)).await
            }
            Err(error) => Err(error),
        };
        let stored = stored.map_err(|error| match error {
            Error::LfsDownload { reason: LfsDownloadRefusal::AnswerInvalid, .. } => {
                process.unusable_file()
            }
            error => error,
        });
        match stored {
            Ok(()) => progress.received(object.size()),
            Err(error) if concerns_one_object(&error) => {
                progress.forget();
                failed.push((object, error));
            }
            Err(error) => return Err(error),
        }
    }
    if let Err(error) = process.finish().await {
        tracing::warn!(%error, "the Git LFS transfer program was stopped");
    }
    Ok(failed)
}

fn is_left_to_the_app(error: &Error) -> bool {
    matches!(
        error,
        Error::LfsDownload { reason: LfsDownloadRefusal::RemoteWorkspace, .. }
            | Error::LfsDownload {
                host: Some(_),
                reason: LfsDownloadRefusal::RepositoryNamesOtherServer,
            }
    )
}

fn is_sign_in_refusal(error: &Error) -> bool {
    matches!(error, Error::LfsDownload { reason: LfsDownloadRefusal::SignInRefused, .. })
}

pub(crate) fn concerns_one_object(error: &Error) -> bool {
    is_program_failure(error)
        || matches!(
            error,
            Error::LfsDownload {
                reason: LfsDownloadRefusal::NotOnServer
                    | LfsDownloadRefusal::StorageRefused
                    | LfsDownloadRefusal::StorageAddressRefused
                    | LfsDownloadRefusal::AddressNotAllowed
                    | LfsDownloadRefusal::StorageNeedsConsent
                    | LfsDownloadRefusal::RepositoryServerInside
                    | LfsDownloadRefusal::AlreadyRunning
                    | LfsDownloadRefusal::TooManyWaiting
                    | LfsDownloadRefusal::StorageHeadersRefused
                    | LfsDownloadRefusal::ContentMismatch
                    | LfsDownloadRefusal::AnswerInvalid,
                ..
            }
        )
}

pub(crate) fn may_pass(error: &Error) -> bool {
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
