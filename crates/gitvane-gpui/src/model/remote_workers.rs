use std::collections::{HashMap, VecDeque};

use gitvane_core::remote_workers::{
    RemoteWorkerLaunch, RemoteWorkerOrigin, RemoteWorkerOutcome, RemoteWorkerOutputEvent,
    RemoteWorkerOutputUpdate, RemoteWorkerProfile, RemoteWorkerStream,
};
use shared_types::remote_consent::ResourceBundleStatus;
use shared_types::remote_workers::{MAX_WORKER_PROFILES, MAX_WORKER_TASK_INPUT_BYTES};

use crate::copy;

pub const MAX_LOG_RECORDS: usize = 256;
pub const MAX_LOG_BYTES: usize = 256 * 1024;
pub const MAX_RUNS: usize = 16;
pub const MAX_EARLY_LEASES: usize = 4;
const SUCCESS_EXIT_CODE: u8 = 0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionKey {
    pub session_id: String,
    pub incarnation: String,
}

impl SessionKey {
    fn matches(&self, origin: &RemoteWorkerOrigin) -> bool {
        self.session_id == origin.session_id && self.incarnation == origin.incarnation
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerRefusal {
    NotReady,
    Pending,
    ProfilesUnavailable,
    UnknownProfile,
    InputInvalid,
    Capacity,
}

impl WorkerRefusal {
    pub fn line(self) -> &'static str {
        match self {
            Self::NotReady | Self::Pending | Self::ProfilesUnavailable => copy::WORKER_LOADING,
            Self::UnknownProfile => copy::WORKER_INVALID,
            Self::InputInvalid => copy::WORKER_INPUT_INVALID,
            Self::Capacity => copy::WORKER_CAPACITY,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerLog {
    pub sequence: u64,
    pub stream: RemoteWorkerStream,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerRun {
    pub origin: RemoteWorkerOrigin,
    pub lease_id: String,
    pub sequence: u64,
    pub logs: VecDeque<WorkerLog>,
    pub bytes: usize,
    pub truncated: bool,
    pub outcome: Option<RemoteWorkerOutcome>,
    pub error: Option<&'static str>,
}

impl WorkerRun {
    fn start(origin: RemoteWorkerOrigin, lease_id: String) -> Self {
        Self {
            origin,
            lease_id,
            sequence: 0,
            logs: VecDeque::new(),
            bytes: 0,
            truncated: false,
            outcome: None,
            error: None,
        }
    }

    pub fn succeeded(&self) -> bool {
        self.outcome == Some(RemoteWorkerOutcome::Exited { code: SUCCESS_EXIT_CODE })
    }

    fn evict_over_budget(&mut self) -> Option<WorkerLog> {
        if self.logs.len() > MAX_LOG_RECORDS || self.bytes > MAX_LOG_BYTES {
            self.logs.pop_front()
        } else {
            None
        }
    }

    fn apply(&mut self, frame: &RemoteWorkerOutputEvent) -> bool {
        if self.error.is_some()
            || self.origin != frame.origin
            || self.outcome.is_some()
            || frame.sequence != self.sequence + 1
        {
            self.error = Some(copy::WORKER_INVALID);
            return false;
        }
        self.sequence = frame.sequence;
        match &frame.update {
            RemoteWorkerOutputUpdate::Finished { outcome } => self.outcome = Some(*outcome),
            RemoteWorkerOutputUpdate::Truncated { .. }
            | RemoteWorkerOutputUpdate::FrameLimitExceeded {} => self.truncated = true,
            RemoteWorkerOutputUpdate::Chunk { stream, text } => {
                self.bytes += text.len();
                self.logs.push_back(WorkerLog {
                    sequence: frame.sequence,
                    stream: *stream,
                    text: text.clone(),
                });
                while let Some(removed) = self.evict_over_budget() {
                    self.bytes -= removed.text.len();
                    self.truncated = true;
                }
            }
        }
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProfileState {
    session: SessionKey,
    profiles: Vec<RemoteWorkerProfile>,
    selected: Option<usize>,
    loading: bool,
    error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingLaunch {
    session: SessionKey,
    generation: u64,
    early: HashMap<String, WorkerRun>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct EndpointState {
    profiles: Option<ProfileState>,
    pending: Option<PendingLaunch>,
    run: Option<WorkerRun>,
    consent_required: bool,
    bundle_unavailable: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RemoteWorkersModel {
    ready: bool,
    generation: u64,
    connection_error: Option<&'static str>,
    endpoints: HashMap<String, EndpointState>,
}

pub fn outcome_label(outcome: RemoteWorkerOutcome) -> String {
    match outcome {
        RemoteWorkerOutcome::Exited { code } => format!("{} {code}", copy::WORKER_OUTCOME_EXITED),
        RemoteWorkerOutcome::Signaled { signal } => {
            format!("{} {signal}", copy::WORKER_OUTCOME_SIGNALED)
        }
        RemoteWorkerOutcome::Fenced => copy::WORKER_OUTCOME_FENCED.to_owned(),
        RemoteWorkerOutcome::LaunchFailed => copy::WORKER_OUTCOME_LAUNCH_FAILED.to_owned(),
    }
}

pub fn bundle_line(status: ResourceBundleStatus) -> &'static str {
    match status {
        ResourceBundleStatus::Missing => copy::WORKER_BUNDLE_MISSING,
        ResourceBundleStatus::FailedVerification => copy::WORKER_BUNDLE_FAILED_VERIFICATION,
        ResourceBundleStatus::Available => copy::WORKER_BUNDLE_AVAILABLE,
        ResourceBundleStatus::Unknown => copy::WORKER_BUNDLE_UNKNOWN,
    }
}

fn valid_profiles(profiles: &[RemoteWorkerProfile]) -> bool {
    profiles.len() <= MAX_WORKER_PROFILES
        && profiles.iter().enumerate().all(|(index, profile)| {
            profiles[..index].iter().all(|earlier| earlier.profile_id != profile.profile_id)
        })
}

impl RemoteWorkersModel {
    pub fn ready(&self) -> bool {
        self.ready
    }

    pub fn connection_error(&self) -> Option<&'static str> {
        self.connection_error
    }

    pub fn subscription_ready(&mut self) {
        self.ready = true;
        self.connection_error = None;
    }

    pub fn retire(&mut self) {
        self.ready = false;
        self.generation += 1;
        self.connection_error = Some(copy::WORKER_INTERRUPTED);
        self.endpoints.clear();
    }

    pub fn retire_endpoint(&mut self, endpoint: &str) {
        self.endpoints.remove(endpoint);
    }

    pub fn profiles(&self, endpoint: &str) -> Option<&[RemoteWorkerProfile]> {
        self.profile_state(endpoint).map(|state| state.profiles.as_slice())
    }

    pub fn selected_profile(&self, endpoint: &str) -> Option<&RemoteWorkerProfile> {
        let state = self.profile_state(endpoint)?;
        state.selected.and_then(|index| state.profiles.get(index))
    }

    pub fn cycle_profile(&mut self, endpoint: &str) {
        let Some(state) = self.endpoints.get_mut(endpoint).and_then(|s| s.profiles.as_mut()) else {
            return;
        };
        if let Some(index) = state.selected {
            state.selected = Some((index + 1) % state.profiles.len());
        }
    }

    pub fn profiles_loaded(&self, endpoint: &str) -> bool {
        self.profile_state(endpoint).is_some_and(|state| !state.loading)
    }

    pub fn profiles_loading(&self, endpoint: &str) -> bool {
        self.profile_state(endpoint).is_some_and(|state| state.loading)
    }

    pub fn profiles_error(&self, endpoint: &str) -> Option<&str> {
        self.profile_state(endpoint).and_then(|state| state.error.as_deref())
    }

    pub fn run(&self, endpoint: &str) -> Option<&WorkerRun> {
        self.endpoints.get(endpoint).and_then(|state| state.run.as_ref())
    }

    pub fn pending(&self, endpoint: &str) -> bool {
        self.endpoints.get(endpoint).is_some_and(|state| state.pending.is_some())
    }

    pub fn consent_required(&self, endpoint: &str) -> bool {
        self.endpoints.get(endpoint).is_some_and(|state| state.consent_required)
    }

    pub fn bundle_unavailable(&self, endpoint: &str) -> bool {
        self.endpoints.get(endpoint).is_some_and(|state| state.bundle_unavailable)
    }

    pub fn require_consent(&mut self, endpoint: &str, required: bool) {
        if let Some(state) = self.endpoints.get_mut(endpoint) {
            state.consent_required = required;
        }
    }

    pub fn mark_bundle_unavailable(&mut self, endpoint: &str) {
        if let Some(state) = self.endpoints.get_mut(endpoint) {
            state.bundle_unavailable = true;
        }
    }

    pub fn bundle_status(
        &self,
        endpoint: &str,
        recorded: ResourceBundleStatus,
    ) -> ResourceBundleStatus {
        if self.bundle_unavailable(endpoint) { ResourceBundleStatus::Missing } else { recorded }
    }

    pub fn can_launch(
        &self,
        endpoint: &str,
        status: ResourceBundleStatus,
        blocked: bool,
        profile_id: &str,
        input: &str,
    ) -> bool {
        let bundle_checked = !matches!(
            status,
            ResourceBundleStatus::Unknown | ResourceBundleStatus::FailedVerification
        );
        bundle_checked
            && !blocked
            && self.ready
            && !self.pending(endpoint)
            && self.profiles_loaded(endpoint)
            && !profile_id.is_empty()
            && !input.trim().is_empty()
    }

    pub fn begin_profiles(
        &mut self,
        endpoint: &str,
        session: SessionKey,
    ) -> Result<(), WorkerRefusal> {
        let known = self.endpoints.get(endpoint).is_some_and(|state| state.profiles.is_some());
        let held = self.endpoints.values().filter(|state| state.profiles.is_some()).count();
        if !known && held >= MAX_RUNS {
            self.connection_error = Some(copy::WORKER_CAPACITY);
            return Err(WorkerRefusal::Capacity);
        }
        self.endpoints.entry(endpoint.to_owned()).or_default().profiles = Some(ProfileState {
            session,
            profiles: Vec::new(),
            selected: None,
            loading: true,
            error: None,
        });
        Ok(())
    }

    pub fn finish_profiles(
        &mut self,
        endpoint: &str,
        session: &SessionKey,
        result: Result<Vec<RemoteWorkerProfile>, String>,
    ) -> Option<&str> {
        let state = self.endpoints.get_mut(endpoint)?.profiles.as_mut()?;
        if &state.session != session || !state.loading {
            return None;
        }
        state.loading = false;
        match result {
            Ok(profiles) if valid_profiles(&profiles) => {
                state.selected = (!profiles.is_empty()).then_some(0);
                state.profiles = profiles;
            }
            Ok(_) => state.error = Some(copy::WORKER_INVALID.to_owned()),
            Err(message) => state.error = Some(message),
        }
        state.error.as_deref()
    }

    pub fn begin_launch(
        &mut self,
        endpoint: &str,
        session: &SessionKey,
        profile_id: &str,
        input: &str,
    ) -> Result<(), WorkerRefusal> {
        if !self.ready {
            return Err(WorkerRefusal::NotReady);
        }
        let state = self.endpoints.get(endpoint);
        if state.is_some_and(|state| state.pending.is_some()) {
            return Err(WorkerRefusal::Pending);
        }
        let profiles = state
            .and_then(|state| state.profiles.as_ref())
            .filter(|profiles| {
                !profiles.loading && profiles.error.is_none() && &profiles.session == session
            })
            .ok_or(WorkerRefusal::ProfilesUnavailable)?;
        if !profiles.profiles.iter().any(|profile| profile.profile_id == profile_id) {
            return Err(WorkerRefusal::UnknownProfile);
        }
        if input.trim().is_empty() || input.len() > MAX_WORKER_TASK_INPUT_BYTES {
            return Err(WorkerRefusal::InputInvalid);
        }
        let generation = self.generation;
        let state = self.endpoints.entry(endpoint.to_owned()).or_default();
        state.consent_required = false;
        state.bundle_unavailable = false;
        state.pending =
            Some(PendingLaunch { session: session.clone(), generation, early: HashMap::new() });
        Ok(())
    }

    pub fn abort_launch(&mut self, endpoint: &str) {
        if let Some(state) = self.endpoints.get_mut(endpoint) {
            state.pending = None;
        }
    }

    pub fn complete_launch(
        &mut self,
        endpoint: &str,
        session: &SessionKey,
        profile_id: &str,
        launch: RemoteWorkerLaunch,
    ) -> Result<(), &'static str> {
        let generation = self.generation;
        let state = self.endpoints.get_mut(endpoint).ok_or(copy::WORKER_INVALID)?;
        let pending = state.pending.take().ok_or(copy::WORKER_INVALID)?;
        let consistent = pending.generation == generation
            && &pending.session == session
            && launch.origin.endpoint == endpoint
            && session.matches(&launch.origin)
            && launch.profile_id == profile_id
            && pending.early.get(&launch.lease_id).is_none_or(|run| run.origin == launch.origin);
        if !consistent {
            return Err(copy::WORKER_INVALID);
        }
        let mut early = pending.early;
        if let Some(run) = early.remove(&launch.lease_id) {
            state.run = Some(run);
        } else {
            state.run = Some(WorkerRun::start(launch.origin, launch.lease_id));
        }
        Ok(())
    }

    pub fn receive(&mut self, frame: &RemoteWorkerOutputEvent, session: &SessionKey) -> bool {
        if !self.ready || !session.matches(&frame.origin) {
            return false;
        }
        let generation = self.generation;
        let Some(state) = self.endpoints.get_mut(&frame.origin.endpoint) else {
            return false;
        };
        if let Some(run) = state.run.as_mut().filter(|run| run.lease_id == frame.lease_id) {
            return run.origin == frame.origin && run.apply(frame);
        }
        let Some(pending) = state.pending.as_mut() else {
            return false;
        };
        if pending.generation != generation || &pending.session != session {
            return false;
        }
        if !pending.early.contains_key(&frame.lease_id) && pending.early.len() >= MAX_EARLY_LEASES {
            return false;
        }
        let run = pending
            .early
            .entry(frame.lease_id.clone())
            .or_insert_with(|| WorkerRun::start(frame.origin.clone(), frame.lease_id.clone()));
        run.origin == frame.origin && run.apply(frame)
    }

    fn profile_state(&self, endpoint: &str) -> Option<&ProfileState> {
        self.endpoints.get(endpoint).and_then(|state| state.profiles.as_ref())
    }
}
