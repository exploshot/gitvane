use crate::symbols;
use std::collections::HashMap;

use gpui::WebViewNavigation;
use shared_errors::{Error, Result};
use shared_types::preview::{
    PreviewApproval, PreviewCommand, PreviewConfigurationEdit, PreviewConfigurationOutcome,
    PreviewExportOutcome, PreviewFailure, PreviewIdentity, PreviewPhase, PreviewProposal,
    PreviewRejection, PreviewSession, PreviewSessionOutcome, PreviewSettings, PreviewUnavailable,
};
use shared_types::preview_backend::PreviewBackend;
use shared_types::preview_images::PreviewImagesState;
use shared_types::preview_recipe::PreviewRecipe;
use shared_types::pull_request_ipc::NormalizedPullRequest;

use workspace_runtime::preview::{
    PreviewLaunch, PreviewReview, PreviewReviewState, cleanup_pending, session_active,
};

use super::preview_components::PreviewStep;
use super::preview_places::PreviewViewport;
use super::preview_setup::{PreviewSetupAction, PreviewSetupForm};
use crate::copy;
use crate::element_ids::{
    PR_PREVIEW_FORM_BACKEND_ADDRESS_ID, PR_PREVIEW_FORM_BACKEND_VARIABLE_ID,
    PR_PREVIEW_FORM_ENVIRONMENT_ID, PR_PREVIEW_FORM_INSTALL_ID, PR_PREVIEW_FORM_PORT_ID,
    PR_PREVIEW_FORM_START_ID,
};

const LOG_TAIL_LINES: usize = 40;
const LOG_LINE_CHARS: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewTarget {
    pub pull_request_id: String,
    pub revision: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PreviewSide {
    #[default]
    Head,
    Base,
}

const FILE_FIELDS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewField {
    Start,
    Install,
    Port,
    Environment,
    BackendAddress,
    BackendVariable,
}

impl PreviewField {
    pub const ALL: [Self; 6] = [
        Self::Start,
        Self::Install,
        Self::Port,
        Self::Environment,
        Self::BackendAddress,
        Self::BackendVariable,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Start => PR_PREVIEW_FORM_START_ID,
            Self::Install => PR_PREVIEW_FORM_INSTALL_ID,
            Self::Port => PR_PREVIEW_FORM_PORT_ID,
            Self::Environment => PR_PREVIEW_FORM_ENVIRONMENT_ID,
            Self::BackendAddress => PR_PREVIEW_FORM_BACKEND_ADDRESS_ID,
            Self::BackendVariable => PR_PREVIEW_FORM_BACKEND_VARIABLE_ID,
        }
    }

    pub fn label(self) -> ::texts::Text {
        match self {
            Self::Start => copy::PREVIEW_FIELD_START,
            Self::Install => copy::PREVIEW_FIELD_INSTALL,
            Self::Port => copy::PREVIEW_FIELD_PORT,
            Self::Environment => copy::PREVIEW_FIELD_ENVIRONMENT,
            Self::BackendAddress => copy::PREVIEW_FIELD_BACKEND_ADDRESS,
            Self::BackendVariable => copy::PREVIEW_FIELD_BACKEND_VARIABLE,
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Self::Start => copy::PREVIEW_FIELD_START_PLACEHOLDER.as_str(),
            Self::Install => copy::PREVIEW_FIELD_INSTALL_PLACEHOLDER.as_str(),
            Self::Port => symbols::PREVIEW_FIELD_PORT_PLACEHOLDER,
            Self::Environment => copy::PREVIEW_FIELD_ENVIRONMENT_PLACEHOLDER.as_str(),
            Self::BackendAddress => copy::PREVIEW_FIELD_BACKEND_ADDRESS_PLACEHOLDER.as_str(),
            Self::BackendVariable => copy::PREVIEW_FIELD_BACKEND_VARIABLE_PLACEHOLDER.as_str(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewForm {
    start: String,
    install: String,
    port: String,
    environment: String,
    backend_address: String,
    backend_variable: String,
    removes_comments: bool,
    recipe: Vec<String>,
    saved: Option<Box<PreviewForm>>,
}

fn recipe_lines(proposal: &PreviewProposal) -> Vec<String> {
    proposal.recipe.iter().flat_map(PreviewRecipe::summary).collect()
}

impl PreviewForm {
    fn new(proposal: &PreviewProposal, removes_comments: bool) -> Self {
        let names: Vec<&str> =
            proposal.requirements.iter().map(|requirement| requirement.name.as_str()).collect();
        let (backend_address, backend_variable) = match &proposal.backend {
            Some(held) => (held.address.clone(), held.variable.clone()),
            None => (String::new(), String::new()),
        };
        let mut form = Self {
            start: proposal.start.line(),
            install: proposal.install.line(),
            port: proposal.readiness.port.to_string(),
            environment: names.join(", "),
            backend_address,
            backend_variable,
            removes_comments,
            recipe: recipe_lines(proposal),
            saved: None,
        };
        form.saved = Some(Box::new(form.clone()));
        form
    }

    fn changed_from_saved(&self, fields: &[PreviewField]) -> bool {
        self.saved
            .as_ref()
            .is_some_and(|saved| fields.iter().any(|field| saved.text(*field) != self.text(*field)))
    }

    fn backend_edit(
        &self,
    ) -> std::result::Result<Option<Option<PreviewBackend>>, PreviewRejection> {
        if !self.changed_from_saved(&PreviewField::ALL[FILE_FIELDS..]) {
            return Ok(None);
        }
        let (address, variable) = (self.backend_address.trim(), self.backend_variable.trim());
        if address.is_empty() && variable.is_empty() {
            return Ok(Some(None));
        }
        PreviewBackend::parse(address, variable).map(|backend| Some(Some(backend)))
    }

    pub fn recipe(&self) -> &[String] {
        &self.recipe
    }

    pub fn removes_comments(&self) -> bool {
        self.removes_comments
    }

    pub fn text(&self, field: PreviewField) -> &str {
        match field {
            PreviewField::Start => &self.start,
            PreviewField::Install => &self.install,
            PreviewField::Port => &self.port,
            PreviewField::Environment => &self.environment,
            PreviewField::BackendAddress => &self.backend_address,
            PreviewField::BackendVariable => &self.backend_variable,
        }
    }

    fn set(&mut self, field: PreviewField, text: String) {
        match field {
            PreviewField::Start => self.start = text,
            PreviewField::Install => self.install = text,
            PreviewField::Port => self.port = text,
            PreviewField::Environment => self.environment = text,
            PreviewField::BackendAddress => self.backend_address = text,
            PreviewField::BackendVariable => self.backend_variable = text,
        }
    }

    fn edit(&self) -> std::result::Result<PreviewConfigurationEdit, PreviewRejection> {
        let backend = self.backend_edit()?;
        if backend.is_some() && !self.changed_from_saved(&PreviewField::ALL[..FILE_FIELDS]) {
            return Ok(PreviewConfigurationEdit { backend, ..PreviewConfigurationEdit::default() });
        }
        let names =
            self.environment.split(|character: char| character == ',' || character.is_whitespace());
        Ok(PreviewConfigurationEdit {
            install: Some(PreviewCommand::parse_line(&self.install)?),
            start: Some(PreviewCommand::parse_line(&self.start)?),
            port: Some(self.port.trim().parse().map_err(|_| PreviewRejection::InvalidPort)?),
            environment: Some(names.filter(|name| !name.is_empty()).map(str::to_owned).collect()),
            backend,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewAction {
    Inspect,
    Dismiss,
    Open(u64),
    Approve(PreviewApproval),
    FetchImages,
    Export,
    Configure,
    Setup(PreviewSetupAction),
    Edit(PreviewField, String),
    Save,
    CancelEdit,
    Start,
    Stop,
    UseCheckoutFile,
    OpenBrowser,
    Refresh,
    Close,
    Show,
    Navigate(WebViewNavigation),
    Locate(PreviewStep),
    Viewport(PreviewViewport),
    OpenRoute(String),
    AskInstallRuntime,
    InstallRuntime,
    CancelInstallRuntime,
}

#[derive(Debug, Clone, Default)]
pub struct PreviewPanelView {
    pub number: u64,
    pub notice: Option<&'static str>,
    pub blocked: Vec<&'static str>,
    pub can_install: bool,
    pub installing: bool,
    pub images_action: Option<&'static str>,
    pub fetching_images: bool,
    pub phase: Option<&'static str>,
    pub endpoint: Option<String>,
    pub commands: Vec<String>,
    pub unlisted_hosts: Vec<String>,
    pub logs: Vec<String>,
    pub dropped_log_bytes: u64,
    pub can_open: bool,
    pub approval: Option<PreviewApproval>,
    pub can_export: bool,
    pub can_configure: bool,
    pub can_start: bool,
    pub can_stop: bool,
    pub can_clean: bool,
    pub can_refresh: bool,
    pub can_close: bool,
    pub retry: bool,
    pub can_use_checkout: bool,
    pub can_browse: bool,
}

#[derive(Debug, Clone)]
enum PreviewBody {
    Opening,
    Unavailable(PreviewUnavailable),
    Open(Box<PreviewReviewState>),
}

pub fn unavailable_line(reason: PreviewUnavailable) -> ::texts::Text {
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
        PreviewUnavailable::GuestRuntime => copy::PREVIEW_UNAVAILABLE_GUEST_RUNTIME,
        PreviewUnavailable::GuestCommand => copy::PREVIEW_UNAVAILABLE_GUEST_COMMAND,
        PreviewUnavailable::Running => copy::PREVIEW_UNAVAILABLE_RUNNING,
        PreviewUnavailable::StartCommand => copy::PREVIEW_UNAVAILABLE_START_COMMAND,
        PreviewUnavailable::Storage => copy::PREVIEW_UNAVAILABLE_STORAGE,
        PreviewUnavailable::Kvm => copy::PREVIEW_PREFLIGHT_KVM,
        PreviewUnavailable::UserNamespaces => copy::PREVIEW_PREFLIGHT_USERNS,
        PreviewUnavailable::AppArmor => copy::PREVIEW_PREFLIGHT_APPARMOR,
        PreviewUnavailable::Entitlement => copy::PREVIEW_PREFLIGHT_ENTITLEMENT,
        PreviewUnavailable::ScratchDisk => copy::PREVIEW_PREFLIGHT_SCRATCH,
        PreviewUnavailable::GuestImage => copy::PREVIEW_PREFLIGHT_IMAGE,
        PreviewUnavailable::GuestImageInvalid => copy::PREVIEW_PREFLIGHT_IMAGE_INVALID,
        PreviewUnavailable::Sidecars => copy::PREVIEW_PREFLIGHT_SIDECARS,
        PreviewUnavailable::Isolation => copy::PREVIEW_PREFLIGHT_ISOLATION,
        PreviewUnavailable::Hypervisor => copy::PREVIEW_PREFLIGHT_HYPERVISOR,
        PreviewUnavailable::ServiceImages => copy::PREVIEW_UNAVAILABLE_SERVICE_IMAGES,
        PreviewUnavailable::ServiceGuestImage => copy::PREVIEW_UNAVAILABLE_SERVICE_GUEST_IMAGE,
        PreviewUnavailable::ServiceScriptImage => copy::PREVIEW_UNAVAILABLE_SERVICE_SCRIPT_IMAGE,
        PreviewUnavailable::ServiceMemory => copy::PREVIEW_UNAVAILABLE_SERVICE_MEMORY,
        PreviewUnavailable::ServicesRunning => copy::PREVIEW_UNAVAILABLE_SERVICES_RUNNING,
    }
}

pub fn preview_pair_refusal(reason: PreviewUnavailable) -> &'static str {
    match reason {
        PreviewUnavailable::Capacity => copy::PREVIEW_PAIR_CAPACITY.as_str(),
        reason => unavailable_line(reason).as_str(),
    }
}

fn phase_line(phase: PreviewPhase) -> ::texts::Text {
    match phase {
        PreviewPhase::Preparing => copy::PREVIEW_PHASE_PREPARING,
        PreviewPhase::BuildingServices => copy::PREVIEW_PHASE_BUILDING_SERVICES,
        PreviewPhase::Installing => copy::PREVIEW_PHASE_INSTALLING,
        PreviewPhase::Starting => copy::PREVIEW_PHASE_STARTING,
        PreviewPhase::Running => copy::PREVIEW_PHASE_RUNNING,
        PreviewPhase::Ready => copy::PREVIEW_PHASE_READY,
        PreviewPhase::Failed => copy::PREVIEW_PHASE_FAILED,
        PreviewPhase::Stopping => copy::PREVIEW_PHASE_STOPPING,
        PreviewPhase::Stopped => copy::PREVIEW_PHASE_STOPPED,
    }
}

fn failure_line(failure: PreviewFailure) -> ::texts::Text {
    match failure {
        PreviewFailure::Workspace => copy::PREVIEW_FAILURE_WORKSPACE,
        PreviewFailure::Install => copy::PREVIEW_FAILURE_INSTALL,
        PreviewFailure::Start => copy::PREVIEW_FAILURE_START,
        PreviewFailure::Readiness => copy::PREVIEW_FAILURE_READINESS,
        PreviewFailure::Guest => copy::PREVIEW_FAILURE_GUEST,
        PreviewFailure::Cleanup => copy::PREVIEW_FAILURE_CLEANUP,
        PreviewFailure::Unknown => copy::PREVIEW_FAILURE_UNKNOWN,
        PreviewFailure::TimeLimit => copy::PREVIEW_FAILURE_TIME_LIMIT,
        PreviewFailure::Service => copy::PREVIEW_FAILURE_SERVICE,
        PreviewFailure::Port => copy::PREVIEW_FAILURE_PORT,
    }
}

fn launchable(settings: &PreviewSettings) -> bool {
    settings.pending_approval().is_none() && settings.proposal.capabilities.browser
}

fn images_error(opened: &PreviewReviewState) -> Option<&Error> {
    opened.images.as_ref().and_then(|images| images.as_ref().err())
}

fn fetchable_images(opened: &PreviewReviewState) -> Option<&PreviewImagesState> {
    let approved = opened.settings.as_ref().is_some_and(|settings| {
        settings.pending_approval() != Some(PreviewApproval::Configuration)
    });
    opened.images.as_ref().and_then(|images| images.as_ref().ok()).filter(|_| approved)
}

fn startable(session: &PreviewSessionOutcome) -> bool {
    match session {
        PreviewSessionOutcome::Session(session) => {
            !session_active(session) && !cleanup_pending(session)
        }
        PreviewSessionOutcome::Absent | PreviewSessionOutcome::Unavailable(_) => true,
    }
}

fn session_of(session: &PreviewSessionOutcome) -> Option<&PreviewSession> {
    match session {
        PreviewSessionOutcome::Session(session) => Some(session),
        PreviewSessionOutcome::Absent | PreviewSessionOutcome::Unavailable(_) => None,
    }
}

fn live_session(session: &PreviewSessionOutcome) -> Option<&PreviewSession> {
    session_of(session).filter(|session| session_active(session))
}

fn stoppable(session: &PreviewSessionOutcome) -> Option<&PreviewSession> {
    session_of(session).filter(|session| session_active(session) || cleanup_pending(session))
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

pub fn preview_rejection_line(rejection: PreviewRejection) -> &'static str {
    match rejection {
        PreviewRejection::InvalidCommand => copy::PREVIEW_REJECTED_COMMAND.as_str(),
        PreviewRejection::InvalidPort => copy::PREVIEW_REJECTED_PORT.as_str(),
        PreviewRejection::InvalidRequirement => copy::PREVIEW_REJECTED_ENVIRONMENT.as_str(),
        PreviewRejection::InvalidConfiguration => copy::PREVIEW_REJECTED_FILE.as_str(),
        PreviewRejection::InvalidBackendAddress => copy::PREVIEW_REJECTED_BACKEND_ADDRESS.as_str(),
        PreviewRejection::InvalidBackendVariable => {
            copy::PREVIEW_REJECTED_BACKEND_VARIABLE.as_str()
        }
        PreviewRejection::UnknownStartCommand => copy::PREVIEW_UNAVAILABLE_START_COMMAND.as_str(),
        PreviewRejection::UnsupportedVersion => copy::PREVIEW_REJECTED_VERSION.as_str(),
        PreviewRejection::ConfigurationTooLarge => copy::PREVIEW_REJECTED_SIZE.as_str(),
        _ => copy::PREVIEW_EXPORT_REJECTED.as_str(),
    }
}

pub fn preview_edit_result(outcome: PreviewConfigurationOutcome) -> Result<()> {
    let reason = match outcome {
        PreviewConfigurationOutcome::Draft(_) => return Ok(()),
        PreviewConfigurationOutcome::Rejected(rejection) => preview_rejection_line(rejection),
        PreviewConfigurationOutcome::Unavailable(reason) => unavailable_line(reason).as_str(),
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
    form: Option<PreviewForm>,
    pub(super) setup: Option<PreviewSetupForm>,
    pub(super) busy: bool,
    starting: bool,
    watching: bool,
    sequence: u64,
    requested: Option<u64>,
    owned: Option<(PreviewIdentity, u64)>,
    abandoned: Vec<(PreviewIdentity, u64)>,
    fetching_images: bool,
    pub installing: bool,
}

impl PreviewModel {
    pub fn set_targets(&mut self, mut targets: HashMap<u64, PreviewTarget>) {
        if let Some(number) = self.number
            && let Some(held) = self.targets.remove(&number)
            && *targets.entry(number).or_insert_with(|| held.clone()) != held
        {
            self.close();
        }
        self.targets = targets;
    }

    pub fn target(&self, number: u64) -> Option<&PreviewTarget> {
        self.targets.get(&number)
    }

    pub fn close(&mut self) {
        self.body = None;
        self.abandoned.extend(self.owned.take());
        self.number = None;
        self.form = None;
        self.setup = None;
        self.busy = false;
        self.starting = false;
        self.watching = false;
        self.sequence += 1;
    }

    pub fn take_abandoned(&mut self) -> Vec<(PreviewIdentity, u64)> {
        std::mem::take(&mut self.abandoned)
    }

    pub fn number(&self) -> Option<u64> {
        self.number
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn previews(&self, number: u64) -> bool {
        self.number == Some(number)
    }

    pub fn shows(&self, number: u64) -> bool {
        self.previews(number) && self.opened().is_some()
    }

    pub fn request(&mut self, number: u64) {
        self.requested = Some(number);
    }

    pub fn take_requested(&mut self) -> Option<u64> {
        self.requested.take()
    }

    pub fn cancel_request(&mut self) {
        self.requested = None;
    }

    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    pub fn begin_open(&mut self, number: u64) -> std::result::Result<PreviewTarget, &'static str> {
        if self.busy {
            return Err(copy::PREVIEW_BUSY.as_str());
        }
        let target =
            self.target(number).cloned().ok_or(copy::REVIEW_PREVIEW_TARGET_MISSING.as_str())?;
        self.close();
        self.number = Some(number);
        self.body = Some(PreviewBody::Opening);
        self.busy = true;
        Ok(target)
    }

    pub fn apply_open(&mut self, sequence: u64, opened: PreviewReview) {
        if self.sequence != sequence {
            return;
        }
        self.busy = false;
        self.form = None;
        self.setup = None;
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
        self.starting = false;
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

    pub fn begin_images(&mut self) -> Option<(PreviewIdentity, PreviewImagesState)> {
        if self.fetching_images {
            return None;
        }
        let opened = self.idle_opened()?;
        let images = fetchable_images(opened)?;
        let request = (opened.identity.clone(), images.clone());
        self.fetching_images = true;
        Some(request)
    }

    pub fn apply_images(
        &mut self,
        identity: &PreviewIdentity,
        images: Option<Result<PreviewImagesState>>,
    ) {
        self.fetching_images = false;
        if let Some(PreviewBody::Open(opened)) = self.body.as_mut()
            && opened.identity == *identity
            && images.is_some()
        {
            opened.images = images;
        }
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

    fn configurable(&self) -> Option<&PreviewSettings> {
        let opened = self.idle_opened()?;
        opened.settings.as_ref().filter(|_| startable(&opened.session))
    }

    pub(super) fn configurable_identity(&self) -> Option<PreviewIdentity> {
        self.configurable()?;
        Some(self.idle_opened()?.identity.clone())
    }

    pub fn form(&self) -> Option<&PreviewForm> {
        self.form.as_ref()
    }

    pub fn begin_configure(&mut self) -> bool {
        let configurable = self.configurable().is_some();
        self.busy |= configurable;
        configurable
    }

    pub fn apply_form(&mut self, sequence: u64, removes_comments: bool) {
        if self.sequence != sequence {
            return;
        }
        self.busy = false;
        self.form = self
            .configurable()
            .map(|settings| PreviewForm::new(&settings.proposal, removes_comments));
    }

    pub fn edit_form(&mut self, field: PreviewField, text: String) {
        if let Some(form) = &mut self.form {
            form.set(field, text);
        }
    }

    pub fn cancel_form(&mut self) {
        self.form = None;
    }

    pub fn begin_save(
        &mut self,
    ) -> Option<std::result::Result<(PreviewIdentity, PreviewConfigurationEdit), PreviewRejection>>
    {
        let edit = self.form.as_ref()?.edit();
        let identity = self.configurable()?.identity.clone();
        self.busy = edit.is_ok();
        Some(edit.map(|edit| (identity, edit)))
    }

    pub fn configuration_origin(&self) -> Option<(&PreviewIdentity, &str)> {
        let opened = self.idle_opened()?;
        Some((&opened.identity, &opened.settings.as_ref()?.proposal_sha256))
    }

    pub fn configuration_target(&self) -> Option<(&PreviewIdentity, Option<&str>)> {
        let opened = self.idle_opened()?;
        let digest = opened.settings.as_ref().map(|settings| settings.proposal_sha256.as_str());
        startable(&opened.session).then_some((&opened.identity, digest))
    }

    pub fn begin_copy(&mut self) {
        self.busy = true;
    }

    pub fn begin_use_checkout(&mut self) -> Option<PreviewIdentity> {
        let opened = self.idle_opened().filter(|opened| startable(&opened.session))?;
        let identity = opened.checkout_offered.then(|| opened.identity.clone())?;
        self.busy = true;
        Some(identity)
    }

    pub fn begin_start(&mut self) -> Option<PreviewIdentity> {
        let request = self.startable_identity()?.clone();
        self.busy = true;
        self.starting = true;
        Some(request)
    }

    pub fn startable_identity(&self) -> Option<&PreviewIdentity> {
        self.pairable_identity()
            .filter(|_| self.opened().is_some_and(|opened| startable(&opened.session)))
    }

    pub fn pairable_identity(&self) -> Option<&PreviewIdentity> {
        let opened = self.idle_opened()?;
        let admitted = opened.settings.as_ref().is_some_and(launchable)
            && opened.preflight_error.is_none()
            && opened.preconditions.iter().all(|reason| reason.is_image())
            && (startable(&opened.session) || live_session(&opened.session).is_some());
        admitted.then_some(&opened.identity)
    }

    pub fn begin_pair_start(&mut self) {
        self.busy = true;
        self.starting = true;
    }

    pub fn begin_stop(&mut self) -> Option<(PreviewIdentity, u64)> {
        let opened = if self.starting { self.opened()? } else { self.idle_opened()? };
        let generation = stoppable(&opened.session)?.generation;
        let request = (opened.identity.clone(), generation);
        self.busy = true;
        Some(request)
    }

    pub fn begin_refresh(&mut self) -> Option<PreviewIdentity> {
        let identity = self.idle_opened().filter(|_| self.form.is_none())?.identity.clone();
        self.busy = true;
        Some(identity)
    }

    pub fn apply_launch(&mut self, sequence: u64, launch: PreviewLaunch) {
        let owned = launch.owned_session();
        if self.sequence != sequence {
            self.abandoned.extend(owned);
            return;
        }
        if owned.is_some() {
            self.owned = owned;
        }
        self.apply_session(sequence, launch.session);
    }

    pub fn apply_session(&mut self, sequence: u64, session: PreviewSessionOutcome) {
        if self.sequence != sequence {
            return;
        }
        self.busy = false;
        self.starting = false;
        if let Some(PreviewBody::Open(opened)) = self.body.as_mut() {
            opened.session = session;
        }
    }

    pub fn begin_watch(&mut self) -> Option<PreviewIdentity> {
        if self.watching || !self.watched(self.sequence) {
            return None;
        }
        let identity = self.opened()?.identity.clone();
        self.watching = true;
        Some(identity)
    }

    pub fn watched(&self, sequence: u64) -> bool {
        self.sequence == sequence
            && self
                .opened()
                .is_some_and(|opened| self.starting || live_session(&opened.session).is_some())
    }

    pub fn end_watch(&mut self, sequence: u64) {
        if self.sequence == sequence {
            self.watching = false;
        }
    }

    pub fn apply_poll(&mut self, sequence: u64, session: PreviewSessionOutcome) -> bool {
        let settled = !self.starting || session_of(&session).is_some();
        match self.body.as_mut() {
            Some(PreviewBody::Open(opened))
                if self.sequence == sequence && settled && opened.session != session =>
            {
                opened.session = session;
                true
            }
            _ => false,
        }
    }

    pub fn failed(&self) -> bool {
        self.opened()
            .and_then(|opened| session_of(&opened.session))
            .is_some_and(|session| session.phase == PreviewPhase::Failed)
    }

    pub fn live_page(&self) -> Option<(PreviewIdentity, u64)> {
        let opened = self.opened()?;
        opened.settings.as_ref().filter(|settings| launchable(settings))?;
        let session = session_of(&opened.session)?;
        matches!(session.phase, PreviewPhase::Running | PreviewPhase::Ready)
            .then(|| (session.identity.clone(), session.generation))
    }

    pub fn is_current(&self, sequence: u64) -> bool {
        self.sequence == sequence
    }

    pub fn unavailable_message(&self) -> Option<&'static str> {
        let opened = match self.body.as_ref()? {
            PreviewBody::Unavailable(reason) => return Some(unavailable_line(*reason).as_str()),
            PreviewBody::Open(opened) => opened,
            PreviewBody::Opening => return None,
        };
        let blocked = || {
            opened
                .preconditions
                .first()
                .copied()
                .map(|reason| unavailable_line(reason).as_str())
                .or(opened
                    .preflight_error
                    .as_ref()
                    .map(|_| copy::PREVIEW_PREFLIGHT_FAILED.as_str()))
                .or(images_error(opened).map(|_| copy::PREVIEW_IMAGES_UNREADABLE.as_str()))
        };
        match &opened.session {
            PreviewSessionOutcome::Unavailable(reason) => Some(unavailable_line(*reason).as_str()),
            PreviewSessionOutcome::Session(session) if session_active(session) => {
                session.failure.map(failure_line).map(|text| text.as_str())
            }
            PreviewSessionOutcome::Session(session) => {
                session.failure.map(failure_line).map(|text| text.as_str()).or_else(blocked)
            }
            PreviewSessionOutcome::Absent => blocked(),
        }
    }

    pub fn unavailable_details(&self) -> Vec<String> {
        let (Some(PreviewBody::Open(opened)), Some(shown)) =
            (self.body.as_ref(), self.unavailable_message())
        else {
            return Vec::new();
        };
        opened
            .preconditions
            .iter()
            .copied()
            .map(unavailable_line)
            .filter(|line| *line != shown)
            .map(|text| text.to_owned())
            .chain(opened.preflight_error.iter().map(ToString::to_string))
            .chain(images_error(opened).map(ToString::to_string))
            .collect()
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
        match body {
            PreviewBody::Open(opened) => self.fill_open(&mut view, opened),
            PreviewBody::Unavailable(reason) => {
                view.blocked.push(unavailable_line(*reason).as_str())
            }
            PreviewBody::Opening => {}
        }
        Some(view)
    }

    fn fill_open(&self, view: &mut PreviewPanelView, opened: &PreviewReviewState) {
        view.can_refresh = !self.busy;
        match opened.settings.as_ref() {
            None if opened.preconditions.iter().any(|reason| reason.is_image()) => {}
            None => view.notice = Some(copy::PREVIEW_NO_CONFIGURATION.as_str()),
            Some(settings) => {
                let proposal = &settings.proposal;
                view.commands = vec![
                    copy::preview_revision_line(&opened.identity.revision),
                    copy::preview_image_line(&proposal.image),
                    copy::preview_toolchain_line(&proposal.toolchain),
                    copy::preview_project_root_line(&proposal.project_root),
                    copy::preview_install_line(proposal.install.line()),
                    copy::preview_start_line(proposal.start.line()),
                    copy::preview_port_line(proposal.readiness.port),
                    copy::preview_ready_line(&proposal.readiness.route),
                ];
                let unlisted = proposal.unlisted_hosts();
                view.commands.extend(
                    proposal
                        .egress_hosts
                        .iter()
                        .filter(|host| !unlisted.contains(host))
                        .map(copy::preview_egress_line),
                );
                view.unlisted_hosts =
                    unlisted.iter().map(copy::preview_unlisted_host_line).collect();
                view.commands.extend(proposal.backend.as_ref().map(|backend| {
                    let (variable, address) = (&backend.variable, &backend.address);
                    copy::preview_backend_line(format_args!("{variable}={address}"))
                }));
                view.commands.extend(recipe_lines(proposal));
                if let Some(Ok(images)) = &opened.images {
                    view.commands.extend(images.summary());
                }
                view.images_action = fetchable_images(opened).map(|images| {
                    match (images.approved, images.complete()) {
                        (false, _) => copy::PREVIEW_IMAGES_ALLOW.as_str(),
                        (true, false) => copy::PREVIEW_IMAGES_DOWNLOAD.as_str(),
                        (true, true) => copy::PREVIEW_IMAGES_CHECK.as_str(),
                    }
                });
                view.fetching_images = self.fetching_images;
                view.commands.extend(proposal.requirements.iter().map(|requirement| {
                    match requirement.seed_data {
                        true => copy::preview_requirement_seeded_line(&requirement.name),
                        false => copy::preview_requirement_line(&requirement.name),
                    }
                }));
                let pending = settings.pending_approval();
                view.approval = pending.filter(|_| !self.busy);
                view.can_export = !self.busy && pending.is_none();
                view.can_configure = self.configurable().is_some();
                view.can_start = self.startable_identity().is_some();
                let used = opened.foreign_commands;
                if used {
                    view.commands.push(copy::PREVIEW_CHECKOUT_COMMANDS.to_owned());
                }
                view.notice = match pending {
                    Some(PreviewApproval::Configuration) if used => {
                        Some(copy::PREVIEW_CHECKOUT_APPROVAL_REQUIRED.as_str())
                    }
                    Some(PreviewApproval::Configuration) => {
                        Some(copy::PREVIEW_APPROVAL_REQUIRED.as_str())
                    }
                    Some(PreviewApproval::Hosts) => Some(copy::PREVIEW_HOSTS_REQUIRED.as_str()),
                    None if launchable(settings) => None,
                    None => Some(copy::PREVIEW_BROWSER_REQUIRED.as_str()),
                };
            }
        }
        if !session_of(&opened.session).is_some_and(session_active) {
            view.blocked = opened
                .preconditions
                .iter()
                .map(|reason| unavailable_line(*reason).as_str())
                .collect();
            if let PreviewSessionOutcome::Unavailable(reason) = &opened.session
                && !view.blocked.contains(&unavailable_line(*reason).as_str())
            {
                view.blocked.push(unavailable_line(*reason).as_str());
            }
            let failed =
                opened.preflight_error.as_ref().map(|_| copy::PREVIEW_PREFLIGHT_FAILED.as_str());
            view.blocked.extend(failed);
            view.can_install =
                !self.busy && opened.preconditions.iter().any(|reason| reason.is_image());
            view.installing = self.installing;
        }
        view.can_use_checkout = !self.busy && opened.checkout_offered && startable(&opened.session);
        view.can_browse = cfg!(target_os = "linux") && !self.busy && self.live_page().is_some();
        if let Some(session) = session_of(&opened.session) {
            view.can_stop = (!self.busy || self.starting) && session_active(session);
            view.can_clean = !self.busy && !session_active(session) && cleanup_pending(session);
            view.phase = Some(phase_line(session.phase).as_str());
            view.endpoint = session.endpoint.clone();
            view.logs = log_tail(session);
            view.dropped_log_bytes = session.dropped_log_bytes;
            view.retry = session.phase == PreviewPhase::Failed;
        }
    }
}
