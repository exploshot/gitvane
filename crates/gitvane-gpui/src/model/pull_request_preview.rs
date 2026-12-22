use std::collections::HashMap;

use shared_errors::{Error, Result};
use shared_types::preview::{
    PreviewApproval, PreviewCommand, PreviewExportOutcome, PreviewFailure, PreviewIdentity,
    PreviewPhase, PreviewProposal, PreviewRejection, PreviewSession, PreviewSessionOutcome,
    PreviewSettings, PreviewUnavailable,
};
use shared_types::pull_request_ipc::NormalizedPullRequest;

use workspace_runtime::preview::{PreviewReview, PreviewReviewState};

use crate::copy;

const LOG_TAIL_LINES: usize = 40;
const LOG_LINE_CHARS: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewTarget {
    pub pull_request_id: String,
    pub revision: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewSide {
    Head,
    Base,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewAction {
    Open(u64),
    Approve(PreviewApproval),
    Export,
    Start,
    Stop,
    Refresh,
    Close,
}

#[derive(Debug, Clone, Default)]
pub struct PreviewPanelView {
    pub number: u64,
    pub notice: Option<&'static str>,
    pub phase: Option<&'static str>,
    pub endpoint: Option<String>,
    pub commands: Vec<String>,
    pub unlisted_hosts: Vec<String>,
    pub logs: Vec<String>,
    pub dropped_log_bytes: u64,
    pub can_open: bool,
    pub approval: Option<PreviewApproval>,
    pub can_export: bool,
    pub can_start: bool,
    pub can_stop: bool,
    pub can_refresh: bool,
    pub can_close: bool,
    pub retry: bool,
}

#[derive(Debug, Clone)]
enum PreviewBody {
    Opening,
    Unavailable(PreviewUnavailable),
    Open(Box<PreviewReviewState>),
}

pub fn unavailable_line(reason: PreviewUnavailable) -> &'static str {
    match reason {
        PreviewUnavailable::Repository => copy::PREVIEW_UNAVAILABLE_REPOSITORY,
        PreviewUnavailable::ProjectRoot => copy::PREVIEW_UNAVAILABLE_PROJECT_ROOT,
        PreviewUnavailable::PullRequest => copy::PREVIEW_UNAVAILABLE_PULL_REQUEST,
        PreviewUnavailable::Revision => copy::PREVIEW_UNAVAILABLE_REVISION,
        PreviewUnavailable::Configuration => copy::PREVIEW_UNAVAILABLE_CONFIGURATION,
        PreviewUnavailable::Authorization => copy::PREVIEW_UNAVAILABLE_AUTHORIZATION,
        PreviewUnavailable::Capacity => copy::PREVIEW_UNAVAILABLE_CAPACITY,
        PreviewUnavailable::Session => copy::PREVIEW_UNAVAILABLE_SESSION,
        PreviewUnavailable::Workspace => copy::PREVIEW_UNAVAILABLE_WORKSPACE,
        PreviewUnavailable::Guest => copy::PREVIEW_UNAVAILABLE_GUEST,
        PreviewUnavailable::Storage => copy::PREVIEW_UNAVAILABLE_STORAGE,
    }
}

fn phase_line(phase: PreviewPhase) -> &'static str {
    match phase {
        PreviewPhase::Preparing => copy::PREVIEW_PHASE_PREPARING,
        PreviewPhase::Installing => copy::PREVIEW_PHASE_INSTALLING,
        PreviewPhase::Starting => copy::PREVIEW_PHASE_STARTING,
        PreviewPhase::Running => copy::PREVIEW_PHASE_RUNNING,
        PreviewPhase::Ready => copy::PREVIEW_PHASE_READY,
        PreviewPhase::Failed => copy::PREVIEW_PHASE_FAILED,
        PreviewPhase::Stopping => copy::PREVIEW_PHASE_STOPPING,
        PreviewPhase::Stopped => copy::PREVIEW_PHASE_STOPPED,
    }
}

fn failure_line(failure: PreviewFailure) -> &'static str {
    match failure {
        PreviewFailure::Workspace => copy::PREVIEW_FAILURE_WORKSPACE,
        PreviewFailure::Install => copy::PREVIEW_FAILURE_INSTALL,
        PreviewFailure::Start => copy::PREVIEW_FAILURE_START,
        PreviewFailure::Readiness => copy::PREVIEW_FAILURE_READINESS,
        PreviewFailure::Guest => copy::PREVIEW_FAILURE_GUEST,
        PreviewFailure::Cleanup => copy::PREVIEW_FAILURE_CLEANUP,
        PreviewFailure::Unknown => copy::PREVIEW_FAILURE_UNKNOWN,
    }
}

fn command_line(prefix: &str, command: &PreviewCommand) -> String {
    let words: Vec<&str> = std::iter::once(command.executable.as_str())
        .chain(command.args.iter().map(String::as_str))
        .collect();
    format!("{prefix}{}", words.join(" "))
}

fn launchable(settings: &PreviewSettings) -> bool {
    settings.pending_approval().is_none() && settings.proposal.capabilities.browser
}

fn startable(session: &PreviewSessionOutcome) -> bool {
    match session {
        PreviewSessionOutcome::Session(session) => {
            matches!(session.phase, PreviewPhase::Failed | PreviewPhase::Stopped)
        }
        PreviewSessionOutcome::Absent | PreviewSessionOutcome::Unavailable(_) => true,
    }
}

fn stoppable(session: &PreviewSessionOutcome) -> Option<&PreviewSession> {
    match session {
        PreviewSessionOutcome::Session(session)
            if !matches!(session.phase, PreviewPhase::Stopped | PreviewPhase::Failed) =>
        {
            Some(session)
        }
        _ => None,
    }
}

fn log_tail(session: &PreviewSession) -> Vec<String> {
    let text = String::from_utf8_lossy(&session.logs);
    let mut lines: Vec<String> = text
        .lines()
        .rev()
        .take(LOG_TAIL_LINES)
        .map(|line| line.chars().take(LOG_LINE_CHARS).collect())
        .collect();
    lines.reverse();
    lines
}

pub fn preview_export_result(outcome: PreviewExportOutcome) -> Result<()> {
    let reason = match outcome {
        PreviewExportOutcome::Exported => return Ok(()),
        PreviewExportOutcome::Rejected(PreviewRejection::ExportExists) => {
            copy::PREVIEW_EXPORT_EXISTS
        }
        PreviewExportOutcome::Rejected(_) => copy::PREVIEW_EXPORT_REJECTED,
        PreviewExportOutcome::Unavailable(reason) => unavailable_line(reason),
    };
    Err(Error::Validation { reason: reason.to_owned() })
}

pub type PreviewInputs = (HashMap<u64, PreviewTarget>, HashMap<u64, String>);

pub fn preview_inputs(items: &[NormalizedPullRequest]) -> Result<PreviewInputs> {
    let mut targets = HashMap::new();
    let mut bases = HashMap::new();
    for item in items {
        let number = u64::try_from(item.number)
            .map_err(|_| Error::Validation { reason: copy::REPO_PR_NUMBER_INVALID.to_owned() })?;
        let target =
            PreviewTarget { pull_request_id: item.id.clone(), revision: item.head_oid.clone() };
        targets.insert(number, target);
        if let Some(base) = &item.base_oid {
            bases.insert(number, base.clone());
        }
    }
    Ok((targets, bases))
}

#[derive(Default)]
pub struct PreviewModel {
    targets: HashMap<u64, PreviewTarget>,
    number: Option<u64>,
    body: Option<PreviewBody>,
    busy: bool,
    sequence: u64,
    requested: Option<u64>,
    reveal: bool,
}

impl PreviewModel {
    pub fn set_targets(&mut self, targets: HashMap<u64, PreviewTarget>) {
        let unchanged = self.number.is_none_or(|number| {
            targets.get(&number).is_some_and(|target| self.targets.get(&number) == Some(target))
        });
        if !unchanged {
            self.close();
        }
        self.targets = targets;
    }

    pub fn extend_targets(&mut self, targets: HashMap<u64, PreviewTarget>) {
        self.targets.extend(targets);
    }

    pub fn target(&self, number: u64) -> Option<&PreviewTarget> {
        self.targets.get(&number)
    }

    pub fn close(&mut self) {
        self.number = None;
        self.body = None;
        self.busy = false;
        self.reveal = false;
        self.sequence += 1;
    }

    pub fn request(&mut self, number: u64) {
        self.requested = Some(number);
    }

    pub fn take_reveal(&mut self) -> bool {
        let reveal = std::mem::take(&mut self.reveal);
        reveal && self.opened().is_some()
    }

    pub fn take_requested(&mut self) -> Option<u64> {
        let number = self.requested.take();
        self.reveal = number.is_some();
        number
    }

    pub fn cancel_request(&mut self) {
        self.requested = None;
    }

    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    pub fn begin_open(&mut self, number: u64) -> std::result::Result<PreviewTarget, &'static str> {
        let checked = if self.busy {
            Err(copy::PREVIEW_BUSY)
        } else {
            self.target(number).cloned().ok_or(copy::REVIEW_PREVIEW_TARGET_MISSING)
        };
        let target = checked.inspect_err(|_| self.reveal = false)?;
        self.number = Some(number);
        self.body = Some(PreviewBody::Opening);
        self.busy = true;
        self.sequence += 1;
        Ok(target)
    }

    pub fn apply_open(&mut self, sequence: u64, opened: PreviewReview) {
        if self.sequence != sequence {
            return;
        }
        self.busy = false;
        self.body = Some(match opened {
            PreviewReview::Opened(opened) => PreviewBody::Open(opened),
            PreviewReview::Unavailable(reason) => PreviewBody::Unavailable(reason),
        });
    }

    pub fn fail(&mut self, sequence: u64) {
        if self.sequence != sequence {
            return;
        }
        if matches!(self.body, Some(PreviewBody::Opening)) {
            self.close();
        }
        self.busy = false;
    }

    fn opened(&self) -> Option<&PreviewReviewState> {
        match self.body.as_ref()? {
            PreviewBody::Open(opened) => Some(opened),
            PreviewBody::Opening | PreviewBody::Unavailable(_) => None,
        }
    }

    fn idle_opened(&self) -> Option<&PreviewReviewState> {
        self.number.filter(|_| !self.busy)?;
        self.opened()
    }

    pub fn begin_approve(
        &mut self,
        approval: PreviewApproval,
    ) -> Option<(PreviewIdentity, String)> {
        let opened = self.idle_opened()?;
        let settings = opened
            .settings
            .as_ref()
            .filter(|settings| settings.pending_approval() == Some(approval))?;
        let request = (opened.identity.clone(), settings.proposal_sha256.clone());
        self.busy = true;
        Some(request)
    }

    pub fn begin_export(&mut self) -> Option<PreviewProposal> {
        let settings = self.idle_opened()?.settings.as_ref()?;
        let proposal = settings.pending_approval().is_none().then(|| settings.proposal.clone())?;
        self.busy = true;
        Some(proposal)
    }

    pub fn apply_export(&mut self, sequence: u64, _exported: ()) {
        if self.sequence == sequence {
            self.busy = false;
        }
    }

    pub fn begin_start(&mut self) -> Option<PreviewIdentity> {
        let opened = self.idle_opened()?;
        if !opened.settings.as_ref().is_some_and(launchable) || !startable(&opened.session) {
            return None;
        }
        let request = opened.identity.clone();
        self.busy = true;
        Some(request)
    }

    pub fn begin_stop(&mut self) -> Option<(PreviewIdentity, u64)> {
        let opened = self.idle_opened()?;
        let generation = stoppable(&opened.session)?.generation;
        let request = (opened.identity.clone(), generation);
        self.busy = true;
        Some(request)
    }

    pub fn begin_refresh(&mut self) -> Option<PreviewIdentity> {
        let identity = self.idle_opened()?.identity.clone();
        self.busy = true;
        Some(identity)
    }

    pub fn apply_session(&mut self, sequence: u64, session: PreviewSessionOutcome) {
        if self.sequence != sequence {
            return;
        }
        self.busy = false;
        if let Some(PreviewBody::Open(opened)) = self.body.as_mut() {
            opened.session = session;
        }
    }

    pub fn is_current(&self, sequence: u64) -> bool {
        self.sequence == sequence
    }

    pub fn unavailable_message(&self) -> Option<&'static str> {
        match self.body.as_ref()? {
            PreviewBody::Unavailable(reason) => Some(unavailable_line(*reason)),
            PreviewBody::Open(opened) => match &opened.session {
                PreviewSessionOutcome::Unavailable(reason) => Some(unavailable_line(*reason)),
                PreviewSessionOutcome::Session(session) => session.failure.map(failure_line),
                PreviewSessionOutcome::Absent => None,
            },
            PreviewBody::Opening => None,
        }
    }

    pub fn panel(&self, selected: Option<u64>) -> Option<PreviewPanelView> {
        let number =
            self.number.or_else(|| selected.filter(|number| self.targets.contains_key(number)))?;
        let mut view = PreviewPanelView { number, ..PreviewPanelView::default() };
        let Some(body) = self.body.as_ref() else {
            view.can_open = !self.busy;
            return Some(view);
        };
        view.can_close = true;
        if let PreviewBody::Open(opened) = body {
            self.fill_open(&mut view, opened);
        }
        Some(view)
    }

    fn fill_open(&self, view: &mut PreviewPanelView, opened: &PreviewReviewState) {
        view.can_refresh = !self.busy;
        match opened.settings.as_ref() {
            None => view.notice = Some(copy::PREVIEW_NO_CONFIGURATION),
            Some(settings) => {
                let proposal = &settings.proposal;
                view.commands = vec![
                    format!("{}{}", copy::PREVIEW_REVISION_PREFIX, opened.identity.revision),
                    format!("{}{}", copy::PREVIEW_IMAGE_PREFIX, proposal.image),
                    format!("{}{}", copy::PREVIEW_TOOLCHAIN_PREFIX, proposal.toolchain),
                    format!("{}{}", copy::PREVIEW_PROJECT_ROOT_PREFIX, proposal.project_root),
                    command_line(copy::PREVIEW_INSTALL_PREFIX, &proposal.install),
                    command_line(copy::PREVIEW_START_PREFIX, &proposal.start),
                    format!("{}{}", copy::PREVIEW_PORT_PREFIX, proposal.readiness.port),
                    format!("{}{}", copy::PREVIEW_READY_PREFIX, proposal.readiness.route),
                ];
                let unlisted = proposal.unlisted_hosts();
                view.commands.extend(
                    proposal
                        .egress_hosts
                        .iter()
                        .filter(|host| !unlisted.contains(host))
                        .map(|host| format!("{}{host}", copy::PREVIEW_EGRESS_PREFIX)),
                );
                view.unlisted_hosts = unlisted
                    .iter()
                    .map(|host| format!("{}{host}", copy::PREVIEW_UNLISTED_HOST_PREFIX))
                    .collect();
                view.commands.extend(proposal.requirements.iter().map(|requirement| {
                    let seeded =
                        if requirement.seed_data { copy::PREVIEW_REQUIREMENT_SEEDED } else { "" };
                    format!("{}{}{seeded}", copy::PREVIEW_REQUIREMENTS_PREFIX, requirement.name)
                }));
                let pending = settings.pending_approval();
                view.approval = pending.filter(|_| !self.busy);
                view.can_export = !self.busy && pending.is_none();
                view.can_start = !self.busy && launchable(settings) && startable(&opened.session);
                view.notice = match pending {
                    Some(PreviewApproval::Configuration) => Some(copy::PREVIEW_APPROVAL_REQUIRED),
                    Some(PreviewApproval::Hosts) => Some(copy::PREVIEW_HOSTS_REQUIRED),
                    None if launchable(settings) => None,
                    None => Some(copy::PREVIEW_BROWSER_REQUIRED),
                };
            }
        }
        view.can_stop = !self.busy && stoppable(&opened.session).is_some();
        match &opened.session {
            PreviewSessionOutcome::Session(session) => {
                view.phase = Some(phase_line(session.phase));
                view.endpoint = session.endpoint.clone();
                view.logs = log_tail(session);
                view.dropped_log_bytes = session.dropped_log_bytes;
                view.retry = session.phase == PreviewPhase::Failed;
            }
            PreviewSessionOutcome::Unavailable(_) | PreviewSessionOutcome::Absent => {}
        }
    }
}
