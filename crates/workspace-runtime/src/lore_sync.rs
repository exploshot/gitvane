use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

use engine_lore_wire::{
    LoreAddress, LoreCall, LoreExchange, LoreOutcome, LoreProgress, LoreRequest, LoreServer,
    refused,
};
use shared_errors::{Error, LoreRefusal, RemoteCloneRefusal};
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
use crate::transport::{TransportOperation, TransportResult};

const PROGRESS_UNIT_BYTES: u64 = 1024;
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
            TransportResult::Fetch(FetchOutcome { remote_name, updates })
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
    data_dir: &Path,
    stop: &dyn Fn() -> bool,
    told: &mut dyn FnMut(CloneProgressUpdate),
) -> Result<CloneCompletion, Error> {
    let repository = LoreAddress::parse(request.url().as_str())?.repository().to_owned();
    if repository.is_empty() {
        return Err(Error::RemoteClone { reason: RemoteCloneRefusal::InvalidUrl });
    }
    let root = crate::local_clone::canonicalize_clone_destination(request.destination())?;
    let (counted, told) = (Told::from_start(), RefCell::new(told));
    let tell = |progress| {
        if let Some((completed_units, total_units)) = counted.next(progress) {
            let stage = CloneStage::Receiving;
            (told.borrow_mut())(CloneProgressUpdate { stage, completed_units, total_units });
        }
    };
    let request_line = LoreRequest::reaching(root, LoreCall::Clone { repository }, server);
    let workplace = LoreWorkplace { data_dir, stop, told: &tell };
    match exchanged(ask(&request_line, &workplace), LoreRefusal::NothingChanged) {
        Err(Error::Lore { refusal: LoreRefusal::NothingChanged, .. }) if stop() => {
            Ok(CloneCompletion::Cancelled)
        }
        outcome => Ok(CloneCompletion::Succeeded {
            head_oid: Some(outcome?.revision),
            destination: request.destination().clone(),
            checkout_failure: None,
        }),
    }
}
