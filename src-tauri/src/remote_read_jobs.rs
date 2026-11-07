use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use providers_remote::Cancellation;
use shared_errors::{Error, Result};
use shared_types::remote_connect::RESOURCE_STAGING_FIRST_SEQUENCE;
use shared_types::{
    JobCancelRequest, JobCancellationPoint, JobCancellationReason, JobId, JobPhase, JobProgress,
};

use super::Session;

pub(super) const READ_JOB_CAPACITY: usize = 128;
pub(super) const READ_SEQUENCE_CAPACITY: usize = 512;
const CANCELLATION_TOMBSTONE_CAPACITY: usize = 512;
const CANCELLATION_TOMBSTONE_EXPIRY: Duration = Duration::from_secs(60);
const QUERY_KEY_BYTES: usize = 256;
const ANONYMOUS_QUERY: &str = "gitvane:anonymous";
const DUPLICATE_JOB: &str = "job identity has already been submitted";
const USER_CANCEL_ONLY: &str = "only user-requested cancellation may be submitted";
const INVALID_QUERY_KEY: &str = "job query key is invalid";
const RESERVED_QUERY_KEY: &str = "job query key is reserved";
const LOCAL_COLLISION: &str = "job identity is held by a local repository job";
const REMOTE_COLLISION: &str = "job identity is held by a remote repository job";
const INCONSISTENT: &str = "remote job registry is inconsistent";
const FOREIGN_JOB: &str = "remote job belongs to another window";
const EXHAUSTED: &str = "remote job registrations are exhausted";
const TRANSPORT_RUNNING: &str = "job query key is held by an unfinished remote transport job";
const STALE_TRANSPORT_SEQUENCE: &str = "remote transport job sequence is stale";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ReadRegistration(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum JobKind {
    Read,
    Transport,
    Staging,
}

pub(super) enum TransportSettlement {
    Succeeded,
    HostCancelled,
    Failed { detail: String, code: String },
    OutcomeUnknown,
}

pub(super) struct ReadJob {
    registration: ReadRegistration,
    kind: JobKind,
    owner: Arc<()>,
    session: Weak<Session>,
    stop: Cancellation,
    cancellation: Option<JobCancellationReason>,
    progress: JobProgress,
}
struct CancellationTombstone {
    job: JobId,
    owner: Arc<()>,
    created_at: Instant,
}
impl ReadJob {
    fn request(&mut self, reason: JobCancellationReason) {
        if terminal(&self.progress.phase) {
            return;
        }
        self.cancellation.get_or_insert(reason);
        self.stop.request();
    }
    fn owned_by(&self, owner: Option<&Arc<()>>) -> Result<()> {
        match owner {
            Some(owner) if Arc::ptr_eq(owner, &self.owner) => Ok(()),
            _ => Err(Error::RemoteTransport { reason: FOREIGN_JOB }),
        }
    }
}

#[derive(Default)]
pub(super) struct ReadJobs {
    pub(super) jobs: HashMap<JobId, ReadJob>,
    order: VecDeque<JobId>,
    local: HashMap<JobId, usize>,
    cancellation_tombstones: VecDeque<CancellationTombstone>,
    pub(super) sequences: HashMap<String, u32>,
    pub(super) sequence_order: VecDeque<String>,
    registrations: u64,
}
impl ReadJobs {
    pub(super) fn register(
        &mut self,
        job: &JobId,
        owner: &Arc<()>,
        session: Weak<Session>,
        local_known: bool,
        kind: JobKind,
    ) -> Result<(Cancellation, ReadRegistration)> {
        validate(job)?;
        let next = self.registrations.checked_add(1).ok_or_else(|| invalid(EXHAUSTED))?;
        if self.jobs.contains_key(job) {
            return Err(invalid(DUPLICATE_JOB));
        }
        if local_known || self.local.contains_key(job) {
            return Err(invalid(LOCAL_COLLISION));
        }
        for (id, entry) in self.jobs.iter().filter(|(id, _)| id.query_key == job.query_key) {
            entry.owned_by(Some(owner))?;
            if id.sequence >= job.sequence {
                if kind == JobKind::Transport {
                    return Err(invalid(STALE_TRANSPORT_SEQUENCE));
                }
                return Err(cancelled(job, JobCancellationReason::SupersededByNewerRequest));
            }
            let exclusive = kind != JobKind::Read || entry.kind != JobKind::Read;
            if exclusive && !terminal(&entry.progress.phase) {
                return Err(invalid(TRANSPORT_RUNNING));
            }
        }
        let watermark = self.sequences.get(&job.query_key).copied();
        if watermark.is_some_and(|sequence| sequence >= job.sequence) {
            if kind == JobKind::Transport {
                return Err(invalid(STALE_TRANSPORT_SEQUENCE));
            }
            return Err(cancelled(job, JobCancellationReason::SupersededByNewerRequest));
        }
        self.cancellation_tombstones
            .retain(|entry| entry.created_at.elapsed() < CANCELLATION_TOMBSTONE_EXPIRY);
        let tombstoned = self
            .cancellation_tombstones
            .iter()
            .position(|entry| entry.job == *job && Arc::ptr_eq(&entry.owner, owner));
        if let Some(index) = tombstoned {
            self.cancellation_tombstones.remove(index);
            return Err(cancelled(job, JobCancellationReason::RequestedByUser));
        }
        while self.jobs.len() >= READ_JOB_CAPACITY {
            let mut removable = None;
            for (index, id) in self.order.iter().enumerate() {
                let entry = self.jobs.get(id).ok_or_else(|| invalid(INCONSISTENT))?;
                if terminal(&entry.progress.phase) {
                    removable = Some(index);
                    break;
                }
            }
            let index = removable.ok_or(Error::SchedulerSaturated {
                queued: self.jobs.len() as u32,
                capacity: READ_JOB_CAPACITY as u32,
            })?;
            let id = self.order.remove(index).ok_or_else(|| invalid(INCONSISTENT))?;
            self.jobs.remove(&id);
        }
        let registration = ReadRegistration(self.registrations);
        self.registrations = next;
        let stop = Cancellation::default();
        let progress = JobProgress {
            job: job.clone(),
            phase: JobPhase::Running,
            completed_units: 0,
            total_units: None,
        };
        let entry = ReadJob {
            registration,
            kind,
            owner: Arc::clone(owner),
            session,
            stop: stop.clone(),
            cancellation: None,
            progress,
        };
        if watermark.is_none() {
            if self.sequences.len() >= READ_SEQUENCE_CAPACITY {
                let mut retired = None;
                for _ in 0..self.sequence_order.len() {
                    let key =
                        self.sequence_order.pop_front().ok_or_else(|| invalid(INCONSISTENT))?;
                    if self.jobs.keys().any(|id| id.query_key == key) {
                        self.sequence_order.push_back(key);
                    } else {
                        retired = Some(key);
                        break;
                    }
                }
                let key = retired.ok_or_else(|| invalid(INCONSISTENT))?;
                self.sequences.remove(&key).ok_or_else(|| invalid(INCONSISTENT))?;
            }
            self.sequence_order.push_back(job.query_key.clone());
        }
        self.sequences.insert(job.query_key.clone(), job.sequence);
        self.jobs.insert(job.clone(), entry);
        self.order.push_back(job.clone());
        Ok((stop, registration))
    }

    pub(super) fn next_staging_job(&self, query_key: &str) -> Result<JobId> {
        let sequence = match self.sequences.get(query_key) {
            Some(watermark) => watermark.checked_add(1).ok_or_else(|| invalid(EXHAUSTED))?,
            None => RESOURCE_STAGING_FIRST_SEQUENCE,
        };
        Ok(JobId { query_key: query_key.to_owned(), sequence })
    }

    fn registered(&mut self, job: &JobId, registration: ReadRegistration) -> Result<&mut ReadJob> {
        self.jobs
            .get_mut(job)
            .filter(|entry| entry.registration == registration)
            .ok_or_else(|| invalid(INCONSISTENT))
    }

    pub(super) fn interrupted(
        &mut self,
        job: &JobId,
        registration: ReadRegistration,
    ) -> Result<Error> {
        let entry = self.registered(job, registration)?;
        let reason = entry.cancellation.ok_or_else(|| invalid(INCONSISTENT))?;
        entry.progress.phase =
            JobPhase::Cancelled { reason, point: JobCancellationPoint::ReadCheckpoint };
        Ok(cancelled(job, reason))
    }

    pub(super) fn complete(
        &mut self,
        job: &JobId,
        registration: ReadRegistration,
        current: bool,
        failure: Option<(String, String)>,
    ) -> Result<()> {
        let entry = self.registered(job, registration)?;
        if !current {
            entry.cancellation.get_or_insert(JobCancellationReason::SchedulerShutdown);
        }
        if let Some(reason) = entry.cancellation {
            entry.progress.phase =
                JobPhase::Cancelled { reason, point: JobCancellationPoint::ReadCheckpoint };
            return Err(cancelled(job, reason));
        }
        entry.progress.phase = match failure {
            Some((detail, code)) => JobPhase::Failed { detail, code: Some(code) },
            None => JobPhase::Succeeded,
        };
        Ok(())
    }

    pub(super) fn settle_transport(
        &mut self,
        job: &JobId,
        registration: ReadRegistration,
        settlement: TransportSettlement,
    ) -> Result<()> {
        let entry = self.registered(job, registration)?;
        if entry.kind != JobKind::Transport || terminal(&entry.progress.phase) {
            return Err(invalid(INCONSISTENT));
        }
        entry.progress.phase = match settlement {
            TransportSettlement::Succeeded => JobPhase::Succeeded,
            TransportSettlement::HostCancelled => JobPhase::Cancelled {
                reason: *entry.cancellation.get_or_insert(JobCancellationReason::SchedulerShutdown),
                point: JobCancellationPoint::ReadCheckpoint,
            },
            TransportSettlement::Failed { detail, code } => {
                JobPhase::Failed { detail, code: Some(code) }
            }
            TransportSettlement::OutcomeUnknown => outcome_unknown(),
        };
        Ok(())
    }

    pub(super) fn progress(
        &mut self,
        job: &JobId,
        registration: ReadRegistration,
        completed_units: u32,
        total_units: u32,
    ) {
        let entry = self.jobs.get_mut(job).filter(|entry| entry.registration == registration);
        if let Some(entry) = entry
            && !terminal(&entry.progress.phase)
        {
            entry.progress.completed_units = completed_units;
            entry.progress.total_units = Some(total_units);
        }
    }

    pub(super) fn abandon(&mut self, job: &JobId, registration: ReadRegistration) {
        let entry = self.jobs.get_mut(job).filter(|entry| entry.registration == registration);
        if let Some(entry) = entry
            && !terminal(&entry.progress.phase)
        {
            let reason = *entry.cancellation.get_or_insert(JobCancellationReason::RequestedByUser);
            entry.progress.phase = match entry.kind {
                JobKind::Read | JobKind::Staging => {
                    JobPhase::Cancelled { reason, point: JobCancellationPoint::ReadCheckpoint }
                }
                JobKind::Transport => outcome_unknown(),
            };
            entry.stop.request();
        }
    }

    pub(super) fn poll(&self, job: &JobId, owner: Option<&Arc<()>>) -> Result<Option<JobProgress>> {
        self.jobs
            .get(job)
            .map(|entry| entry.owned_by(owner).map(|()| entry.progress.clone()))
            .transpose()
    }

    pub(super) fn cancel(
        &mut self,
        request: &JobCancelRequest,
        owner: Option<&Arc<()>>,
    ) -> Result<Option<JobProgress>> {
        if request.reason != JobCancellationReason::RequestedByUser {
            return Err(invalid(USER_CANCEL_ONLY));
        }
        validate(&request.job)?;
        let existing = self
            .jobs
            .get_mut(&request.job)
            .map(|entry| -> Result<JobProgress> {
                entry.owned_by(owner)?;
                entry.request(JobCancellationReason::RequestedByUser);
                Ok(entry.progress.clone())
            })
            .transpose()?;
        if existing.is_some() {
            return Ok(existing);
        }
        if let Some(owner) = owner {
            self.cancellation_tombstones
                .retain(|entry| entry.created_at.elapsed() < CANCELLATION_TOMBSTONE_EXPIRY);
            if let Some(index) = self
                .cancellation_tombstones
                .iter()
                .position(|entry| entry.job == request.job && Arc::ptr_eq(&entry.owner, owner))
            {
                self.cancellation_tombstones.remove(index);
            } else if self.cancellation_tombstones.len() == CANCELLATION_TOMBSTONE_CAPACITY {
                self.cancellation_tombstones.pop_front();
            }
            self.cancellation_tombstones.push_back(CancellationTombstone {
                job: request.job.clone(),
                owner: Arc::clone(owner),
                created_at: Instant::now(),
            });
        }
        Ok(None)
    }

    pub(super) fn stop_owner(&mut self, owner: Option<&Arc<()>>) {
        for entry in self.jobs.values_mut() {
            if owner.is_none_or(|owner| Arc::ptr_eq(owner, &entry.owner)) {
                entry.request(JobCancellationReason::SchedulerShutdown);
            }
        }
    }

    pub(super) fn stop_session(&mut self, session: &Arc<Session>) {
        for entry in self.jobs.values_mut() {
            if Weak::as_ptr(&entry.session) == Arc::as_ptr(session) {
                entry.request(JobCancellationReason::SchedulerShutdown);
            }
        }
    }

    pub(super) fn reserve_local(&mut self, job: &JobId) -> Result<()> {
        if self.jobs.contains_key(job) {
            return Err(invalid(REMOTE_COLLISION));
        }
        *self.local.entry(job.clone()).or_insert(0) += 1;
        Ok(())
    }

    pub(super) fn release_local(&mut self, job: &JobId) {
        if let Some(count) = self.local.get_mut(job) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.local.remove(job);
            }
        }
    }
}

fn outcome_unknown() -> JobPhase {
    JobPhase::Failed { detail: super::OUTCOME_UNKNOWN.to_owned(), code: None }
}
fn terminal(phase: &JobPhase) -> bool {
    matches!(phase, JobPhase::Succeeded | JobPhase::Failed { .. } | JobPhase::Cancelled { .. })
}
fn validate(job: &JobId) -> Result<()> {
    if job.query_key.is_empty()
        || job.query_key.len() > QUERY_KEY_BYTES
        || job.query_key.chars().any(char::is_control)
    {
        return Err(invalid(INVALID_QUERY_KEY));
    }
    if job.query_key == ANONYMOUS_QUERY {
        return Err(invalid(RESERVED_QUERY_KEY));
    }
    Ok(())
}
fn cancelled(job: &JobId, reason: JobCancellationReason) -> Error {
    Error::JobCancelled {
        query_key: job.query_key.clone(),
        sequence: job.sequence,
        reason: format!("{reason:?}"),
        cause: reason.into(),
    }
}
fn invalid(detail: &str) -> Error {
    Error::Validation { reason: detail.to_owned() }
}
