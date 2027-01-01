use std::cell::{Cell, RefCell};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};

use engine_lore_wire::{
    LoreAddress, LoreCall, LoreExchange, LoreOutcome, LoreProgress, LoreRequest, LoreServer,
    refused,
};
use shared_errors::{Error, ForeignRepositoryKind, LoreRefusal, RemoteCloneRefusal};
use shared_types::remote_clone::{
    CloneCompletion, CloneProgressUpdate, CloneStage, RemoteCloneRequest,
};
use shared_types::{
    FetchOutcome, JobId, PullOutcome, PullStatus, PushOutcome, PushRefspecRequest, RefUpdate,
    RemoteEntry,
};

use crate::jobs::{GitOperationKind, GitScheduler, mutation_submission_job, named_job_for_request};
use crate::lore::LoreRepository;
use crate::lore_write::{LoreWorkplace, UNEXPECTED_ANSWER, ask};
use crate::repository_scope::RepositoryScope;
use crate::transport::{TransportOperation, TransportResult};

const PROGRESS_UNIT_BYTES: u64 = 1024;
const WAITING_FOLDER_PREFIX: &str = ".gitvane-lore-";
const ONE_BRANCH: &str = "a Lore repository exchanges only its current branch, as it is";

impl LoreRepository {
    pub(crate) fn remotes(&self) -> Result<Vec<RemoteEntry>, Error> {
        let Some(server) = engine_lore::configured_server(self.root())? else {
            return Ok(Vec::new());
        };
        let address = LoreAddress::parse(&server)?;
        Ok(vec![RemoteEntry {
            name: address.host().to_owned(),
            sanitized_url: address.url().to_owned(),
            for_pull_request: false,
        }])
    }

    pub fn transport(
        &self,
        operation: &TransportOperation,
        server: LoreServer,
        workplace: &LoreWorkplace<'_>,
    ) -> Result<TransportResult, Error> {
        let (call, cut_short) = match operation {
            TransportOperation::Fetch { request } if request.refspecs.is_empty() => {
                (LoreCall::Fetch, LoreRefusal::NothingChanged)
            }
            TransportOperation::Pull { request } if request.target.is_none() => {
                (LoreCall::Pull, LoreRefusal::OutcomeUnknown)
            }
            TransportOperation::PushRefspec { request } if takes_the_branch_as_it_is(request) => {
                (LoreCall::Push, LoreRefusal::OutcomeUnknown)
            }
            TransportOperation::Fetch { .. }
            | TransportOperation::Pull { .. }
            | TransportOperation::PushRefspec { .. } => {
                return Err(Error::Validation { reason: ONE_BRANCH.to_owned() });
            }
            _ => return Err(self.refusal()),
        };
        let remote_name = server.checked()?.host().to_owned();
        let request = LoreRequest::reaching(self.root().to_path_buf(), call, server);
        let exchange = exchanged(ask(&request, workplace), cut_short)?;
        Ok(result(operation, remote_name, exchange))
    }
}

fn takes_the_branch_as_it_is(request: &PushRefspecRequest) -> bool {
    request.source_branch == request.destination_branch
        && request.expected_remote_oid.is_none()
        && request.expected_local_oid.is_none()
}

fn exchanged(
    outcome: Result<LoreOutcome, Error>,
    cut_short: LoreRefusal,
) -> Result<LoreExchange, Error> {
    match outcome {
        Ok(LoreOutcome::Exchanged(exchange)) => Ok(exchange),
        Ok(_) => Err(refused(LoreRefusal::Failed, UNEXPECTED_ANSWER)),
        Err(Error::Lore { refusal: LoreRefusal::Stopped, detail }) => {
            Err(refused(cut_short, detail))
        }
        Err(error) => Err(error),
    }
}

fn result(
    operation: &TransportOperation,
    remote_name: String,
    exchange: LoreExchange,
) -> TransportResult {
    let LoreExchange { branch, before, revision, .. } = exchange;
    let is_changed = before != revision;
    match operation {
        TransportOperation::Pull { .. } => TransportResult::Pull(PullOutcome {
            local_changes: None,
            branch_name: Some(branch),
            remote_name: Some(remote_name),
            upstream_ref: None,
            previous_oid: Some(before),
            target_oid: Some(revision.clone()),
            head_oid: Some(revision),
            status: if is_changed { PullStatus::FastForwarded } else { PullStatus::UpToDate },
            refusal_reason: None,
            rebase: None,
            not_in_git: Vec::new(),
        }),
        TransportOperation::PushRefspec { .. } => TransportResult::PushRefspec(PushOutcome {
            remote_name,
            branch_name: branch,
            local_oid: revision.clone(),
            advertised_remote_oid: Some(before).filter(|before| !before.is_empty()),
            remote_oid: revision,
            warnings: Vec::new(),
        }),
        _ => {
            let update = RefUpdate { ref_name: branch, old_oid: before, new_oid: revision };
            let updates = is_changed.then_some(update).into_iter().collect();
            TransportResult::Fetch(FetchOutcome { remote_name, updates, not_in_git: Vec::new() })
        }
    }
}

struct Told {
    done: Cell<u32>,
}

impl Told {
    fn from_start() -> Self {
        Self { done: Cell::new(0) }
    }

    fn next(&self, progress: LoreProgress) -> Option<(u32, Option<u32>)> {
        let units = |bytes: u64| (bytes / PROGRESS_UNIT_BYTES).min(u64::from(u32::MAX)) as u32;
        let (done, total) = (units(progress.done), units(progress.total));
        let is_known = total > 0;
        if done < self.done.get() || (is_known && done > total) {
            return None;
        }
        self.done.set(done);
        Some((done, is_known.then_some(total)))
    }
}

pub(crate) struct LoreTransport {
    pub(crate) operation: TransportOperation,
    pub(crate) server: LoreServer,
    pub(crate) job: Option<JobId>,
    pub(crate) data_dir: PathBuf,
}

pub(crate) async fn exchange(
    scheduler: &GitScheduler,
    lore: LoreRepository,
    transport: LoreTransport,
) -> Result<TransportResult, Error> {
    let LoreTransport { operation, server, job, data_dir } = transport;
    let job = match job {
        Some(job) => job,
        None => mutation_submission_job(named_job_for_request(
            operation.command_name(),
            lore.root(),
            &server.url,
        )?)?,
    };
    let root = lore.root().to_path_buf();
    let kind = GitOperationKind::BackgroundTransportMutation;
    let run = move |context: crate::jobs::JobContext| {
        let is_stopped = || !matches!(context.cancellation_requested(), Ok(false));
        let told = Told::from_start();
        let tell = |progress| {
            if let Some((done, total)) = told.next(progress)
                && let Err(error) = context.report(done, total)
            {
                eprintln!("Lore progress was not shown: {error}");
            }
        };
        let workplace = LoreWorkplace { data_dir: &data_dir, stop: &is_stopped, told: &tell };
        match lore.transport(&operation, server, &workplace) {
            Err(Error::Lore { refusal: LoreRefusal::NothingChanged, .. })
                if context.cancellation_requested()? =>
            {
                Err(context.complete_transport_cancellation()?)
            }
            outcome => outcome,
        }
    };
    scheduler.run(kind, Some(root), Some(job), run).await
}

pub(crate) fn clone(
    request: &RemoteCloneRequest,
    server: LoreServer,
    scope: &RepositoryScope,
    data_dir: &Path,
    stop: &dyn Fn() -> bool,
    told: &mut dyn FnMut(CloneProgressUpdate),
) -> Result<CloneCompletion, Error> {
    let repository = LoreAddress::parse(request.url().as_str())?.repository().to_owned();
    if repository.is_empty() {
        return Err(Error::RemoteClone { reason: RemoteCloneRefusal::InvalidUrl });
    }
    let root = crate::local_clone::canonicalize_clone_destination(request.destination())?;
    if holds_lore(&root) {
        return Err(refused(LoreRefusal::FolderTaken, root.display().to_string()));
    }
    let waiting = waiting_folder(&root, scope)?;
    let (counted, told) = (Told::from_start(), RefCell::new(told));
    let tell = |progress| {
        if let Some((completed_units, total_units)) = counted.next(progress) {
            let stage = CloneStage::Receiving;
            (told.borrow_mut())(CloneProgressUpdate { stage, completed_units, total_units });
        }
    };
    let call = LoreCall::Clone { repository, waiting: waiting.path().to_path_buf() };
    let asked = LoreRequest::reaching(root.clone(), call, server);
    let workplace = LoreWorkplace { data_dir, stop, told: &tell };
    let outcome = exchanged(ask(&asked, &workplace), LoreRefusal::NothingChanged);
    let left = waiting.path().to_path_buf();
    if let Err(error) = waiting.close() {
        eprintln!("the unfinished clone {} stays: {error}", left.display());
    }
    let head_oid = match outcome {
        Err(Error::Lore { refusal: LoreRefusal::NothingChanged, .. }) if holds_lore(&root) => {
            engine_lore::history(&root, None, 1, &|| Ok(()))?.head
        }
        Err(Error::Lore { refusal: LoreRefusal::NothingChanged, .. }) if stop() => {
            return Ok(CloneCompletion::Cancelled);
        }
        outcome => Some(outcome?.revision),
    };
    let destination = request.destination().clone();
    Ok(CloneCompletion::Succeeded { head_oid, destination, checkout_failure: None })
}

fn waiting_folder(root: &Path, scope: &RepositoryScope) -> Result<tempfile::TempDir, Error> {
    let invalid = || Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination };
    let parent = root.parent().ok_or_else(invalid)?;
    let opened = OwnedFd::from(std::fs::File::open(parent).map_err(|_| invalid())?);
    let guard = scope.guard_clone_destination(root, &opened)?;
    let waiting = tempfile::Builder::new()
        .prefix(WAITING_FOLDER_PREFIX)
        .tempdir_in(parent)
        .map_err(|_| invalid())?;
    drop(guard);
    Ok(waiting)
}

fn holds_lore(root: &Path) -> bool {
    let missing = Error::RepositoryNotFound { path: root.to_path_buf() };
    matches!(
        engine_shared::explain_missing_repository(missing),
        Error::UnsupportedRepository { path, kind: ForeignRepositoryKind::Lore } if path == root
    )
}
