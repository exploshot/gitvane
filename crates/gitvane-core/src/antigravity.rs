use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use agents::microvm::backend::{
    ANTIGRAVITY_ACCOUNT_DISK_BYTES, AntigravityDisks, GuestLayerDisk, HOST_PROGRAM_DISK_NAME,
};
use agents::microvm::session::GuestTaskResult;
use agents::{GuestTask, WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile};
pub use providers::antigravity::{ANTIGRAVITY_ACCESS_URL, ANTIGRAVITY_TERMS_URL};
use serde::Serialize;
use shared_errors::{
    AgentToolingRejection, Error, HostProgramKind, MicroVmRefusal, MicroVmStage, Result,
};
use shared_types::account_registry::{AccountId, AccountToolKind};
use shared_types::host_program::antigravity_pin;
use shared_types::microvm::{GuestExit, SessionEvent};
use shared_types::text_safety::needs_escape;
use store::SqlStore;
use store::account_disk::{AccountDisk, FIRST_SIGN_IN, signed_in};
use store::host_program::{host_program, verified_host_program};
use tokio::sync::{mpsc, oneshot, watch};
use workspace_runtime::agent_run_microvm::{AccountSession, MicroVmBundle, keep_first};
use workspace_runtime::guest_layers::{
    ANTIGRAVITY_LAYER_NAME, fetch, host_architecture, layer_installed, require_antigravity_tunnel,
    verified_layer_disk,
};
use workspace_runtime::operational_settings::{app_settings, update_app_settings};

use crate::agent_run_egress::ProviderSessionGateway;
use crate::agent_run_setup::discover_packaged_resource_directory;
use crate::model_providers::shown_words;

pub const ANTIGRAVITY_TERMS_NOTE: &str = "Google's terms apply. Use only your own account; \
    GitVane does not belong to Google. Google may use the data to improve its products.";
const PROGRAM: &str = "/bin/agy";
const LOGIN_ARGUMENTS: [&str; 2] = ["login", "--no-browser"];
const STATUS_ARGUMENTS: [&str; 2] = ["login", "--status"];
const SUCCESS_CODE: i32 = 0;
const LOGIN_TIMEOUT: Duration = Duration::from_secs(900);
pub const SIGN_IN_STEP_LIMIT: Duration = Duration::from_secs(60);
pub const SIGN_IN_MACHINE_LIMIT: Duration = Duration::from_secs(120);
pub const SIGN_IN_CODE_WAIT: Duration = Duration::from_secs(300);
const PLAN_PROMPT: &str = "Enter plan number (1-";
const ONLY_PLAN: &[u8] = b"1\n";
const PLAN_LIMIT: usize = 32;
const PLAN_NAME_LIMIT: usize = 160;
const NOTHING_STORED: &str = "not signed in";
const SIGN_IN_NOT_STORED: &str = "Google accepted the code, but the sign-in could not be stored";
const SIGN_IN_NOT_CHECKED: &str = "Google accepted the code, but the sign-in could not be checked";
const PROGRAM_GAVE_UP: &str = "login timed out";
const CODE_OVERDUE: &str = "Google's code did not arrive within 5 minutes";
const CODE_NOT_ACCEPTED_BY_GOOGLE: &str = "invalid_grant";
const CODE_REFUSED: &str = "Google did not accept the code";
const MACHINE_OVERDUE: &str = "the virtual machine did not start within 120 seconds";
const ADDRESS_OVERDUE: &str = "agy login gave no address of Google within 60 seconds";
const STATUS_TIMEOUT: Duration = Duration::from_secs(60);
const TASK_GRACE: Duration = Duration::from_secs(5);
const TASK_OUTPUT_UPDATES: usize = 256;
const OUTPUT_LIMIT: usize = 65_536;
const CODE_LIMIT: usize = 4_096;
const SIGN_IN_ORIGIN: &str = "https://accounts.google.com/";
const SIGN_IN_HOST: &str = "accounts.google.com";
const SIGN_IN_PATH: &str = "/o/oauth2/";
const SHOWN_LINES: usize = 3;
const ESCAPE: char = '\u{1b}';
const ESCAPE_SEQUENCE_OPENING: char = '[';
const ADDRESS_MARKER: char = '@';
const SIGN_IN_STEP: &str = "agy login";
const STATUS_STEP: &str = "agy login --status";
const SESSION_CLOSED: &str = "the virtual machine closed before agy login finished";
const SIGN_IN_CODE_INVALID: &str = "paste the code that Google shows after you sign in";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AntigravityAvailability {
    Ready,
    DownloadRequired,
    LauncherRequired,
}

fn program_installed(data_dir: &Path) -> Result<bool> {
    Ok(host_program(data_dir, &antigravity_pin(host_architecture()?))?.is_some())
}

fn program_missing() -> MicroVmRefusal {
    MicroVmRefusal::ProgramMissing { program: HostProgramKind::Antigravity }
}

pub fn availability(data_dir: &Path) -> Result<AntigravityAvailability> {
    Ok(if !program_installed(data_dir)? {
        AntigravityAvailability::DownloadRequired
    } else if !layer_installed(data_dir, ANTIGRAVITY_LAYER_NAME)? {
        AntigravityAvailability::LauncherRequired
    } else {
        AntigravityAvailability::Ready
    })
}

pub fn terms_confirmed(store: &SqlStore) -> Result<bool> {
    Ok(app_settings(store)?.antigravity_terms_confirmed)
}

pub fn confirm_terms(store: &SqlStore) -> Result<()> {
    update_app_settings(store, |settings| {
        settings.antigravity_terms_confirmed = true;
        Ok(())
    })
    .map(drop)
}

pub(crate) fn require_ready(data_dir: &Path) -> Result<()> {
    if program_installed(data_dir)? {
        return Ok(());
    }
    Err(refused(program_missing()))
}

pub async fn download(store: Arc<SqlStore>, data_dir: &Path) -> Result<()> {
    let fetcher = crate::guest_layers::fetcher(store)?;
    if !program_installed(data_dir)? {
        fetcher
            .download_program(data_dir, antigravity_pin(host_architecture()?))
            .await
            .map(drop)?;
    }
    fetch(data_dir, ANTIGRAVITY_LAYER_NAME, &fetcher).await.map(drop)
}

pub(crate) async fn require_tunnel(data_dir: &Path, check: fn(&Path) -> Result<()>) -> Result<()> {
    let data_dir = data_dir.to_path_buf();
    tokio::task::spawn_blocking(move || check(&data_dir))
        .await
        .map_err(|_| Error::ModelProviderLoginFailed)?
}

pub(crate) async fn run_disks(data_dir: &Path, profile: &Path) -> Result<AntigravityDisks> {
    let (data_dir, profile) = (data_dir.to_path_buf(), profile.to_path_buf());
    tokio::task::spawn_blocking(move || {
        if !signed_in(&profile, AccountToolKind::Antigravity, FIRST_SIGN_IN)? {
            return Err(Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable });
        }
        let disk = Arc::new(lease_account_disk(&profile)?);
        require_antigravity_tunnel(&data_dir)?;
        account_disks(&data_dir, &disk)
    })
    .await
    .map_err(|_| Error::ModelProviderLoginFailed)?
}

fn account_disks(data_dir: &Path, account: &Arc<AccountDisk>) -> Result<AntigravityDisks> {
    let program = verified_host_program(data_dir, &antigravity_pin(host_architecture()?))?
        .ok_or_else(|| refused(program_missing()))?;
    Ok(AntigravityDisks {
        program: GuestLayerDisk::new(
            HOST_PROGRAM_DISK_NAME.to_owned(),
            program.path,
            program.sha256,
            program.bytes,
        ),
        account: account.path().to_path_buf(),
        lease: Arc::<AccountDisk>::clone(account),
    })
}

pub(crate) fn account_disk(profile: &Path) -> Result<Option<AccountDisk>> {
    if !profile.exists() {
        return Ok(None);
    }
    lease_account_disk(profile).map(Some)
}

fn lease_account_disk(profile: &Path) -> Result<AccountDisk> {
    AccountDisk::lease(
        profile,
        AccountToolKind::Antigravity,
        FIRST_SIGN_IN,
        ANTIGRAVITY_ACCOUNT_DISK_BYTES,
    )
}

pub async fn sign_out(
    store: Arc<SqlStore>,
    profile_root: &Path,
    account: &AccountId,
) -> Result<()> {
    let profile_root = profile_root.to_path_buf();
    let account = account.clone();
    tokio::task::spawn_blocking(move || {
        let (registry, _) = store.load_configured_account_registry_revision()?;
        let profile = registry
            .accounts()
            .iter()
            .find(|profile| profile.id == account && profile.tool == AccountToolKind::Antigravity)
            .ok_or(Error::ModelProviderLoginFailed)?;
        match account_disk(&profile_root.join(profile.directory_name()))? {
            Some(disk) => disk.delete(),
            None => Ok(()),
        }
    })
    .await
    .map_err(|_| Error::ModelProviderLoginFailed)?
}

pub fn checked_code(code: &str) -> Result<String> {
    let code = code.trim();
    if code.is_empty()
        || code.len() > CODE_LIMIT
        || !code.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(Error::Validation { reason: SIGN_IN_CODE_INVALID.to_owned() });
    }
    Ok(format!("{code}\n"))
}

pub fn sign_in_url(output: &str) -> Option<String> {
    let link = &output[output.find(SIGN_IN_ORIGIN)?..];
    let end = link.find(|character: char| {
        !character.is_ascii_graphic() || matches!(character, '"' | '\'' | '<' | '>')
    })?;
    let url = url::Url::parse(&link[..end]).ok()?;
    (url.host_str() == Some(SIGN_IN_HOST)
        && url.path().starts_with(SIGN_IN_PATH)
        && url.username().is_empty()
        && url.port().is_none())
    .then(|| url.into())
}

fn without_escapes(text: &str) -> String {
    let mut characters = text.chars().peekable();
    let mut kept = String::with_capacity(text.len());
    while let Some(character) = characters.next() {
        if character != ESCAPE {
            if !character.is_control() || character.is_whitespace() {
                kept.push(character);
            }
        } else if characters.next_if_eq(&ESCAPE_SEQUENCE_OPENING).is_some() {
            characters.by_ref().find(char::is_ascii_alphabetic);
        }
    }
    kept
}

fn without_private_words(line: &str, pasted: &[String]) -> String {
    line.split_whitespace()
        .filter(|word| {
            !word.contains(SIGN_IN_HOST)
                && !word.contains(ADDRESS_MARKER)
                && !pasted.iter().any(|code| word.contains(code.as_str()))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn program_refusal(ended: &str, output: &str, pasted: &[String]) -> Error {
    let plain = [(PROGRAM_GAVE_UP, CODE_OVERDUE), (CODE_NOT_ACCEPTED_BY_GOOGLE, CODE_REFUSED)];
    if let Some((_, detail)) = plain.into_iter().find(|(marker, _)| output.contains(marker)) {
        return Error::ModelProviderLoginRejected { detail: detail.to_owned() };
    }
    let mut lines: Vec<String> = without_escapes(output)
        .lines()
        .rev()
        .map(|line| shown_words(&without_private_words(line, pasted)))
        .filter(|line| !line.is_empty())
        .take(SHOWN_LINES)
        .collect();
    lines.reverse();
    let detail =
        if lines.is_empty() { ended.to_owned() } else { format!("{ended}: {}", lines.join(" | ")) };
    Error::ModelProviderLoginRejected { detail }
}

fn exit_refusal(step: &str, outcome: &GuestExit, output: &str, pasted: &[String]) -> Error {
    tracing::warn!(step, ?outcome, "the Antigravity sign-in ended");
    let ended = match outcome {
        GuestExit::Code { code } => format!("ended with exit code {code}"),
        GuestExit::Signal { signal } => format!("was stopped by signal {signal}"),
        GuestExit::Refused { .. } => "was refused by the virtual machine".to_owned(),
        GuestExit::SubscriptionRefreshFailed => "lost its subscription sign-in".to_owned(),
        GuestExit::ModelKeyRefused { .. } => "had its model key refused".to_owned(),
        GuestExit::Failed { .. } => "failed with the virtual machine".to_owned(),
        GuestExit::HostRejected { .. } => "was stopped by this computer".to_owned(),
        GuestExit::Lost => "lost the connection to the virtual machine".to_owned(),
    };
    program_refusal(&format!("{step} {ended}"), output, pasted)
}

pub fn offered_plans(output: &str) -> Option<Vec<String>> {
    let plain = without_escapes(output);
    let (listed, question) = plain.rsplit_once(PLAN_PROMPT)?;
    let count: usize = question.split_once(',')?.0.parse().ok()?;
    (1..=PLAN_LIMIT)
        .contains(&count)
        .then(|| (1..=count).map(|number| plan_name(listed, number)).collect())
}

fn plan_name(listed: &str, number: usize) -> String {
    let marker = format!("{number}. ");
    listed
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix(&marker))
        .into_iter()
        .flat_map(|name| name.trim().chars())
        .filter(|character| !needs_escape(*character))
        .take(PLAN_NAME_LIMIT)
        .collect()
}

pub fn status_refusal(exit_code: i32, said: &str, pasted: &[String]) -> Error {
    tracing::warn!(step = STATUS_STEP, exit_code, "the Antigravity sign-in ended");
    if said.contains(NOTHING_STORED) {
        return Error::ModelProviderLoginRejected { detail: SIGN_IN_NOT_STORED.to_owned() };
    }
    program_refusal(SIGN_IN_NOT_CHECKED, said, pasted)
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SignInStep {
    GuestImage,
    VirtualMachine,
    Address,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SignInNotice {
    Step(SignInStep),
    Address(String),
    Plans(Vec<String>),
}

pub async fn cancelled(cancel: &mut watch::Receiver<bool>) -> Result<()> {
    cancel.wait_for(|asked| *asked).await.map(drop).map_err(|_| Error::ModelProviderLoginFailed)
}

pub async fn started_in_time<T, Discarded>(
    cancel: &mut watch::Receiver<bool>,
    start: impl Future<Output = Result<T>> + Send + 'static,
    discard: impl FnOnce(T) -> Discarded + Send + 'static,
) -> Result<Option<T>>
where
    T: Send + 'static,
    Discarded: Future<Output = ()> + Send + 'static,
{
    let (answer, answered) = oneshot::channel();
    tokio::spawn(async move {
        if let Err(Ok(late)) = answer.send(start.await) {
            discard(late).await;
        }
    });
    tokio::select! {
        biased;
        result = answered => result.map_err(|_| Error::ModelProviderLoginFailed)?.map(Some),
        asked = cancelled(cancel) => asked.map(|()| None),
        () = tokio::time::sleep(SIGN_IN_MACHINE_LIMIT) => {
            Err(program_refusal(MACHINE_OVERDUE, "", &[]))
        }
    }
}

pub(crate) struct SignInControls {
    pub codes: mpsc::Receiver<String>,
    pub cancel: watch::Receiver<bool>,
}

pub(crate) struct SignIn {
    store: Arc<SqlStore>,
    data_dir: PathBuf,
    account: AccountId,
    launcher: GuestLayerDisk,
    disk: Arc<AccountDisk>,
}

impl SignIn {
    pub(crate) async fn prepare(
        store: Arc<SqlStore>,
        data_dir: &Path,
        profile: &Path,
        account: AccountId,
    ) -> Result<Self> {
        let fetcher = crate::guest_layers::fetcher(Arc::clone(&store))?;
        fetch(data_dir, ANTIGRAVITY_LAYER_NAME, &fetcher).await?;
        require_tunnel(data_dir, require_antigravity_tunnel).await?;
        let launcher = verified_layer_disk(data_dir, ANTIGRAVITY_LAYER_NAME).await?;
        let disk = AccountDisk::lease_sign_in(
            profile,
            AccountToolKind::Antigravity,
            FIRST_SIGN_IN,
            ANTIGRAVITY_ACCOUNT_DISK_BYTES,
        )?;
        Ok(Self {
            store,
            data_dir: data_dir.to_path_buf(),
            account,
            launcher,
            disk: Arc::new(disk),
        })
    }

    pub(crate) async fn run(
        &self,
        controls: SignInControls,
        announce: impl Fn(SignInNotice) -> Result<()>,
    ) -> Result<bool> {
        let signed_in = self.attempt(controls, announce).await;
        if matches!(signed_in, Ok(true)) {
            return signed_in;
        }
        keep_first(signed_in, self.disk.discard_attempt())
    }

    async fn attempt(
        &self,
        mut controls: SignInControls,
        announce: impl Fn(SignInNotice) -> Result<()>,
    ) -> Result<bool> {
        announce(SignInNotice::Step(SignInStep::VirtualMachine))?;
        let Some(mut session) = self.open(&mut controls.cancel).await? else {
            return Ok(false);
        };
        announce(SignInNotice::Step(SignInStep::Address))?;
        let mut pasted = Vec::new();
        let login = log_in(&mut session, &mut controls, announce, &mut pasted).await;
        let stopped = session.finish(matches!(login, Ok(true))).await;
        if !keep_first(login, stopped)? {
            return Ok(false);
        }
        let Some(session) = self.open(&mut controls.cancel).await? else {
            return Ok(false);
        };
        let status = tokio::select! {
            biased;
            asked = cancelled(&mut controls.cancel) => asked.map(|()| None),
            status = check_status(&session) => status.map(Some),
        };
        let stopped = session.finish(status.is_ok()).await;
        let checked = match status {
            Ok(None) => Ok(false),
            Ok(Some(status)) if status.exit_code == SUCCESS_CODE => Ok(true),
            Ok(Some(status)) => {
                let said = [status.stdout, status.stderr].concat();
                let said = String::from_utf8_lossy(&said);
                Err(status_refusal(status.exit_code, &said, &pasted))
            }
            Err(error) => Err(error),
        };
        if !keep_first(checked, stopped)? || *controls.cancel.borrow() {
            return Ok(false);
        }
        self.disk.record_sign_in()?;
        Ok(true)
    }

    async fn open(&self, cancel: &mut watch::Receiver<bool>) -> Result<Option<AccountSession>> {
        let start = open_session(
            Arc::clone(&self.store),
            self.data_dir.clone(),
            self.account.clone(),
            self.launcher.clone(),
            Arc::clone(&self.disk),
        );
        started_in_time(cancel, start, |late: AccountSession| async move {
            if let Err(error) = late.finish(false).await {
                tracing::warn!(%error, "the abandoned sign-in machine did not stop");
            }
        })
        .await
    }
}

async fn open_session(
    store: Arc<SqlStore>,
    data_dir: PathBuf,
    account: AccountId,
    launcher: GuestLayerDisk,
    disk: Arc<AccountDisk>,
) -> Result<AccountSession> {
    let resources = discover_packaged_resource_directory()?
        .ok_or_else(|| refused(MicroVmRefusal::MissingGuestImage))?;
    let disks = account_disks(&data_dir, &disk)?;
    let bundle = tokio::task::spawn_blocking(move || {
        MicroVmBundle::locate_for_user_layer_build(&resources, &data_dir)
    })
    .await
    .map_err(|_| Error::ModelProviderLoginFailed)??;
    let gateway =
        Arc::new(ProviderSessionGateway::configured(Arc::clone(&store)).for_antigravity_sign_in());
    bundle.open_account_session(store, gateway, account, launcher, disks).await
}

async fn log_in(
    session: &mut AccountSession,
    controls: &mut SignInControls,
    announce: impl Fn(SignInNotice) -> Result<()>,
    pasted: &mut Vec<String>,
) -> Result<bool> {
    let overdue = tokio::time::sleep(SIGN_IN_STEP_LIMIT);
    tokio::pin!(overdue);
    let login = task(LOGIN_ARGUMENTS, LOGIN_TIMEOUT)?;
    tokio::select! {
        launched = session.session.launch_guest_task(&login) => launched?,
        asked = cancelled(&mut controls.cancel) => return asked.map(|()| false),
        () = &mut overdue => return Err(program_refusal(ADDRESS_OVERDUE, "", pasted)),
    }
    let mut output = String::new();
    let mut announced = false;
    let mut plans_asked = false;
    let mut choosing = false;
    loop {
        tokio::select! {
            event = session.events.recv() => match event {
                Some(SessionEvent::Stdout { bytes, .. } | SessionEvent::Stderr { bytes, .. }) => {
                    let bytes = bytes.as_slice();
                    let kept = bytes.len().min(OUTPUT_LIMIT.saturating_sub(output.len()));
                    output.push_str(&String::from_utf8_lossy(&bytes[..kept]));
                    if !announced && let Some(url) = sign_in_url(&output) {
                        announce(SignInNotice::Address(url))?;
                        announced = true;
                    }
                    if !plans_asked && let Some(plans) = offered_plans(&output) {
                        plans_asked = true;
                        if plans.len() == 1 {
                            session.session.write_stdin(ONLY_PLAN).await?;
                        } else {
                            choosing = true;
                            announce(SignInNotice::Plans(plans))?;
                        }
                    }
                }
                Some(SessionEvent::Exited { outcome, .. }) => {
                    return match outcome {
                        GuestExit::Code { code: SUCCESS_CODE } => Ok(true),
                        other => Err(exit_refusal(SIGN_IN_STEP, &other, &output, pasted)),
                    };
                }
                Some(_) => {}
                None => {
                    return Err(program_refusal(SESSION_CLOSED, &output, pasted));
                }
            },
            Some(code) = controls.codes.recv() => {
                if !choosing {
                    pasted.push(code.trim().to_owned());
                }
                session.session.write_stdin(code.as_bytes()).await?;
            }
            asked = cancelled(&mut controls.cancel) => return asked.map(|()| false),
            () = &mut overdue, if !announced => {
                return Err(program_refusal(ADDRESS_OVERDUE, &output, pasted));
            }
        }
    }
}

async fn check_status(session: &AccountSession) -> Result<GuestTaskResult> {
    session.session.run_guest_task(&task(STATUS_ARGUMENTS, STATUS_TIMEOUT)?).await
}

fn task(arguments: [&str; 2], max_runtime: Duration) -> Result<GuestTask> {
    let invalid = || refused(MicroVmRefusal::InvalidGuestProtocol);
    let profile = WorkerProcessProfile::new(
        PathBuf::from(PROGRAM),
        arguments.map(OsString::from).to_vec(),
        Vec::new(),
    )
    .map_err(|_| invalid())?;
    GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(profile),
        input: None,
        limits: WorkerProcessLimits {
            max_runtime,
            termination_grace: TASK_GRACE,
            drain_deadline: TASK_GRACE,
            output_updates: TASK_OUTPUT_UPDATES,
        },
    })
    .map_err(|_| invalid())
}

fn refused(reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Artifact, reason }
}
