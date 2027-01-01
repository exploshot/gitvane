use std::io::{self, Write};
use std::sync::Arc;

use clap::Subcommand;
use gitvane_core::antigravity::{self, ANTIGRAVITY_TERMS_URL};
use gitvane_core::model_providers::{
    LoginTarget, ModelKeyService, ModelProviderAvailability, ModelProviderLoginPhase,
    ModelProviderLoginStatus, NewKeyAccount, SignInPlace, add_key_account, begin_login,
    check_account_key, openai_keys_enabled, replace_account_key,
};
use providers::model_keys::{MAX_MODEL_SECRET_BYTES, ModelSecret};
use shared_errors::Error;
use shared_types::account_registry::{
    AccountId, AccountToolKind, DEFAULT_ACCOUNT_CONCURRENCY_CAP, KeyAccountUse,
    OPENROUTER_DEFAULT_MODEL, OPENROUTER_SERVICE_URL,
};
use shared_types::gitvane_account::{
    GitVaneAccountStatus, GitVaneConnectionState, GitVaneEndpointStatus, GitVaneEnrollment,
};
use shared_types::provider::{
    ProviderConnectRequest, ProviderDeployment, ProviderKind, ProviderScopeProfile,
    ProviderSignInRequest, ProviderSignInStatus, ProviderTokenKind,
};
use std::time::Duration;

use crate::GlobalArgs;
use crate::copy;
use crate::data_dir;
use crate::reply::{Failure, Output};

fn compatibility_text(
    compatibility: Option<&shared_types::provider::ProviderCompatibility>,
) -> String {
    match compatibility {
        Some(compatibility) => {
            format!(
                "  {} {}",
                copy::ACCOUNT_COMPATIBILITY,
                crate::views::provider_compatibility(compatibility)
            )
        }
        None => String::new(),
    }
}

pub fn provider_map_output(
    mapped: &shared_types::MappedProviderRepository,
) -> Result<Output, Failure> {
    let hint = match &mapped.stale_remote_url {
        Some(stale) => crate::views::pr_stale_remote_url(stale),
        None => String::new(),
    };
    Output::new(
        "account.provider.map",
        mapped,
        format!("{}  {}\n{hint}", mapped.repository.full_path, mapped.repository.web_url),
    )
}

const TOKEN_ENV_MISSING: &str = "provider token environment variable is unavailable";
const TRUSTED_ROOT_OPERATION: &str = "read_provider_trusted_root";
const TRUSTED_ROOT_TOO_LARGE: &str = "provider trusted root exceeds its size limit";
const TRUSTED_ROOT_NOT_UTF8: &str = "provider trusted root must be UTF-8";
const KEY_ENV_MISSING: &str = "the environment variable named by --key-env is not set";
const KEY_FROM_TERMINAL: &str =
    "pipe the API key into this command or name its environment variable with --key-env";
const KEY_READ_FAILED: &str = "the API key could not be read from standard input";
const SERVICE_ADDRESS_REQUIRED: &str = "a compatible service needs --url and --model";
const SERVICE_ADDRESS_UNEXPECTED: &str =
    "--url belongs to a compatible service, --model to openrouter or a compatible service";
const KEY_LINE_END_BYTES: usize = 2;
const DOWNLOAD_ANTIGRAVITY_ABOUT: &str =
    "Download Antigravity from Google (about 130 MB); see https://antigravity.google/terms";
const VIRTUAL_MACHINE_HELP: &str =
    "Sign in inside the virtual machine, for runs there; Antigravity always does";
const ANOTHER_HELP: &str =
    "Add one more sign-in in the virtual machine, so one more run can work at the same time";
const TERMS_HELP: &str = "Accept Google's terms for Antigravity without being asked";
const TERMS_CONFIRM_REQUIRED: &str = "the first use of Antigravity requires --yes";
const TERMS_PROMPT_OPERATION: &str = "write_antigravity_terms_confirmation";
const SIGN_IN_PROMPT_OPERATION: &str = "write_sign_in_prompt";
const SIGN_IN_CODE_OPERATION: &str = "read_sign_in_code";
const MODEL_LOGIN_POLL_INTERVAL: Duration = Duration::from_millis(500);
const THIS_COMPUTER_ONLY: &str = "accounts belong to the computer gv runs on; to change them on \
    another computer run gv there, for example ssh -t <host> gv account model login <account-id>";
const SET_ASIDE_OPERATION: &str = "account.set-aside-sign-ins";
const SET_ASIDE_PROMPT_OPERATION: &str = "write_set_aside_confirmation";
const SET_ASIDE_CONFIRM_REQUIRED: &str = "setting the saved sign-ins aside requires --yes";
const GITVANE_CONNECT_OPERATION: &str = "account.gitvane.connect";
const GITVANE_STATUS_OPERATION: &str = "account.gitvane.status";
const GITVANE_DISCONNECT_OPERATION: &str = "account.gitvane.disconnect";
const GITVANE_STDERR_OPERATION: &str = "write_gitvane_enrollment_prompt";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum AccountCommand {
    #[command(about = "Manage model provider accounts")]
    Model {
        #[command(subcommand)]
        command: ModelAccountCommand,
    },
    #[command(about = "Manage the GitVane account connection")]
    Gitvane {
        #[command(subcommand)]
        command: GitvaneAccountCommand,
    },
    #[command(about = "Manage provider accounts")]
    Provider {
        #[command(subcommand)]
        command: ProviderAccountCommand,
    },
    #[command(about = "Set aside the saved sign-ins that cannot be opened; the file is kept")]
    SetAsideSignIns {
        #[arg(long, help = "Do not ask for confirmation")]
        yes: bool,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum GitvaneAccountCommand {
    #[command(about = "Connect this install to a GitVane account")]
    Connect,
    #[command(about = "Show the GitVane account connection")]
    Status,
    #[command(about = "Disconnect this install from its GitVane account")]
    Disconnect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum ModelToolArg {
    Claude,
    Codex,
    Antigravity,
}

impl From<ModelToolArg> for AccountToolKind {
    fn from(tool: ModelToolArg) -> Self {
        match tool {
            ModelToolArg::Claude => Self::ClaudeCode,
            ModelToolArg::Codex => Self::Codex,
            ModelToolArg::Antigravity => Self::Antigravity,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum KeyServiceArg {
    Claude,
    Openai,
    Gemini,
    Openrouter,
    Compatible,
}

fn key_service(
    service: KeyServiceArg,
    url: Option<String>,
    model: Option<String>,
) -> Result<ModelKeyService, Error> {
    let refused = |reason: &str| Error::Validation { reason: reason.to_owned() };
    match (service, url, model) {
        (KeyServiceArg::Claude, None, None) => Ok(ModelKeyService::Anthropic),
        (KeyServiceArg::Openai, None, None) if openai_keys_enabled() => Ok(ModelKeyService::OpenAi),
        (KeyServiceArg::Openai, None, None) => Err(Error::OpenAiKeysDisabled),
        (KeyServiceArg::Gemini, None, None) => Ok(ModelKeyService::Gemini),
        (KeyServiceArg::Openrouter, None, model) => Ok(ModelKeyService::Compatible {
            url: OPENROUTER_SERVICE_URL.to_owned(),
            model: match model {
                Some(model) => model,
                None => OPENROUTER_DEFAULT_MODEL.to_owned(),
            },
        }),
        (KeyServiceArg::Compatible, Some(url), Some(model)) => {
            Ok(ModelKeyService::Compatible { url, model })
        }
        (KeyServiceArg::Compatible, ..) => Err(refused(SERVICE_ADDRESS_REQUIRED)),
        _ => Err(refused(SERVICE_ADDRESS_UNEXPECTED)),
    }
}

fn read_key(key_env: Option<String>) -> Result<ModelSecret, Error> {
    use std::io::{IsTerminal, Read};
    use std::os::unix::ffi::OsStringExt;

    let refused = |reason: &str| Error::Validation { reason: reason.to_owned() };
    let mut bytes = match key_env {
        Some(name) => std::env::var_os(name).ok_or_else(|| refused(KEY_ENV_MISSING))?.into_vec(),
        None => {
            let stdin = std::io::stdin();
            if stdin.is_terminal() {
                return Err(refused(KEY_FROM_TERMINAL));
            }
            let limit = MAX_MODEL_SECRET_BYTES + KEY_LINE_END_BYTES;
            let mut bytes = Vec::with_capacity(limit);
            stdin
                .lock()
                .take(limit as u64)
                .read_to_end(&mut bytes)
                .map_err(|_| refused(KEY_READ_FAILED))?;
            bytes
        }
    };
    bytes.truncate(bytes.trim_ascii_end().len());
    ModelSecret::new(bytes)
}

fn model_account_id(id: String) -> Result<AccountId, Error> {
    AccountId::try_from(id).map_err(|reason| Error::AccountRegistry { reason })
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ModelAccountCommand {
    #[command(about = "Connect a Claude, Codex or Antigravity subscription")]
    Connect {
        #[arg(value_enum, help = "Model tool to connect")]
        tool: ModelToolArg,
        #[arg(long, help = VIRTUAL_MACHINE_HELP)]
        virtual_machine: bool,
        #[arg(long, help = TERMS_HELP)]
        yes: bool,
    },
    #[command(
        about = "Add an account with your own API key, read from standard input or an environment variable"
    )]
    ApiKey {
        #[arg(value_enum, help = "Service the API key belongs to")]
        service: KeyServiceArg,
        #[arg(help = "Display name for the API key account")]
        label: String,
        #[arg(
            long,
            help = "HTTPS base address of a compatible service; it must offer the OpenAI Responses API"
        )]
        url: Option<String>,
        #[arg(long, help = "Model that runs with this account use")]
        model: Option<String>,
        #[arg(long, value_name = "NAME", help = "Environment variable that holds the API key")]
        key_env: Option<String>,
        #[arg(long, help = TERMS_HELP)]
        yes: bool,
    },
    #[command(about = "Replace the stored API key of an account")]
    ReplaceKey {
        #[arg(help = "Model account ID whose key to replace")]
        account_id: String,
        #[arg(long, value_name = "NAME", help = "Environment variable that holds the API key")]
        key_env: Option<String>,
    },
    #[command(about = "Test the stored API key with free requests")]
    Test {
        #[arg(help = "Model account ID to test")]
        account_id: String,
    },
    #[command(
        about = "Choose whether automatic runs use this API key account: subscription first, subscription only, or API key first"
    )]
    Automatic {
        #[arg(help = "Model account ID to change")]
        account_id: String,
        #[arg(value_enum, help = "Preference for automatic runs")]
        preference: KeyAccountUseArg,
    },
    #[command(
        about = "Set how much one run may spend with an API key account; the run ends at the limit"
    )]
    Limit {
        #[arg(help = "Model account ID to limit")]
        account_id: String,
        #[arg(
            help = "Limit per run: US dollars such as 2.50 where the service reports the cost, else tokens"
        )]
        limit: String,
    },
    #[command(about = "Sign in to a saved subscription")]
    Login {
        #[arg(help = "Saved subscription account ID")]
        account_id: String,
        #[arg(long, help = VIRTUAL_MACHINE_HELP)]
        virtual_machine: bool,
        #[arg(long, help = ANOTHER_HELP)]
        another: bool,
        #[arg(long, help = TERMS_HELP)]
        yes: bool,
    },
    #[command(
        about = "Delete every sign-in of an account in the virtual machine; remove Antigravity's access at https://myaccount.google.com/connections"
    )]
    SignOut {
        #[arg(help = "Subscription account ID")]
        account_id: String,
    },
    #[command(about = DOWNLOAD_ANTIGRAVITY_ABOUT)]
    DownloadAntigravity,
    #[command(about = "List model provider accounts")]
    List,
    #[command(about = "Remove a model provider account")]
    Remove {
        #[arg(help = "Model account ID to remove")]
        account_id: String,
    },
    #[command(about = "Rename a model provider account")]
    Rename {
        #[arg(help = "Model account ID to rename")]
        account_id: String,
        #[arg(help = "New display name")]
        label: String,
    },
    #[command(about = "Enable a model provider account")]
    Enable {
        #[arg(help = "Model account ID to enable")]
        account_id: String,
    },
    #[command(about = "Disable a model provider account")]
    Disable {
        #[arg(help = "Model account ID to disable")]
        account_id: String,
    },
    #[command(about = "Set an account concurrency cap")]
    Concurrency {
        #[arg(help = "Model account ID to limit")]
        account_id: String,
        #[arg(help = "Maximum concurrent sessions")]
        cap: usize,
    },
    #[command(about = "Reorder model provider accounts")]
    Reorder {
        #[arg(help = "Model account IDs in priority order")]
        account_ids: Vec<String>,
    },
}

fn set_run_limit(
    store: &store::SqlStore,
    account_id: String,
    limit: &str,
) -> Result<store::AccountRegistryMutation, Error> {
    let account = model_account_id(account_id)?;
    let registry = store.load_configured_account_registry()?;
    let refused = |reason| Error::AccountRegistry { reason };
    let current = match registry.accounts().iter().find(|profile| profile.id == account) {
        Some(profile) => profile.run_spending_limit().map_err(refused)?,
        None => None,
    };
    let limit = current.ok_or(Error::ModelKeyMissing)?.parse_amount(limit).map_err(refused)?;
    Ok(store::AccountRegistryMutation::SetRunLimit { account, limit: limit.amount() })
}

fn model_store() -> Result<Arc<store::SqlStore>, Failure> {
    Ok(Arc::new(provider_store()?))
}

fn model_root() -> Result<std::path::PathBuf, Failure> {
    Ok(gitvane_core::model_providers::model_provider_profile_root(&data_dir::app_data_dir()?))
}

fn login_text(status: &ModelProviderLoginStatus) -> String {
    match status.account_id.as_deref() {
        Some(id) => format!("{id}  {}\n", texts::words(&status.phase)),
        None => format!("{}\n", texts::words(&status.phase)),
    }
}

type Answer = tokio::sync::oneshot::Receiver<Result<String, Error>>;

fn asked_line(prompt: &str) -> Result<String, Error> {
    let mut line = String::new();
    std::io::stderr()
        .write_all(prompt.as_bytes())
        .map_err(|error| (SIGN_IN_PROMPT_OPERATION, error))
        .and_then(|()| {
            std::io::stdin().read_line(&mut line).map_err(|error| (SIGN_IN_CODE_OPERATION, error))
        })
        .and_then(|read| match read {
            0 => Err((SIGN_IN_CODE_OPERATION, std::io::ErrorKind::UnexpectedEof.into())),
            _ => Ok(line),
        })
        .map_err(|(operation, error)| Error::Ipc { detail: format!("{operation}: {error}") })
}

fn answer(ask: impl FnOnce() -> Result<String, Error> + Send + 'static) -> Answer {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || drop(sender.send(ask())));
    receiver
}

fn show_device_code(url: &str, code: &str) -> Result<(), Error> {
    let mut stderr = std::io::stderr();
    writeln!(stderr, "{}", copy::account_open_enter_the_code(url, code))
        .and_then(|()| stderr.flush())
        .map_err(|error| Error::Ipc { detail: format!("{SIGN_IN_PROMPT_OPERATION}: {error}") })
}

fn ask_for_code(url: String) -> Answer {
    answer(move || asked_line(&format!("{} ", copy::account_open_paste_code(url))))
}

fn ask_for_plan(plans: Vec<String>) -> Answer {
    let listed: String = plans
        .iter()
        .enumerate()
        .map(|(index, name)| format!("  {}. {name}\n", index + 1))
        .collect();
    let prompt = format!(
        "{}\n{listed}{} ",
        copy::ACCOUNT_YOUR_PLANS,
        copy::account_plan_number(plans.len())
    );
    answer(move || {
        loop {
            let line = asked_line(&prompt)?;
            if line.trim().parse::<usize>().is_ok_and(|number| (1..=plans.len()).contains(&number))
            {
                return Ok(line);
            }
        }
    })
}

async fn wait_for_login(account_id: String) -> Result<Output, Failure> {
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
        .map_err(|_| Error::ModelProviderLoginFailed)?;
    let mut hangup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())
        .map_err(|_| Error::ModelProviderLoginFailed)?;
    let mut cancelled = false;
    let mut code = None;
    let mut asked = false;
    let mut plan_asked = false;
    let mut refused = None;
    loop {
        let status = gitvane_core::model_providers::poll_login(&account_id)?;
        if let Some(url) = status.sign_in_url.clone().filter(|_| !asked) {
            asked = true;
            match &status.device_code {
                Some(shown) => show_device_code(&url, shown)?,
                None => code = Some(ask_for_code(url)),
            }
        }
        if !status.plans.is_empty() && !plan_asked && code.is_none() {
            plan_asked = true;
            code = Some(ask_for_plan(status.plans.clone()));
        }
        if status.page_failed && status.sign_in_url.is_none() && !cancelled {
            gitvane_core::model_providers::cancel_login(&account_id)?;
            cancelled = true;
            refused = Some(Error::ModelProviderLoginBrowserUnavailable);
        }
        match status.phase {
            ModelProviderLoginPhase::Running => {}
            ModelProviderLoginPhase::SignedIn => {
                return Output::new("account.model.login", &status, login_text(&status));
            }
            ModelProviderLoginPhase::Failed => {
                return Err(gitvane_core::model_providers::login_failure(&status).into());
            }
            ModelProviderLoginPhase::Cancelled => {
                return Err(match refused {
                    Some(error) => error,
                    None => Error::ModelProviderLoginCancelled,
                }
                .into());
            }
            ModelProviderLoginPhase::Unavailable => {
                return Err(Error::ModelProviderLoginUnavailable.into());
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(MODEL_LOGIN_POLL_INTERVAL) => {}
            Some(entered) = async {
                match code.as_mut() {
                    Some(code) => Some(code.await),
                    None => None,
                }
            } => {
                code = None;
                let sent = entered
                    .map_err(|_| Error::ModelProviderLoginFailed)
                    .flatten()
                    .and_then(|code| {
                        gitvane_core::model_providers::submit_login_code(&account_id, &code)
                    });
                if let Err(error) = sent {
                    gitvane_core::model_providers::cancel_login(&account_id)?;
                    cancelled = true;
                    refused = Some(error);
                }
            }
            _ = interrupt.recv(), if !cancelled => {
                gitvane_core::model_providers::cancel_login(&account_id)?;
                cancelled = true;
            }
            _ = hangup.recv(), if !cancelled => {
                gitvane_core::model_providers::cancel_login(&account_id)?;
                cancelled = true;
            }
        }
    }
}

fn gitvane_state_label(state: GitVaneConnectionState) -> ::texts::Text {
    match state {
        GitVaneConnectionState::Unconfigured => copy::ACCOUNT_GITVANE_UNCONFIGURED,
        GitVaneConnectionState::Disconnected => copy::ACCOUNT_GITVANE_DISCONNECTED,
        GitVaneConnectionState::Pending => copy::ACCOUNT_GITVANE_PENDING,
        GitVaneConnectionState::Connected => copy::ACCOUNT_GITVANE_CONNECTED,
        GitVaneConnectionState::Revoked => copy::ACCOUNT_GITVANE_REVOKED,
        GitVaneConnectionState::Denied => copy::ACCOUNT_GITVANE_DENIED,
        GitVaneConnectionState::Expired => copy::ACCOUNT_GITVANE_EXPIRED,
        GitVaneConnectionState::Cancelled => copy::ACCOUNT_GITVANE_CANCELLED,
    }
}

fn gitvane_status_text(status: &GitVaneAccountStatus) -> String {
    let mut text = gitvane_state_label(status.state).to_owned();
    if let Some(device_id) = &status.device_id {
        text.push_str(&format!("  {}", copy::account_device(device_id)));
    }
    if let Some(GitVaneEndpointStatus::Unbound { code }) = &status.endpoint {
        text.push_str(&format!("  {}", copy::account_endpoint_pending(code)));
    }
    if let Some(enrollment) = &status.enrollment {
        let open =
            copy::account_status_enrollment(&enrollment.verification_url, &enrollment.user_code);
        text.push_str(&format!("  {open}"));
    }
    text.push('\n');
    text
}

fn announce_enrollment(enrollment: &GitVaneEnrollment) -> Result<(), Failure> {
    let mut stderr = std::io::stderr();
    let prompt = format!(
        "{}\n{}\n",
        copy::account_announce_enrollment(&enrollment.verification_url, &enrollment.user_code),
        texts::copy::ACCOUNT_INVITE_ONLY
    );
    stderr
        .write_all(prompt.as_bytes())
        .map_err(|error| Error::Ipc { detail: format!("{GITVANE_STDERR_OPERATION}: {error}") })?;
    if gitvane_core::browser::open(&enrollment.verification_url).is_err() {
        writeln!(stderr, "{}", copy::ACCOUNT_BROWSER_UNAVAILABLE).map_err(|error| Error::Ipc {
            detail: format!("{GITVANE_STDERR_OPERATION}: {error}"),
        })?;
    }
    Ok(())
}

fn confirm_set_aside() -> Result<(), Failure> {
    super::history::require_terminal(SET_ASIDE_CONFIRM_REQUIRED)?;
    let file = providers::credential_store::sign_in_file_path()?;
    let mut stderr = io::stderr().lock();
    write!(stderr, "{}\n{} ", file.display(), copy::ASK_SET_ASIDE)
        .and_then(|()| stderr.flush())
        .map_err(|error| Error::Ipc { detail: format!("{SET_ASIDE_PROMPT_OPERATION}: {error}") })?;
    drop(stderr);
    super::history::read_confirmation(io::stdin().lock())
}

async fn set_aside_sign_ins(yes: bool) -> Result<Output, Failure> {
    if !yes {
        confirm_set_aside()?;
    }
    let moved = gitvane_core::provider_service::set_unopened_sign_ins_aside().await?;
    let text = match &moved {
        Some(path) => format!("{}\n", copy::account_set_aside_moved(path.display())),
        None => format!("{}\n", copy::ACCOUNT_SET_ASIDE_NOTHING),
    };
    Output::new(SET_ASIDE_OPERATION, &moved, text)
}

async fn run_gitvane(command: GitvaneAccountCommand) -> Result<Output, Failure> {
    let service = gitvane_core::gitvane_account::account_service(crate::BUILD_ACCOUNT_RELAY_URL)?;
    match command {
        GitvaneAccountCommand::Status => {
            let status = service.status().await?;
            Output::new(GITVANE_STATUS_OPERATION, &status, gitvane_status_text(&status))
        }
        GitvaneAccountCommand::Disconnect => {
            service.disconnect().await?;
            let text = format!("{}\n", copy::ACCOUNT_GITVANE_DISCONNECT_DONE);
            Output::new(GITVANE_DISCONNECT_OPERATION, &(), text)
        }
        GitvaneAccountCommand::Connect => {
            let enrollment = service.begin().await?;
            announce_enrollment(&enrollment)?;
            loop {
                let status = service.status().await?;
                match status.state {
                    GitVaneConnectionState::Pending => {
                        tokio::time::sleep(MODEL_LOGIN_POLL_INTERVAL).await;
                    }
                    GitVaneConnectionState::Denied => {
                        return Err(Error::GitVaneEnrollmentDenied.into());
                    }
                    GitVaneConnectionState::Expired => {
                        return Err(Error::GitVaneEnrollmentExpired.into());
                    }
                    _ => {
                        return Output::new(
                            GITVANE_CONNECT_OPERATION,
                            &status,
                            gitvane_status_text(&status),
                        );
                    }
                }
            }
        }
    }
}

fn accept_antigravity_terms(
    store: &store::SqlStore,
    tool: AccountToolKind,
    yes: bool,
) -> Result<(), Failure> {
    if tool != AccountToolKind::Antigravity || antigravity::terms_confirmed(store)? {
        return Ok(());
    }
    if !yes {
        super::history::require_terminal(TERMS_CONFIRM_REQUIRED)?;
        let mut stderr = io::stderr().lock();
        write!(
            stderr,
            "{ANTIGRAVITY_TERMS_URL}\n{}\n{} ",
            copy::ACCOUNT_ANTIGRAVITY_TERMS,
            copy::ASK_TYPE_YES_PLAIN
        )
        .and_then(|()| stderr.flush())
        .map_err(|error| Error::Ipc { detail: format!("{TERMS_PROMPT_OPERATION}: {error}") })?;
        drop(stderr);
        super::history::read_confirmation(io::stdin().lock())?;
    }
    antigravity::confirm_terms(store)?;
    Ok(())
}

fn login_target(
    tool: AccountToolKind,
    existing: Option<String>,
    virtual_machine: bool,
    another: bool,
) -> LoginTarget {
    let place = if virtual_machine || another {
        SignInPlace::VirtualMachine { another }
    } else {
        SignInPlace::usual(tool)
    };
    LoginTarget { tool, existing, place }
}

fn sign_in_places(
    on_this_computer: Option<ModelProviderAvailability>,
    vm_sign_ins: Option<usize>,
) -> String {
    let host = on_this_computer
        .map(|state| format!("  {}", copy::account_this_computer(texts::words(&state))));
    let machine = vm_sign_ins.map(|count| format!("  {}", copy::account_virtual_machine(count)));
    host.into_iter().chain(machine).collect()
}

async fn run_model(command: ModelAccountCommand) -> Result<Output, Failure> {
    let store = model_store()?;
    let root = model_root()?;
    match gitvane_core::vm_sign_in::delete_old_copies(Arc::clone(&store), root.clone()).await {
        Ok(accounts) if accounts.is_empty() => {}
        Ok(accounts) => eprintln!("{}", copy::account_sign_in_again(accounts.join(", "))),
        Err(error) => eprintln!("{}", copy::account_old_copies_stayed(error)),
    }
    match command {
        ModelAccountCommand::Connect { tool, virtual_machine, yes } => {
            accept_antigravity_terms(&store, tool.into(), yes)?;
            let helper = std::env::current_exe().map_err(|_| Error::ModelProviderLoginFailed)?;
            let status = begin_login(
                store,
                &root,
                login_target(tool.into(), None, virtual_machine, false),
                &helper,
            )
            .await?;
            match status.account_id.as_ref() {
                Some(id) if status.phase == ModelProviderLoginPhase::Running => {
                    wait_for_login(id.clone()).await
                }
                _ => Output::new("account.model.connect", &status, login_text(&status)),
            }
        }
        ModelAccountCommand::Login { account_id, virtual_machine, another, yes } => {
            let (registry, _) = store.load_configured_account_registry_revision()?;
            let tool = registry
                .accounts()
                .iter()
                .find(|profile| profile.id.as_str() == account_id)
                .map(|profile| profile.tool)
                .ok_or(Error::ModelProviderLoginFailed)?;
            accept_antigravity_terms(&store, tool, yes)?;
            let helper = std::env::current_exe().map_err(|_| Error::ModelProviderLoginFailed)?;
            let status = begin_login(
                store,
                &root,
                login_target(tool, Some(account_id), virtual_machine, another),
                &helper,
            )
            .await?;
            match status.account_id.as_ref() {
                Some(id) if status.phase == ModelProviderLoginPhase::Running => {
                    wait_for_login(id.clone()).await
                }
                _ => Output::new("account.model.login", &status, login_text(&status)),
            }
        }
        ModelAccountCommand::List => {
            gitvane_core::model_providers::ask_sign_ins(Arc::clone(&store), &root).await?;
            let snapshot = gitvane_core::model_providers::snapshot_with_probe(store, &root).await?;
            let text = snapshot
                .accounts
                .iter()
                .map(|account| {
                    let email = match &account.login_email {
                        shared_types::account_registry::LoginEmail::Known(email) => {
                            format!("  {email}")
                        }
                        shared_types::account_registry::LoginEmail::Unreadable => {
                            format!("  {}", copy::ACCOUNT_LOGIN_EMAIL_UNREADABLE)
                        }
                        shared_types::account_registry::LoginEmail::Absent => String::new(),
                    };
                    let model = match &account.model {
                        Some(model) => format!("  {model}"),
                        None => String::new(),
                    };
                    let automatic = match account.key_account_use {
                        KeyAccountUse::WhenNeeded => Some(copy::ACCOUNT_USE_WHEN_NEEDED),
                        KeyAccountUse::OnlyWhenChosen => Some(copy::ACCOUNT_USE_ONLY_CHOSEN),
                        KeyAccountUse::First => Some(copy::ACCOUNT_USE_FIRST),
                        KeyAccountUse::Unasked => None,
                    };
                    let automatic: String =
                        automatic.map(|label| format!("  {label}")).into_iter().collect();
                    let limit = match account.run_limit {
                        Some(limit) => format!("  {}", copy::account_run_limit(limit)),
                        None => String::new(),
                    };
                    let places = sign_in_places(account.on_this_computer, account.vm_sign_ins);
                    format!(
                        "{}  {}  {}{places}{email}{model}{automatic}{limit}\n",
                        account.id,
                        account.label,
                        texts::words(&account.availability)
                    )
                })
                .chain(std::iter::once(format!(
                    "Antigravity  {}\n",
                    texts::words(&snapshot.antigravity)
                )))
                .collect::<String>();
            Output::new("account.model.list", &snapshot, text)
        }
        ModelAccountCommand::SignOut { account_id } => {
            let account = model_account_id(account_id)?;
            gitvane_core::vm_sign_in::sign_out(store, &root, &account).await?;
            Output::new(
                "account.model.sign_out",
                &account,
                format!("{}\n", copy::ACCOUNT_SIGNED_OUT),
            )
        }
        ModelAccountCommand::DownloadAntigravity => {
            gitvane_core::antigravity::download(store, &data_dir::app_data_dir()?).await?;
            Output::new(
                "account.model.download_antigravity",
                &(),
                format!("{}\n", copy::ACCOUNT_ANTIGRAVITY_DOWNLOADED),
            )
        }
        ModelAccountCommand::ApiKey { service, label, url, model, key_env, yes } => {
            let service = key_service(service, url, model)?;
            if service == ModelKeyService::Gemini {
                accept_antigravity_terms(&store, AccountToolKind::Antigravity, yes)?;
            }
            let account = NewKeyAccount {
                service,
                label,
                secret: read_key(key_env)?,
                concurrency_cap: DEFAULT_ACCOUNT_CONCURRENCY_CAP,
            };
            let id = add_key_account(store, &root, account).await?;
            let text = format!("{}\n", copy::account_model_added(&id));
            Output::new("account.model.api_key", &id, text)
        }
        ModelAccountCommand::ReplaceKey { account_id, key_env } => {
            replace_account_key(store, account_id, read_key(key_env)?).await?;
            Output::new(
                "account.model.replace_key",
                &(),
                format!("{}\n", copy::ACCOUNT_KEY_REPLACED),
            )
        }
        ModelAccountCommand::Test { account_id } => {
            let check = check_account_key(store, account_id).await?;
            Output::new(
                "account.model.test",
                &check,
                format!("{}\n", texts::outcomes::key_check(&check)),
            )
        }
        action => {
            let (_, revision) = store.load_configured_account_registry_revision()?;
            let mutation = match action {
                ModelAccountCommand::Remove { account_id } => {
                    store::AccountRegistryMutation::Remove(model_account_id(account_id)?)
                }
                ModelAccountCommand::Rename { account_id, label } => {
                    store::AccountRegistryMutation::Rename {
                        account: model_account_id(account_id)?,
                        label,
                    }
                }
                ModelAccountCommand::Enable { account_id } => {
                    store::AccountRegistryMutation::SetEnabled {
                        account: model_account_id(account_id)?,
                        enabled: true,
                    }
                }
                ModelAccountCommand::Disable { account_id } => {
                    store::AccountRegistryMutation::SetEnabled {
                        account: model_account_id(account_id)?,
                        enabled: false,
                    }
                }
                ModelAccountCommand::Automatic { account_id, preference } => {
                    store::AccountRegistryMutation::SetKeyAccountUse {
                        account: model_account_id(account_id)?,
                        key_account_use: preference.into(),
                    }
                }
                ModelAccountCommand::Limit { account_id, limit } => {
                    set_run_limit(&store, account_id, &limit)?
                }
                ModelAccountCommand::Concurrency { account_id, cap } => {
                    store::AccountRegistryMutation::SetConcurrency {
                        account: model_account_id(account_id)?,
                        concurrency_cap: cap,
                    }
                }
                ModelAccountCommand::Reorder { account_ids } => {
                    let accounts: Result<Vec<_>, _> =
                        account_ids.into_iter().map(model_account_id).collect();
                    store::AccountRegistryMutation::Reorder(accounts?)
                }
                _ => return Err(Error::ModelProviderLoginFailed.into()),
            };
            let snapshot =
                gitvane_core::model_providers::mutate_with_probe(store, &root, revision, mutation)
                    .await?;
            Output::new(
                "account.model.change",
                &snapshot,
                format!("{}\n", copy::ACCOUNT_MODEL_UPDATED),
            )
        }
    }
}

crate::value_enum! {
    pub enum KindArg => ProviderKind {
        #[value(name = "github", alias = "git-hub")]
        GitHub,
        #[value(name = "gitlab", alias = "git-lab")]
        GitLab,
        Forgejo,
    }
}

crate::value_enum! { pub enum DeploymentArg => ProviderDeployment { Cloud, SelfHosted, } }

crate::value_enum! {
    pub enum KeyAccountUseArg => KeyAccountUse {
        #[value(name = "subscription-first")]
        WhenNeeded,
        #[value(name = "subscription-only")]
        OnlyWhenChosen,
        #[value(name = "api-key-first")]
        First,
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ProviderAccountCommand {
    #[command(about = "List saved provider accounts")]
    List,
    #[command(about = "Connect a provider account using a token environment variable")]
    Connect {
        #[arg(long, help = "Provider kind to connect")]
        kind: KindArg,
        #[arg(long, default_value = "cloud", help = "Provider deployment kind")]
        deployment: DeploymentArg,
        #[arg(long, value_parser = crate::parse_text, help = "Provider API origin URL")]
        api_origin: String,
        #[arg(long, value_parser = crate::parse_text, help = "Provider web origin URL")]
        web_origin: String,
        #[arg(long, value_parser = crate::parse_text, help = "Environment variable containing the provider token")]
        token_env: String,
        #[arg(long, value_parser = crate::parse_text, help = "Proxy URL for provider requests")]
        proxy: Option<String>,
        #[arg(long, value_parser = crate::parse_path, help = "PEM file containing a trusted provider root")]
        trusted_root_pem_file: Option<std::path::PathBuf>,
    },
    #[command(about = "Disconnect a saved provider account")]
    Disconnect {
        #[arg(long, value_parser = crate::parse_text, help = "Provider connection to use")]
        connection_id: String,
    },
    #[command(about = "Map a provider repository for a connected account")]
    Map {
        #[arg(long, value_parser = crate::parse_text, help = "Provider connection to use")]
        connection_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Full provider repository path")]
        full_path: String,
        #[arg(long, value_parser = crate::parse_text, help = "GitLab numeric project id for a renamed path")]
        remote_id: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Environment variable containing the provider token")]
        token_env: Option<String>,
    },
    #[command(about = "Inspect provider OAuth configuration")]
    Oauth {
        #[command(subcommand)]
        command: OAuthCommand,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum OAuthCommand {
    #[command(about = "Show provider OAuth availability and verification setup")]
    Availability,
    #[command(about = "Begin provider sign-in")]
    Begin {
        #[arg(
            value_enum,
            required_unless_present = "kind_option",
            conflicts_with = "kind_option",
            help = "Provider kind to connect"
        )]
        kind: Option<KindArg>,
        #[arg(
            long = "kind",
            value_enum,
            required_unless_present = "kind",
            help = "Provider kind to connect"
        )]
        kind_option: Option<KindArg>,
        #[arg(long, default_value = "full", help = "Permissions requested from the provider")]
        scope: ScopeArg,
    },
    #[command(about = "Reopen the verification page for a provider sign-in")]
    Verify {
        #[arg(value_parser = crate::parse_text, help = "OAuth attempt to verify")]
        attempt_id: String,
    },
    #[command(about = "Deliver a provider browser callback from standard input")]
    Callback,
    #[command(about = "Show the state of a provider sign-in")]
    Poll {
        #[arg(long, value_parser = crate::parse_text, help = "OAuth attempt to inspect or cancel")]
        attempt_id: String,
    },
    #[command(about = "Cancel a provider sign-in")]
    Cancel {
        #[arg(long, value_parser = crate::parse_text, help = "OAuth attempt to inspect or cancel")]
        attempt_id: String,
    },
}

crate::value_enum! { pub enum ScopeArg => ProviderScopeProfile { Full, ReadOnly, } }

fn sign_in_text(status: &ProviderSignInStatus) -> String {
    let mut text =
        format!("{}  {}  {}\n", status.attempt_id, status.kind, texts::words(&status.state));
    if let (Some(url), Some(code)) = (&status.verification_url, &status.user_code) {
        text.push_str(&format!("{}\n", copy::account_open_enter_code(url, code)));
    }
    if let Some(account) = &status.account {
        let connected = copy::account_connected_as(account.kind, &account.login);
        text.push_str(&format!("{connected}\n"));
    }
    if let Some(failure) = &status.failure {
        text.push_str(&format!("{}\n", failure.message));
    }
    text
}

pub(crate) fn token(name: &str, host: &str) -> Result<String, Error> {
    std::env::var(name).map_err(|_| Error::MissingCredential {
        host: host.to_owned(),
        username: Some(TOKEN_ENV_MISSING.to_owned()),
    })
}

fn provider_store() -> Result<store::SqlStore, Failure> {
    Ok(store::open_peer_sql_store(&data_dir::app_data_dir()?)?)
}

fn provider_service() -> Result<gitvane_core::provider_service::ProviderService, Failure> {
    Ok(super::pr::provider_service(&Arc::new(provider_store()?))?)
}

fn trusted_root(path: std::path::PathBuf) -> Result<String, Error> {
    use std::io::Read;

    let file = std::fs::File::open(&path).map_err(|error| Error::Repo {
        operation: TRUSTED_ROOT_OPERATION,
        path: Some(path.clone()),
        detail: error.to_string(),
    })?;
    let mut bytes = Vec::new();
    file.take((providers::transport::MAX_CERTIFICATE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| Error::Repo {
            operation: TRUSTED_ROOT_OPERATION,
            path: Some(path),
            detail: error.to_string(),
        })?;
    if bytes.len() > providers::transport::MAX_CERTIFICATE_BYTES {
        return Err(Error::Validation { reason: TRUSTED_ROOT_TOO_LARGE.to_owned() });
    }
    String::from_utf8(bytes)
        .map_err(|_| Error::Validation { reason: TRUSTED_ROOT_NOT_UTF8.to_owned() })
}

pub async fn run(command: AccountCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    if global.remote.is_some() {
        return Err(Error::Validation { reason: THIS_COMPUTER_ONLY.to_owned() }.into());
    }
    let command = match command {
        AccountCommand::Model { command } => return run_model(command).await,
        AccountCommand::Gitvane { command } => return run_gitvane(command).await,
        AccountCommand::Provider { command } => command,
        AccountCommand::SetAsideSignIns { yes } => return set_aside_sign_ins(yes).await,
    };
    match command {
        ProviderAccountCommand::Oauth { command: OAuthCommand::Availability } => {
            let availability = gitvane_core::oauth::get_provider_oauth_availability_impl();
            let text = availability
                .providers
                .iter()
                .map(|provider| {
                    if provider.configured {
                        format!("{}  available  {}\n", provider.kind, provider.client_id_variable)
                    } else {
                        format!(
                            "{}  unavailable  {}\n",
                            provider.kind,
                            copy::account_oauth_configure(&provider.client_id_variable)
                        )
                    }
                })
                .collect::<String>();
            Output::new("account.provider.oauth.availability", &availability, text)
        }
        ProviderAccountCommand::Oauth {
            command: OAuthCommand::Begin { kind, kind_option, scope },
        } => {
            let kind = kind.or(kind_option).ok_or_else(|| Error::Validation {
                reason: "provider kind is required".to_owned(),
            })?;
            let status = crate::oauth_session::begin(ProviderSignInRequest {
                kind: kind.into(),
                scope_profile: scope.into(),
            })
            .await?;
            Output::new("account.provider.oauth.begin", &status, sign_in_text(&status))
        }
        ProviderAccountCommand::Oauth { command: OAuthCommand::Verify { attempt_id } } => {
            crate::oauth_session::verify(attempt_id.clone()).await?;
            Output::new(
                "account.provider.oauth.verify",
                &attempt_id,
                format!("{}\n", copy::ACCOUNT_VERIFY_OPENED),
            )
        }
        ProviderAccountCommand::Oauth { command: OAuthCommand::Callback } => {
            crate::oauth_session::callback().await?;
            Output::new(
                "account.provider.oauth.callback",
                &(),
                format!("{}\n", copy::ACCOUNT_CALLBACK_DELIVERED),
            )
        }
        ProviderAccountCommand::Oauth { command: OAuthCommand::Poll { attempt_id } } => {
            let status = crate::oauth_session::poll(attempt_id).await?;
            Output::new("account.provider.oauth.poll", &status, sign_in_text(&status))
        }
        ProviderAccountCommand::Oauth { command: OAuthCommand::Cancel { attempt_id } } => {
            let status = crate::oauth_session::cancel(attempt_id).await?;
            Output::new("account.provider.oauth.cancel", &status, sign_in_text(&status))
        }
        ProviderAccountCommand::List => {
            let store = provider_store()?;
            let listing = gitvane_core::provider_accounts::list(&store)?;
            let mut text = listing
                .accounts
                .iter()
                .map(|entry| {
                    format!(
                        "{}  {}  {}  {}\n{}",
                        entry.account.connection_id,
                        entry.account.kind,
                        entry.account.login,
                        copy::ACCOUNT_SAVED_PROFILE,
                        compatibility_text(entry.compatibility.as_ref()),
                    )
                })
                .chain(listing.unavailable.iter().map(|entry| {
                    format!("{}  unavailable: {}\n", entry.connection_id, entry.detail)
                }))
                .collect::<String>();
            let unopenable = listing.unavailable.iter().any(|entry| {
                entry.credential_store_reason
                    == Some(shared_errors::CredentialStoreUnavailableReason::Unopenable)
            });
            if unopenable {
                text.push_str(crate::reply::sign_in_file_hint().trim_start_matches("; "));
                text.push('\n');
            }
            Output::new("account.provider.list", &listing, text)
        }
        ProviderAccountCommand::Connect {
            kind,
            deployment,
            api_origin,
            web_origin,
            token_env,
            proxy,
            trusted_root_pem_file,
        } => {
            let secret = token(&token_env, &api_origin)?;
            let trusted_root_pem = trusted_root_pem_file.map(trusted_root).transpose()?;
            let request = ProviderConnectRequest {
                kind: kind.into(),
                deployment: deployment.into(),
                api_origin,
                web_origin,
                token: secret.into(),
                token_kind: ProviderTokenKind::PersonalAccess,
                proxy,
                trusted_root_pem,
            };
            let service = provider_service()?;
            let transport = gitvane_core::provider_accounts::connect_transport(&request)?;
            let account = service.connect_with_transport(request, transport).await?;
            Output::new(
                "account.provider.connect",
                &account,
                format!(
                    "{}\n{}",
                    copy::account_connected_as(account.kind, &account.login),
                    compatibility_text(account.compatibility.as_ref())
                ),
            )
        }
        ProviderAccountCommand::Disconnect { connection_id } => {
            provider_service()?.disconnect(&connection_id).await?;
            Output::new(
                "account.provider.disconnect",
                &connection_id,
                format!("{}\n", copy::ACCOUNT_PROVIDER_DISCONNECTED),
            )
        }
        ProviderAccountCommand::Map { connection_id, full_path, remote_id, token_env } => {
            let store = Arc::new(provider_store()?);
            let supplied = token_env
                .map(|name| token(&name, &connection_id))
                .transpose()?
                .map(|secret| providers::contract::auth::ApiToken::from_secret(secret.into_bytes()))
                .transpose()?;
            let session =
                gitvane_core::provider_accounts::Session::open(store, &connection_id, supplied)
                    .await?;
            provider_map_output(
                &session.map_linked_with_remote_id(&full_path, remote_id.as_deref()).await?,
            )
        }
    }
}
