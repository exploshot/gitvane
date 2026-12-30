use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use agents::microvm::backend::{ACCOUNT_DISK_BYTES, GuestLayerDisk};
use agents::microvm::session::GuestTaskResult;
use agents::{GuestTask, WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile};
use serde::Serialize;
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::microvm::{GuestExit, SessionEvent};
use shared_types::text_safety::needs_escape;
use store::SqlStore;
use store::account_disk::{AccountDisk, renewal_number, stored_numbers, unused_number};
use tokio::sync::{mpsc, oneshot, watch};
use workspace_runtime::agent_run_microvm::{AccountSession, MicroVmBundle, keep_first};
use workspace_runtime::agent_runs::run_name;
use workspace_runtime::guest_layers::{
    ANTIGRAVITY_LAYER_NAME, CLAUDE_CODE_LAYER_NAME, CODEX_LAYER_NAME, fetch, verified_layer_disk,
};
use workspace_runtime::vm_sign_ins::account_disks;

use crate::agent_run_egress::ProviderSessionGateway;
use crate::agent_run_setup::discover_packaged_resource_directory;
use crate::model_providers::{shown_words, tool_label};

const SIGN_IN_RUN_NAME_LEAD: &str = "Sign-in";
const SUCCESS_CODE: i32 = 0;
const LOGIN_TIMEOUT: Duration = Duration::from_secs(900);
pub const SIGN_IN_STEP_LIMIT: Duration = Duration::from_secs(60);
pub const SIGN_IN_MACHINE_LIMIT: Duration = Duration::from_secs(120);
pub const SIGN_IN_CODE_WAIT: Duration = Duration::from_secs(300);
const PLAN_PROMPT: &str = "Enter plan number (1-";
const ONLY_PLAN: &[u8] = b"1\n";
const PLAN_LIMIT: usize = 32;
const PLAN_NAME_LIMIT: usize = 160;
const PROGRAM_GAVE_UP: &str = "login timed out";
const CODE_OVERDUE: &str = "Google's code did not arrive within 5 minutes";
const CODE_NOT_ACCEPTED_BY_GOOGLE: &str = "invalid_grant";
const CODE_REFUSED: &str = "Google did not accept the code";
const MACHINE_OVERDUE: &str = "the virtual machine did not start within 120 seconds";
const STATUS_TIMEOUT: Duration = Duration::from_secs(60);
const TASK_GRACE: Duration = Duration::from_secs(5);
const TASK_OUTPUT_UPDATES: usize = 256;
const OUTPUT_LIMIT: usize = 65_536;
const ADDRESS_SCHEME: &str = "https://";
const SHOWN_LINES: usize = 3;
const ESCAPE: char = '\u{1b}';
const ESCAPE_SEQUENCE_OPENING: char = '[';
const ADDRESS_MARKER: char = '@';
const DEVICE_CODE_SEPARATOR: char = '-';
const DEVICE_CODE_PART: std::ops::RangeInclusive<usize> = 4..=8;
const SESSION_CLOSED: &str = "the virtual machine closed before the sign-in finished";
const SIGN_IN_CODE_INVALID: &str = "paste the code that the page shows after you sign in";
const OLD_COPY: &str = ".gitvane-auth.json";
const OLD_COPIES: [&str; 5] =
    [OLD_COPY, ".gitvane-auth.lock", ".gitvane-staging-", ".gitvane-quarantine-", ".credential-"];
const SIGN_INS_FULL: &str = "this account already has the largest number of sign-ins";

struct SignInTool {
    vendor: &'static str,
    layer: &'static str,
    program: &'static str,
    login: &'static [&'static str],
    status: &'static [&'static str],
    pages: &'static [(&'static str, &'static str)],
    code_limit: usize,
    nothing_stored: &'static str,
}

const CLAUDE_CODE: SignInTool = SignInTool {
    vendor: "Anthropic",
    layer: CLAUDE_CODE_LAYER_NAME,
    program: "/bin/claude",
    login: &["auth", "login"],
    status: &["auth", "status"],
    pages: &[("claude.com", "/cai/oauth/authorize"), ("claude.ai", "/oauth/authorize")],
    code_limit: 1_024,
    nothing_stored: "\"loggedIn\": false",
};
const CODEX: SignInTool = SignInTool {
    vendor: "OpenAI",
    layer: CODEX_LAYER_NAME,
    program: "/bin/codex",
    login: &["login", "--device-auth"],
    status: &["login", "status"],
    pages: &[("auth.openai.com", "/codex/device")],
    code_limit: 0,
    nothing_stored: "Not logged in",
};
const ANTIGRAVITY: SignInTool = SignInTool {
    vendor: "Google",
    layer: ANTIGRAVITY_LAYER_NAME,
    program: "/bin/agy",
    login: &["login", "--no-browser"],
    status: &["login", "--status"],
    pages: &[("accounts.google.com", "/o/oauth2/")],
    code_limit: 4_096,
    nothing_stored: "not signed in",
};

impl SignInTool {
    const fn of(tool: AccountToolKind) -> &'static Self {
        match tool {
            AccountToolKind::ClaudeCode => &CLAUDE_CODE,
            AccountToolKind::Codex => &CODEX,
            AccountToolKind::Antigravity => &ANTIGRAVITY,
        }
    }

    fn step(&self, arguments: &[&str]) -> String {
        format!("{} {}", self.program.trim_start_matches("/bin/"), arguments.join(" "))
    }

    fn address_overdue(&self) -> String {
        format!(
            "{} gave no address of {} within {} seconds",
            self.step(self.login),
            self.vendor,
            SIGN_IN_STEP_LIMIT.as_secs()
        )
    }

    fn page(&self, address: &str) -> Option<String> {
        let url = url::Url::parse(address).ok()?;
        let known = self.pages.iter().any(|(host, path)| {
            url.host_str() == Some(*host)
                && (url.path() == *path || (path.ends_with('/') && url.path().starts_with(path)))
        });
        (known && url.username().is_empty() && url.password().is_none() && url.port().is_none())
            .then(|| url.into())
    }
}

pub const fn takes_pasted_code(tool: AccountToolKind) -> bool {
    SignInTool::of(tool).code_limit > 0
}

pub fn checked_code(tool: AccountToolKind, code: &str) -> Result<String> {
    let code = code.trim();
    if code.is_empty()
        || code.len() > SignInTool::of(tool).code_limit
        || !code.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(Error::Validation { reason: SIGN_IN_CODE_INVALID.to_owned() });
    }
    Ok(format!("{code}\n"))
}

pub fn sign_in_url(tool: AccountToolKind, output: &str) -> Option<String> {
    output.match_indices(ADDRESS_SCHEME).find_map(|(start, _)| {
        let link = &output[start..];
        let end = link.find(|character: char| {
            !character.is_ascii_graphic() || matches!(character, '"' | '\'' | '<' | '>')
        })?;
        SignInTool::of(tool).page(&link[..end])
    })
}

pub fn device_code(output: &str) -> Option<String> {
    let (_, shown) = output.split_once(ADDRESS_SCHEME)?;
    let plain = without_escapes(shown);
    let (complete, _) = plain.rsplit_once('\n')?;
    complete.lines().map(str::trim).find(|line| is_device_code(line)).map(str::to_owned)
}

fn is_device_code(line: &str) -> bool {
    line.split_once(DEVICE_CODE_SEPARATOR).is_some_and(|parts| {
        [parts.0, parts.1].iter().all(|part| {
            DEVICE_CODE_PART.contains(&part.len())
                && part.bytes().all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        })
    })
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

fn without_private_words(tool: &SignInTool, line: &str, pasted: &[String]) -> String {
    line.split_whitespace()
        .filter(|word| {
            !tool.pages.iter().any(|(host, _)| word.contains(host))
                && !word.contains(ADDRESS_MARKER)
                && !pasted.iter().any(|code| word.contains(code.as_str()))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn program_refusal(
    tool: AccountToolKind,
    ended: &str,
    output: &str,
    pasted: &[String],
) -> Error {
    let plain = [(PROGRAM_GAVE_UP, CODE_OVERDUE), (CODE_NOT_ACCEPTED_BY_GOOGLE, CODE_REFUSED)];
    if tool == AccountToolKind::Antigravity
        && let Some((_, detail)) = plain.into_iter().find(|(marker, _)| output.contains(marker))
    {
        return rejected(detail.to_owned());
    }
    let mut lines: Vec<String> = without_escapes(output)
        .lines()
        .rev()
        .map(|line| shown_words(&without_private_words(SignInTool::of(tool), line, pasted)))
        .filter(|line| !line.is_empty())
        .take(SHOWN_LINES)
        .collect();
    lines.reverse();
    rejected(if lines.is_empty() {
        ended.to_owned()
    } else {
        format!("{ended}: {}", lines.join(" | "))
    })
}

fn rejected(detail: String) -> Error {
    Error::ModelProviderLoginRejected { detail }
}

fn exit_refusal(
    tool: AccountToolKind,
    outcome: &GuestExit,
    output: &str,
    pasted: &[String],
) -> Error {
    let step = SignInTool::of(tool).step(SignInTool::of(tool).login);
    tracing::warn!(step, ?outcome, "the sign-in ended");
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
    program_refusal(tool, &format!("{step} {ended}"), output, pasted)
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

pub fn status_refusal(
    tool: AccountToolKind,
    exit_code: i32,
    said: &str,
    pasted: &[String],
) -> Error {
    let SignInTool { vendor, status, nothing_stored, .. } = SignInTool::of(tool);
    let step = SignInTool::of(tool).step(status);
    tracing::warn!(step, exit_code, "the sign-in ended");
    if said.contains(nothing_stored) {
        return rejected(format!(
            "{vendor} accepted the code, but the sign-in could not be stored"
        ));
    }
    let ended = format!("{vendor} accepted the code, but the sign-in could not be checked");
    program_refusal(tool, &ended, said, pasted)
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
    DeviceCode(String),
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
            Err(rejected(MACHINE_OVERDUE.to_owned()))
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
    tool: AccountToolKind,
    launcher: GuestLayerDisk,
    disk: Arc<AccountDisk>,
}

impl SignIn {
    pub(crate) async fn prepare(
        store: Arc<SqlStore>,
        data_dir: &Path,
        directory: &Path,
        profile: &AccountProfile,
        another: bool,
    ) -> Result<Self> {
        let fetcher = crate::guest_layers::fetcher(Arc::clone(&store))?;
        let tool = profile.tool;
        let layer = SignInTool::of(tool).layer;
        fetch(data_dir, layer, &fetcher).await?;
        let launcher = verified_layer_disk(data_dir, layer).await?;
        let number = if another {
            unused_number(directory, tool)?
                .ok_or_else(|| Error::Validation { reason: SIGN_INS_FULL.to_owned() })?
        } else {
            renewal_number(directory, tool)?
        };
        let disk = AccountDisk::lease_sign_in(directory, tool, number, ACCOUNT_DISK_BYTES)?;
        Ok(Self {
            store,
            data_dir: data_dir.to_path_buf(),
            account: profile.id.clone(),
            tool,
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
        let login = log_in(self.tool, &mut session, &mut controls, announce, &mut pasted).await;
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
            status = check_status(self.tool, &session) => status.map(Some),
        };
        let stopped = session.finish(status.is_ok()).await;
        let checked = match status {
            Ok(None) => Ok(false),
            Ok(Some(status)) if status.exit_code == SUCCESS_CODE => Ok(true),
            Ok(Some(status)) => {
                let said = [status.stdout, status.stderr].concat();
                let said = String::from_utf8_lossy(&said);
                Err(status_refusal(self.tool, status.exit_code, &said, &pasted))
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
            (self.account.clone(), self.tool),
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
    (account, tool): (AccountId, AccountToolKind),
    launcher: GuestLayerDisk,
    disk: Arc<AccountDisk>,
) -> Result<AccountSession> {
    let resources = discover_packaged_resource_directory()?
        .ok_or_else(|| refused(MicroVmRefusal::MissingGuestImage))?;
    let (bundle, disks) = tokio::task::spawn_blocking(move || {
        let disks = account_disks(&data_dir, tool, &disk)?;
        let bundle = MicroVmBundle::locate_for_user_layer_build(&resources, &data_dir)?;
        Ok::<_, Error>((bundle, disks))
    })
    .await
    .map_err(|_| Error::ModelProviderLoginFailed)??;
    let gateway =
        Arc::new(ProviderSessionGateway::configured(Arc::clone(&store)).for_vendor_sign_in(tool));
    let name = run_name(SIGN_IN_RUN_NAME_LEAD, tool_label(tool));
    bundle.open_account_session(store, gateway, account, launcher, disks, name).await
}

async fn log_in(
    tool: AccountToolKind,
    session: &mut AccountSession,
    controls: &mut SignInControls,
    announce: impl Fn(SignInNotice) -> Result<()>,
    pasted: &mut Vec<String>,
) -> Result<bool> {
    let overdue = tokio::time::sleep(SIGN_IN_STEP_LIMIT);
    tokio::pin!(overdue);
    let vendor = SignInTool::of(tool);
    let login = task(vendor.program, vendor.login, LOGIN_TIMEOUT)?;
    tokio::select! {
        launched = session.session.launch_guest_task(&login) => launched?,
        asked = cancelled(&mut controls.cancel) => return asked.map(|()| false),
        () = &mut overdue => return Err(rejected(vendor.address_overdue())),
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
                    if !announced && let Some(url) = sign_in_url(tool, &output) {
                        let shown = device_code(&output);
                        announced = shown.is_some() || takes_pasted_code(tool);
                        if let Some(code) = shown.filter(|_| !takes_pasted_code(tool)) {
                            announce(SignInNotice::DeviceCode(code))?;
                        }
                        if announced {
                            announce(SignInNotice::Address(url))?;
                        }
                    }
                    if tool == AccountToolKind::Antigravity
                        && !plans_asked
                        && let Some(plans) = offered_plans(&output) {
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
                        other => Err(exit_refusal(tool, &other, &output, pasted)),
                    };
                }
                Some(_) => {}
                None => {
                    return Err(program_refusal(tool, SESSION_CLOSED, &output, pasted));
                }
            },
            Some(code) = controls.codes.recv() => {
                if tool == AccountToolKind::Antigravity && !choosing {
                    pasted.push(code.trim().to_owned());
                }
                session.session.write_stdin(code.as_bytes()).await?;
            }
            asked = cancelled(&mut controls.cancel) => return asked.map(|()| false),
            () = &mut overdue, if !announced => {
                return Err(program_refusal(tool, &vendor.address_overdue(), &output, pasted));
            }
        }
    }
}

async fn check_status(tool: AccountToolKind, session: &AccountSession) -> Result<GuestTaskResult> {
    let SignInTool { program, status, .. } = SignInTool::of(tool);
    session.session.run_guest_task(&task(program, status, STATUS_TIMEOUT)?).await
}

fn task(program: &str, arguments: &[&str], max_runtime: Duration) -> Result<GuestTask> {
    let invalid = || refused(MicroVmRefusal::InvalidGuestProtocol);
    let profile = WorkerProcessProfile::new(
        PathBuf::from(program),
        arguments.iter().map(OsString::from).collect(),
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

pub(crate) fn stored_disks(directory: &Path, tool: AccountToolKind) -> Result<Vec<AccountDisk>> {
    stored_numbers(directory, tool)?
        .into_iter()
        .map(|number| AccountDisk::lease(directory, tool, number, ACCOUNT_DISK_BYTES))
        .collect()
}

pub(crate) fn delete_disks(disks: Vec<AccountDisk>) -> Result<()> {
    disks.into_iter().try_for_each(AccountDisk::delete)
}

pub async fn sign_out(
    store: Arc<SqlStore>,
    profile_root: &Path,
    account: &AccountId,
) -> Result<()> {
    let profile_root = profile_root.to_path_buf();
    let account = account.clone();
    tokio::task::spawn_blocking(move || {
        let registry = store.load_configured_account_registry()?;
        let profile = registry
            .accounts()
            .iter()
            .find(|profile| {
                profile.id == account
                    && profile.credential == AccountCredentialReference::SubscriptionProfile
            })
            .ok_or(Error::ModelProviderLoginFailed)?;
        delete_disks(stored_disks(&profile_root.join(profile.directory_name()), profile.tool)?)
    })
    .await
    .map_err(|_| Error::ModelProviderLoginFailed)?
}

pub async fn delete_old_copies(store: Arc<SqlStore>, profile_root: PathBuf) -> Result<Vec<String>> {
    tokio::task::spawn_blocking(move || {
        let registry = store.load_configured_account_registry()?;
        let mut affected = Vec::new();
        for profile in registry.accounts() {
            if delete_old_copy(&profile_root.join(profile.directory_name()))? {
                affected.push(profile.label.clone());
            }
        }
        Ok(affected)
    })
    .await
    .map_err(|_| Error::ModelProviderLoginFailed)?
}

fn delete_old_copy(directory: &Path) -> Result<bool> {
    let failed = |_: std::io::Error| Error::ModelProviderLoginFailed;
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(failed(error)),
    };
    let mut copied = false;
    for entry in entries {
        let entry = entry.map_err(failed)?;
        let name = entry.file_name();
        let left = |prefix: &&str| name.as_encoded_bytes().starts_with(prefix.as_bytes());
        if !OLD_COPIES.iter().any(left) {
            continue;
        }
        copied |= name == OLD_COPY;
        if entry.file_type().map_err(failed)?.is_dir() {
            std::fs::remove_dir_all(entry.path()).map_err(failed)?;
        } else {
            std::fs::remove_file(entry.path()).map_err(failed)?;
        }
    }
    Ok(copied)
}

fn refused(reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Artifact, reason }
}
