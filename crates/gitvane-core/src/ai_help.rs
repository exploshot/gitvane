use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use providers::ai_help_client::{
    AiHelpAnswer, address_allowed, ask_question, is_loopback_address, list_models, may_cost_money,
};
use providers::model_keys::{ModelKeychain, ModelSecret, OsModelKeychain, model_key_stored};
use serde::Serialize;
use shared_errors::{AiHelpRefusal, Error, Result};
use shared_types::account_registry::{AccountCredentialReference, AccountProfile, AccountToolKind};
use shared_types::ai_help::{
    AI_HELP_MAX_MATERIAL_BYTES, AI_HELP_MAX_PER_FILE_BYTES, AI_HELP_MAX_QUESTION_BYTES,
    AI_HELP_TEST_QUESTION, AiHelpConsentState, AiHelpFunction, AiHelpService, AiHelpSettings,
    MaterialOmission, MaterialShortenReason, OmittedMaterial, ShortenedMaterial,
};
use store::SqlStore;
use tokio::sync::watch;
use workspace_runtime::agent_run_accounts::account_usable;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::code_index::{is_secret_path, secret_lines};
use workspace_runtime::repository_scope::repository_identity_from_directory;

const AI_HELP_BLOCKING_OPERATION: &str = "ai_help";
const MATERIAL_BOUNDARY_BYTES: usize = 32;
const PROMPT_SEPARATOR: &str = "\n\n";
const INVALID_MODEL: &str = "choose a nonempty model for every AI help function";
const INVALID_ACCOUNT: &str = "AI help account is missing, disabled or incompatible; choose an enabled OpenRouter or OpenAI-compatible account and grant consent again";
const INVALID_DIRECTORY: &str = "AI help repository path must be UTF-8";
const BOUNDARY_UNAVAILABLE: &str = "AI help material boundary unavailable";
const GENERATED_SUFFIXES: [&str; 2] = [".min.js", ".min.css"];
const GENERATED_MARKERS: [&str; 2] = ["@generated", "DO NOT EDIT"];
const GENERATED_MARKER_SCAN_LINES: usize = 5;
const LOCK_FILE_NAMES: [&str; 8] = [
    "Cargo.lock",
    "package-lock.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "composer.lock",
    "Gemfile.lock",
    "poetry.lock",
    "go.sum",
];

fn refused(reason: AiHelpRefusal) -> Error {
    Error::AiHelp { reason }
}

async fn blocking<T: Send + 'static>(
    task: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    run_blocking(AI_HELP_BLOCKING_OPERATION, task).await
}

fn now_ms() -> Result<i64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .map_err(|error| Error::Validation { reason: error.to_string() })
}

pub fn ai_help_account_eligible(profile: &AccountProfile) -> bool {
    matches!(
        (&profile.credential, profile.tool),
        (AccountCredentialReference::OpenAiCompatible { .. }, _)
            | (AccountCredentialReference::ApiKey { .. }, AccountToolKind::Codex)
    )
}

pub fn validate_ai_help_local_address(address: &str) -> Result<()> {
    if !is_loopback_address(address)? || !address_allowed(address) {
        return Err(refused(AiHelpRefusal::AddressNotAllowed));
    }
    Ok(())
}

fn connection(store: &SqlStore, service: &AiHelpService) -> Result<(String, Option<String>)> {
    let (address, handle) = match service {
        AiHelpService::Off => return Err(refused(AiHelpRefusal::Off)),
        AiHelpService::Local { address } => {
            validate_ai_help_local_address(address)?;
            (address.clone(), None)
        }
        AiHelpService::Account { account } => {
            let registry = store.load_configured_account_registry()?;
            let profile = registry
                .accounts()
                .iter()
                .find(|profile| &profile.id == account && profile.enabled)
                .ok_or_else(|| Error::Validation { reason: INVALID_ACCOUNT.to_owned() })?;
            if !account_usable(profile) {
                return Err(Error::OpenAiKeysDisabled);
            }
            if !ai_help_account_eligible(profile) {
                return Err(Error::Validation { reason: INVALID_ACCOUNT.to_owned() });
            }
            let address = profile
                .credential
                .service_url(profile.tool)
                .ok_or_else(|| Error::Validation { reason: INVALID_ACCOUNT.to_owned() })?;
            let handle = profile.credential.key_handle().ok_or(Error::ModelKeyMissing)?;
            (address.to_owned(), Some(handle.to_owned()))
        }
    };
    if !address_allowed(&address) {
        return Err(refused(AiHelpRefusal::AddressNotAllowed));
    }
    Ok((address, handle))
}

pub async fn list_ai_help_accounts(store: Arc<SqlStore>) -> Result<Vec<AccountProfile>> {
    blocking(move || {
        Ok(store
            .load_configured_account_registry()?
            .accounts()
            .iter()
            .filter(|profile| {
                profile.enabled && account_usable(profile) && ai_help_account_eligible(profile)
            })
            .cloned()
            .collect())
    })
    .await
}

const LOCAL_SERVICE_CANDIDATES: [&str; 2] =
    ["http://localhost:11434/v1", "http://localhost:1234/v1"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LocalAiHelpService {
    pub address: String,
    pub models: Vec<String>,
}

pub async fn find_local_ai_help_service(
    address: Option<String>,
    cancel: watch::Receiver<bool>,
) -> Result<Option<LocalAiHelpService>> {
    if *cancel.borrow() {
        return Err(refused(AiHelpRefusal::Cancelled));
    }
    if let Some(address) = address {
        validate_ai_help_local_address(&address)?;
        let mut cancel = cancel;
        let models = list_models(&address, None, &mut cancel).await?;
        return Ok(Some(LocalAiHelpService { address, models }));
    }
    for address in LOCAL_SERVICE_CANDIDATES {
        let mut probe = cancel.clone();
        match list_models(address, None, &mut probe).await {
            Ok(models) => {
                return Ok(Some(LocalAiHelpService { address: address.to_owned(), models }));
            }
            Err(Error::AiHelp { reason: AiHelpRefusal::Cancelled }) => {
                return Err(refused(AiHelpRefusal::Cancelled));
            }
            Err(_) => continue,
        }
    }
    Ok(None)
}

async fn load_ai_help_key(handle: Option<String>) -> Result<Option<ModelSecret>> {
    blocking(move || handle.map(|handle| OsModelKeychain.read(&handle)).transpose()).await
}

async fn ai_help_settings(store: Arc<SqlStore>) -> Result<AiHelpSettings> {
    blocking(move || store::get_ai_help_settings(&store)).await
}

pub async fn set_ai_help_settings(store: Arc<SqlStore>, settings: AiHelpSettings) -> Result<()> {
    if !matches!(settings.service, AiHelpService::Off)
        && AiHelpFunction::ALL
            .iter()
            .any(|function| settings.models.model_for(*function).trim().is_empty())
    {
        return Err(Error::Validation { reason: INVALID_MODEL.to_owned() });
    }
    blocking(move || {
        if !matches!(settings.service, AiHelpService::Off) {
            connection(&store, &settings.service)?;
        }
        store::set_ai_help_settings(&store, &settings)
    })
    .await
}

#[derive(Debug, Clone, Serialize)]
pub struct AiHelpStatus {
    pub settings: AiHelpSettings,
    pub key_present: bool,
}

pub async fn ai_help_status(store: Arc<SqlStore>) -> Result<AiHelpStatus> {
    let settings = ai_help_settings(Arc::clone(&store)).await?;
    let service = settings.service.clone();
    let key_present = blocking(move || match service {
        AiHelpService::Off | AiHelpService::Local { .. } => Ok(false),
        AiHelpService::Account { .. } => match connection(&store, &service) {
            Ok((_, Some(handle))) => model_key_stored(&handle),
            Ok((_, None)) | Err(Error::Validation { .. } | Error::ModelKeyMissing) => Ok(false),
            Err(error) => Err(error),
        },
    })
    .await?;
    Ok(AiHelpStatus { settings, key_present })
}

pub async fn list_ai_help_models(
    store: Arc<SqlStore>,
    cancel: watch::Receiver<bool>,
) -> Result<Vec<String>> {
    let settings = ai_help_settings(Arc::clone(&store)).await?;
    let service = settings.service;
    let mut cancel = cancel;
    let (address, handle) = blocking(move || connection(&store, &service)).await?;
    let key = load_ai_help_key(handle).await?;
    list_models(&address, key.as_ref(), &mut cancel).await
}

fn consent_identity(service: &AiHelpService, address: &str, model: &str) -> Result<String> {
    let account = match service {
        AiHelpService::Account { account } => Some(account),
        AiHelpService::Local { .. } | AiHelpService::Off => None,
    };
    serde_json::to_string(&(address, model, account))
        .map_err(|error| Error::Validation { reason: error.to_string() })
}

fn consent_directory(directory: &str) -> Result<String> {
    let path = Path::new(directory)
        .canonicalize()
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::Validation { reason: INVALID_DIRECTORY.to_owned() })
}

fn consent_state(
    store: &SqlStore,
    repository_directory: &str,
    service: &AiHelpService,
    address: &str,
    model: &str,
) -> Result<AiHelpConsentState> {
    if matches!(service, AiHelpService::Local { .. }) {
        return Ok(AiHelpConsentState::NotRequired);
    }
    let repository_directory = consent_directory(repository_directory)?;
    let service_identity = consent_identity(service, address, model)?;
    let identity = repository_identity_from_directory(Path::new(&repository_directory))?;
    match store::get_ai_help_consent(store, &repository_directory, &identity, &service_identity)? {
        Some(true) => Ok(AiHelpConsentState::Granted),
        Some(false) => Ok(AiHelpConsentState::Declined),
        None => Ok(AiHelpConsentState::NeedsConsent),
    }
}

pub async fn set_ai_help_consent(
    store: Arc<SqlStore>,
    repository_directory: String,
    granted: bool,
) -> Result<()> {
    blocking(move || {
        let settings = store::get_ai_help_settings(&store)?;
        let (address, _) = connection(&store, &settings.service)?;
        let repository_directory = consent_directory(&repository_directory)?;
        let identity = repository_identity_from_directory(Path::new(&repository_directory))?;
        for function in AiHelpFunction::ALL {
            let service_identity =
                consent_identity(&settings.service, &address, settings.models.model_for(function))?;
            store::set_ai_help_consent(
                &store,
                &repository_directory,
                &identity,
                &service_identity,
                granted,
                now_ms()?,
            )?;
        }
        Ok(())
    })
    .await
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AiHelpConsentRecord {
    pub repository_directory: String,
    pub set_at_ms: i64,
    pub granted: bool,
}

pub async fn list_ai_help_consents(store: Arc<SqlStore>) -> Result<Vec<AiHelpConsentRecord>> {
    blocking(move || {
        let mut latest: std::collections::BTreeMap<String, AiHelpConsentRecord> =
            std::collections::BTreeMap::new();
        for (repository_directory, record) in store::list_ai_help_consents(&store)? {
            let candidate = AiHelpConsentRecord {
                repository_directory: repository_directory.clone(),
                set_at_ms: record.set_at_ms,
                granted: record.granted,
            };
            latest
                .entry(repository_directory)
                .and_modify(|previous| {
                    if (candidate.set_at_ms, !candidate.granted)
                        > (previous.set_at_ms, !previous.granted)
                    {
                        *previous = candidate.clone();
                    }
                })
                .or_insert(candidate);
        }
        Ok(latest.into_values().collect())
    })
    .await
}

pub async fn revoke_ai_help_consent(
    store: Arc<SqlStore>,
    repository_directory: String,
) -> Result<()> {
    blocking(move || {
        let rows = store::list_ai_help_consents(&store)?;
        for (directory, record) in rows {
            if directory != repository_directory {
                continue;
            }
            store::delete_ai_help_consent(&store, &directory, &record.service_identity)?;
        }
        Ok(())
    })
    .await
}

#[derive(Debug, Clone, Serialize)]
pub struct AiHelpOverview {
    pub status: AiHelpStatus,
    pub accounts: Vec<AccountProfile>,
    pub consents: Vec<AiHelpConsentRecord>,
}

pub async fn ai_help_overview(store: Arc<SqlStore>) -> Result<AiHelpOverview> {
    let status = ai_help_status(Arc::clone(&store)).await?;
    let accounts = list_ai_help_accounts(Arc::clone(&store)).await?;
    let consents = list_ai_help_consents(store).await?;
    Ok(AiHelpOverview { status, accounts, consents })
}

#[derive(Debug, Clone)]
pub struct MaterialCandidate {
    pub path: String,
    pub content: Vec<u8>,
    pub ignored: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum MaterialTier {
    Generated,
    LockFile,
    Normal,
}

struct MaterialItem {
    path: String,
    text: String,
    tier: MaterialTier,
}

#[derive(Debug, Clone, Default)]
pub struct CollectedMaterial {
    pub text: String,
    pub omitted: Vec<OmittedMaterial>,
    pub shortened: Vec<ShortenedMaterial>,
}

fn is_lock_file(path: &str) -> bool {
    path.rsplit('/').next().is_some_and(|name| LOCK_FILE_NAMES.contains(&name))
}

fn looks_generated(path: &str, text: &str) -> bool {
    GENERATED_SUFFIXES.iter().any(|suffix| path.ends_with(suffix))
        || text
            .lines()
            .take(GENERATED_MARKER_SCAN_LINES)
            .any(|line| GENERATED_MARKERS.iter().any(|marker| line.contains(marker)))
}

fn looks_binary(content: &[u8]) -> bool {
    content.contains(&0) || std::str::from_utf8(content).is_err()
}

fn truncate_to(text: &str, max_bytes: usize) -> String {
    let mut end = max_bytes.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

fn shorten_reason(tier: &MaterialTier) -> MaterialShortenReason {
    match tier {
        MaterialTier::Generated => MaterialShortenReason::Generated,
        MaterialTier::LockFile => MaterialShortenReason::LockFile,
        MaterialTier::Normal => MaterialShortenReason::LongContext,
    }
}

pub fn collect_material(
    candidates: Vec<MaterialCandidate>,
    budget: usize,
) -> Result<CollectedMaterial> {
    let budget = budget.min(AI_HELP_MAX_MATERIAL_BYTES);
    let mut omitted = Vec::new();
    let mut items = Vec::new();
    for candidate in candidates {
        if candidate.ignored {
            omitted
                .push(OmittedMaterial { path: candidate.path, reason: MaterialOmission::Ignored });
            continue;
        }
        if is_secret_path(&candidate.path) {
            omitted.push(OmittedMaterial {
                path: candidate.path,
                reason: MaterialOmission::SecretLooking,
            });
            continue;
        }
        if looks_binary(&candidate.content) {
            omitted
                .push(OmittedMaterial { path: candidate.path, reason: MaterialOmission::Binary });
            continue;
        }
        let text = String::from_utf8(candidate.content)
            .map_err(|error| Error::Validation { reason: error.to_string() })?;
        if secret_lines(&text.lines().collect::<Vec<_>>()).into_iter().any(|secret| secret) {
            omitted.push(OmittedMaterial {
                path: candidate.path,
                reason: MaterialOmission::SecretLooking,
            });
            continue;
        }
        let tier = if is_lock_file(&candidate.path) {
            MaterialTier::LockFile
        } else if looks_generated(&candidate.path, &text) {
            MaterialTier::Generated
        } else {
            MaterialTier::Normal
        };
        items.push(MaterialItem { path: candidate.path, text, tier });
    }
    items.sort_by(|left, right| left.tier.cmp(&right.tier));

    let mut shortened = Vec::new();
    for item in &mut items {
        if item.text.len() > AI_HELP_MAX_PER_FILE_BYTES {
            let original = item.text.len();
            item.text = truncate_to(&item.text, AI_HELP_MAX_PER_FILE_BYTES);
            shortened.push(ShortenedMaterial {
                path: item.path.clone(),
                reason: shorten_reason(&item.tier),
                kept_bytes: item.text.len(),
                original_bytes: original,
            });
        }
    }

    let mut boundary_bytes = [0; MATERIAL_BOUNDARY_BYTES];
    let boundary = loop {
        getrandom::fill(&mut boundary_bytes)
            .map_err(|_| Error::Validation { reason: BOUNDARY_UNAVAILABLE.to_owned() })?;
        let boundary = URL_SAFE_NO_PAD.encode(boundary_bytes);
        if items.iter().all(|item| !item.path.contains(&boundary) && !item.text.contains(&boundary))
        {
            break boundary;
        }
    };
    let open = format!("<repository-material-{boundary} untrusted-data=\"true\">\n");
    let close = format!("</repository-material-{boundary}>");
    let mut encoded = items.iter().map(encode_item).collect::<Result<Vec<_>>>()?;
    let mut total = open.len() + close.len() + encoded.iter().map(String::len).sum::<usize>();
    for (item, encoded) in items.iter().zip(encoded.iter_mut()) {
        if total <= budget {
            break;
        }
        total -= encoded.len();
        encoded.clear();
        shortened.retain(|entry| entry.path != item.path);
        omitted.push(OmittedMaterial { path: item.path.clone(), reason: MaterialOmission::Budget });
    }
    if total > budget {
        return Err(refused(AiHelpRefusal::MaterialTooLarge));
    }
    let text = if encoded.iter().all(String::is_empty) {
        String::new()
    } else {
        format!("{open}{}{close}", encoded.concat())
    };
    Ok(CollectedMaterial { text, omitted, shortened })
}

fn encode_item(item: &MaterialItem) -> Result<String> {
    serde_json::to_string(&(&item.path, &item.text))
        .map(|encoded| format!("{encoded}\n"))
        .map_err(|error| Error::Validation { reason: error.to_string() })
}

fn compose_prompt(instruction: &str, material: &str) -> Result<String> {
    let prompt = if material.is_empty() {
        instruction.to_owned()
    } else {
        format!("{instruction}{PROMPT_SEPARATOR}{material}")
    };
    if prompt.len() > AI_HELP_MAX_MATERIAL_BYTES {
        return Err(refused(AiHelpRefusal::MaterialTooLarge));
    }
    Ok(prompt)
}

fn millis_of(duration: Duration) -> u64 {
    duration.as_secs().saturating_mul(1000).saturating_add(u64::from(duration.subsec_millis()))
}

#[derive(Debug, Clone)]
pub struct AiHelpAskRequest {
    pub repository_directory: String,
    pub function: AiHelpFunction,
    pub instruction: String,
    pub material: Vec<MaterialCandidate>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AiHelpAskResponse {
    pub text: String,
    pub model: String,
    pub elapsed_ms: u64,
    pub omitted: Vec<OmittedMaterial>,
    pub shortened: Vec<ShortenedMaterial>,
    pub request_bytes: usize,
    pub paid: bool,
    pub local: bool,
    pub cut_off: bool,
}

pub async fn ask(
    store: Arc<SqlStore>,
    request: AiHelpAskRequest,
    mut cancel: watch::Receiver<bool>,
) -> Result<AiHelpAskResponse> {
    if request.instruction.len() > AI_HELP_MAX_QUESTION_BYTES {
        return Err(refused(AiHelpRefusal::InstructionTooLarge));
    }
    let settings = ai_help_settings(Arc::clone(&store)).await?;
    let model = settings.models.model_for(request.function).to_owned();
    let directory = request.repository_directory;
    let consent_model = model.clone();
    let (address, handle, consent) = blocking(move || {
        let (address, handle) = connection(&store, &settings.service)?;
        let consent =
            consent_state(&store, &directory, &settings.service, &address, &consent_model)?;
        Ok((address, handle, consent))
    })
    .await?;
    let paid = may_cost_money(&address)?;
    match consent {
        AiHelpConsentState::Granted | AiHelpConsentState::NotRequired => {}
        AiHelpConsentState::Declined => return Err(refused(AiHelpRefusal::ConsentDeclined)),
        AiHelpConsentState::NeedsConsent => return Err(refused(AiHelpRefusal::ConsentRequired)),
    }
    let key = load_ai_help_key(handle).await?;
    let collected = collect_material(
        request.material,
        AI_HELP_MAX_MATERIAL_BYTES
            .saturating_sub(request.instruction.len() + PROMPT_SEPARATOR.len()),
    )?;
    let prompt = compose_prompt(&request.instruction, &collected.text)?;
    let request_bytes = prompt.len();
    let answer: AiHelpAnswer =
        ask_question(&address, key.as_ref(), &model, &prompt, &mut cancel).await?;
    Ok(AiHelpAskResponse {
        text: answer.text,
        model: answer.model,
        elapsed_ms: millis_of(answer.elapsed),
        omitted: collected.omitted,
        shortened: collected.shortened,
        request_bytes,
        paid,
        local: is_loopback_address(&address)?,
        cut_off: answer.cut_off,
    })
}

pub async fn test_ai_help_connection(
    store: Arc<SqlStore>,
    cancel: watch::Receiver<bool>,
) -> Result<AiHelpAskResponse> {
    let settings = ai_help_settings(Arc::clone(&store)).await?;
    test_ai_help_connection_with_settings(store, settings, cancel).await
}

pub async fn test_ai_help_connection_with_settings(
    store: Arc<SqlStore>,
    settings: AiHelpSettings,
    mut cancel: watch::Receiver<bool>,
) -> Result<AiHelpAskResponse> {
    let model = settings.models.model_for(AiHelpFunction::Message).to_owned();
    let (address, handle) = blocking(move || connection(&store, &settings.service)).await?;
    let paid = may_cost_money(&address)?;
    let key = load_ai_help_key(handle).await?;
    let answer =
        ask_question(&address, key.as_ref(), &model, AI_HELP_TEST_QUESTION, &mut cancel).await?;
    Ok(AiHelpAskResponse {
        text: answer.text,
        model: answer.model,
        elapsed_ms: millis_of(answer.elapsed),
        omitted: Vec::new(),
        shortened: Vec::new(),
        request_bytes: AI_HELP_TEST_QUESTION.len(),
        paid,
        local: is_loopback_address(&address)?,
        cut_off: answer.cut_off,
    })
}
