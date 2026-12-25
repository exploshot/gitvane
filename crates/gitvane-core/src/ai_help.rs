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
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::ai_help::{
    AI_HELP_MAX_MATERIAL_BYTES, AI_HELP_MAX_PER_FILE_BYTES, AI_HELP_MAX_QUESTION_BYTES,
    AI_HELP_TEST_QUESTION, AiHelpAccountIdentity, AiHelpConsentState, AiHelpFunction,
    AiHelpProblem, AiHelpService, AiHelpServiceIdentity, AiHelpSettings, MaterialOmission,
    MaterialShortenReason, OmittedMaterial, ShortenedMaterial,
};
use shared_types::endpoint::RepositoryEndpoint;
use store::SqlStore;
use tokio::sync::watch;
use workspace_runtime::agent_run_accounts::account_usable;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::clone_identity::clone_identity;
use workspace_runtime::code_index::{is_secret_path, secret_lines};

const AI_HELP_BLOCKING_OPERATION: &str = "ai_help";
const MATERIAL_BOUNDARY_BYTES: usize = 32;
const PROMPT_SEPARATOR: &str = "\n\n";
const INVALID_MODEL: &str = "choose a nonempty model for every AI help function";
const INVALID_DIRECTORY: &str = "AI help repository path must be UTF-8";
const BYTES_PER_ESTIMATED_TOKEN: usize = 4;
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

struct Connection {
    service: AiHelpServiceIdentity,
    handle: Option<String>,
}

fn connection(store: &SqlStore, settings: &AiHelpSettings) -> Result<Connection> {
    let unusable = || refused(AiHelpRefusal::AccountUnavailable);
    let (address, account, handle) = match &settings.service {
        AiHelpService::Off => return Err(refused(AiHelpRefusal::Off)),
        AiHelpService::Local { address } => {
            validate_ai_help_local_address(address)?;
            (address.clone(), None, None)
        }
        AiHelpService::Account { account } => {
            let registry = store.load_configured_account_registry()?;
            let profile = registry
                .accounts()
                .iter()
                .find(|profile| &profile.id == account && profile.enabled)
                .ok_or_else(unusable)?;
            if !account_usable(profile) {
                return Err(Error::OpenAiKeysDisabled);
            }
            if !ai_help_account_eligible(profile) {
                return Err(unusable());
            }
            let address = profile.credential.service_url(profile.tool).ok_or_else(unusable)?;
            let handle = profile.credential.key_handle().ok_or(Error::ModelKeyMissing)?;
            let account =
                AiHelpAccountIdentity { id: profile.id.clone(), label: profile.label.clone() };
            (address.to_owned(), Some(account), Some(handle.to_owned()))
        }
    };
    if !address_allowed(&address) {
        return Err(refused(AiHelpRefusal::AddressNotAllowed));
    }
    let models = settings.models.clone();
    Ok(Connection { service: AiHelpServiceIdentity { address, account, models }, handle })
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

fn stored_key(handle: Option<&str>) -> Result<Option<ModelSecret>> {
    handle.map(|handle| OsModelKeychain.read(handle)).transpose()
}

async fn keyed_connection(
    store: Arc<SqlStore>,
    settings: AiHelpSettings,
) -> Result<(AiHelpServiceIdentity, Option<ModelSecret>)> {
    blocking(move || {
        let connection = connection(&store, &settings)?;
        let key = stored_key(connection.handle.as_deref())?;
        Ok((connection.service, key))
    })
    .await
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
            connection(&store, &settings)?;
        }
        store::set_ai_help_settings(&store, &settings)
    })
    .await
}

#[derive(Debug, Clone, Serialize)]
pub struct AiHelpStatus {
    pub settings: AiHelpSettings,
    pub service: Option<AiHelpServiceIdentity>,
    pub key_present: Option<bool>,
    pub problem: Option<AiHelpProblem>,
}

fn service_problem(error: Error) -> Result<AiHelpProblem> {
    match error {
        Error::AiHelp { reason: AiHelpRefusal::AccountUnavailable } => {
            Ok(AiHelpProblem::AccountUnavailable)
        }
        Error::AiHelp { reason: AiHelpRefusal::AddressNotAllowed } => {
            Ok(AiHelpProblem::AddressNotAllowed)
        }
        Error::OpenAiKeysDisabled => Ok(AiHelpProblem::OpenAiKeysDisabled),
        Error::ModelKeyMissing => Ok(AiHelpProblem::KeyMissing),
        Error::CredentialStoreUnavailable { .. } => Ok(AiHelpProblem::KeychainUnavailable),
        error => Err(error),
    }
}

fn status(store: &SqlStore, settings: AiHelpSettings) -> Result<AiHelpStatus> {
    if matches!(settings.service, AiHelpService::Off) {
        return Ok(AiHelpStatus {
            settings,
            service: None,
            key_present: Some(false),
            problem: None,
        });
    }
    let connection = match connection(store, &settings) {
        Ok(connection) => connection,
        Err(error) => {
            let problem = Some(service_problem(error)?);
            return Ok(AiHelpStatus { settings, service: None, key_present: None, problem });
        }
    };
    let (key_present, problem) = match connection.handle.as_deref().map(model_key_stored) {
        None => (Some(false), None),
        Some(Ok(true)) => (Some(true), None),
        Some(Ok(false)) => (Some(false), Some(AiHelpProblem::KeyMissing)),
        Some(Err(error)) => (None, Some(service_problem(error)?)),
    };
    Ok(AiHelpStatus { settings, service: Some(connection.service), key_present, problem })
}

pub async fn ai_help_status(store: Arc<SqlStore>) -> Result<AiHelpStatus> {
    blocking(move || {
        let settings = store::get_ai_help_settings(&store)?;
        status(&store, settings)
    })
    .await
}

pub async fn ai_help_service(store: Arc<SqlStore>) -> Result<AiHelpServiceIdentity> {
    blocking(move || {
        let settings = store::get_ai_help_settings(&store)?;
        Ok(connection(&store, &settings)?.service)
    })
    .await
}

pub async fn list_ai_help_models(
    store: Arc<SqlStore>,
    cancel: watch::Receiver<bool>,
) -> Result<Vec<String>> {
    let settings = ai_help_settings(Arc::clone(&store)).await?;
    let (service, key) = keyed_connection(store, settings).await?;
    let mut cancel = cancel;
    list_models(&service.address, key.as_ref(), &mut cancel).await
}

type ConsentKey = (String, String, Option<AccountId>);

fn consent_key(service: &AiHelpServiceIdentity, model: &str) -> Result<String> {
    let account = service.account.as_ref().map(|account| &account.id);
    serde_json::to_string(&(&service.address, model, account))
        .map_err(|error| Error::Validation { reason: error.to_string() })
}

struct RepositoryClone {
    directory: String,
    identity: String,
}

fn repository_directory(repository: &RepositoryEndpoint) -> Result<String> {
    let path = repository.local_path().ok_or_else(|| refused(AiHelpRefusal::RemoteRepository))?;
    git_engine::discover_repository_root(path, false)?
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::Validation { reason: INVALID_DIRECTORY.to_owned() })
}

fn repository_clone(directory: String) -> Result<RepositoryClone> {
    let identity = clone_identity(Path::new(&directory))?
        .ok_or_else(|| refused(AiHelpRefusal::CreationTimeUnavailable))?;
    Ok(RepositoryClone { directory, identity })
}

fn consent_state(
    store: &SqlStore,
    clone: &RepositoryClone,
    consent_key: &str,
) -> Result<AiHelpConsentState> {
    match store::get_ai_help_consent(store, &clone.directory, &clone.identity, consent_key)? {
        Some(true) => Ok(AiHelpConsentState::Granted),
        Some(false) => Ok(AiHelpConsentState::Declined),
        None => Ok(AiHelpConsentState::NeedsConsent),
    }
}

pub async fn set_ai_help_consent(
    store: Arc<SqlStore>,
    repository: RepositoryEndpoint,
    shown: AiHelpServiceIdentity,
    granted: bool,
) -> Result<()> {
    blocking(move || {
        let settings = store::get_ai_help_settings(&store)?;
        if connection(&store, &settings)?.service != shown {
            return Err(refused(AiHelpRefusal::ServiceChanged));
        }
        if shown.account.is_none() {
            return Err(refused(AiHelpRefusal::ConsentNotNeeded));
        }
        let clone = repository_clone(repository_directory(&repository)?)?;
        for model in shown.models.distinct_models() {
            store::set_ai_help_consent(
                &store,
                &clone.directory,
                &clone.identity,
                &consent_key(&shown, model)?,
                granted,
                now_ms()?,
            )?;
        }
        Ok(())
    })
    .await
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AiHelpConsentRecord {
    pub repository_directory: String,
    pub address: String,
    pub model: String,
    pub account_label: Option<String>,
    pub service_identity: String,
    pub set_at_ms: i64,
    pub granted: bool,
}

pub async fn list_ai_help_consents(store: Arc<SqlStore>) -> Result<Vec<AiHelpConsentRecord>> {
    blocking(move || {
        let registry = store.load_configured_account_registry()?;
        store::list_ai_help_consents(&store)?
            .into_iter()
            .map(|(repository_directory, record)| {
                let (address, model, account): ConsentKey =
                    serde_json::from_str(&record.service_identity)
                        .map_err(|error| Error::Validation { reason: error.to_string() })?;
                let account_label = registry
                    .accounts()
                    .iter()
                    .find(|profile| Some(&profile.id) == account.as_ref())
                    .map(|profile| profile.label.clone());
                Ok(AiHelpConsentRecord {
                    repository_directory,
                    address,
                    model,
                    account_label,
                    service_identity: record.service_identity,
                    set_at_ms: record.set_at_ms,
                    granted: record.granted,
                })
            })
            .collect()
    })
    .await
}

pub async fn revoke_ai_help_consent(
    store: Arc<SqlStore>,
    repository_directory: String,
    service_identity: String,
) -> Result<()> {
    blocking(move || {
        store::delete_ai_help_consent(&store, &repository_directory, &service_identity).map(|_| ())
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
    pub included: Vec<String>,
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
    let included = items
        .into_iter()
        .zip(&encoded)
        .filter(|(_, encoded)| !encoded.is_empty())
        .map(|(item, _)| item.path)
        .collect();
    Ok(CollectedMaterial { text, included, omitted, shortened })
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
    pub repository: RepositoryEndpoint,
    pub function: AiHelpFunction,
    pub instruction: String,
    pub material: Vec<MaterialCandidate>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AiHelpRequestDetails {
    pub repository_directory: String,
    pub function: AiHelpFunction,
    pub service: AiHelpServiceIdentity,
    pub model: String,
    pub prompt: String,
    pub included: Vec<String>,
    pub omitted: Vec<OmittedMaterial>,
    pub shortened: Vec<ShortenedMaterial>,
    pub request_bytes: usize,
    pub estimated_tokens: usize,
    pub local: bool,
    pub may_cost_money: bool,
    pub size_must_be_shown: bool,
    pub consent: AiHelpConsentState,
}

#[derive(Debug, Clone, Serialize)]
#[serde(transparent)]
pub struct AiHelpPreparedRequest {
    details: AiHelpRequestDetails,
}

impl AiHelpPreparedRequest {
    pub fn details(&self) -> &AiHelpRequestDetails {
        &self.details
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AiHelpAskResponse {
    pub text: String,
    pub model: String,
    pub elapsed_ms: u64,
    pub cut_off: bool,
}

pub async fn prepare(
    store: Arc<SqlStore>,
    request: AiHelpAskRequest,
) -> Result<AiHelpPreparedRequest> {
    blocking(move || prepared(&store, request)).await
}

fn prepared(store: &SqlStore, request: AiHelpAskRequest) -> Result<AiHelpPreparedRequest> {
    if request.instruction.len() > AI_HELP_MAX_QUESTION_BYTES {
        return Err(refused(AiHelpRefusal::InstructionTooLarge));
    }
    let service = connection(store, &store::get_ai_help_settings(store)?)?.service;
    let model = service.models.model_for(request.function).to_owned();
    let repository_directory = repository_directory(&request.repository)?;
    let may_cost_money = may_cost_money(&service.address)?;
    let (consent, size_must_be_shown) = if service.account.is_none() {
        (AiHelpConsentState::NotRequired, may_cost_money)
    } else {
        let clone = repository_clone(repository_directory.clone())?;
        let key = consent_key(&service, &model)?;
        let used =
            store::ai_help_paid_use_recorded(store, &clone.directory, &clone.identity, &key)?;
        (consent_state(store, &clone, &key)?, may_cost_money && !used)
    };
    let collected = collect_material(
        request.material,
        AI_HELP_MAX_MATERIAL_BYTES
            .saturating_sub(request.instruction.len() + PROMPT_SEPARATOR.len()),
    )?;
    let prompt = compose_prompt(&request.instruction, &collected.text)?;
    Ok(AiHelpPreparedRequest {
        details: AiHelpRequestDetails {
            repository_directory,
            function: request.function,
            local: is_loopback_address(&service.address)?,
            service,
            model,
            request_bytes: prompt.len(),
            estimated_tokens: prompt.len().div_ceil(BYTES_PER_ESTIMATED_TOKEN),
            prompt,
            included: collected.included,
            omitted: collected.omitted,
            shortened: collected.shortened,
            may_cost_money,
            size_must_be_shown,
            consent,
        },
    })
}

fn release_key(store: &SqlStore, details: &AiHelpRequestDetails) -> Result<Option<ModelSecret>> {
    let connection = connection(store, &store::get_ai_help_settings(store)?)?;
    if connection.service != details.service {
        return Err(refused(AiHelpRefusal::ServiceChanged));
    }
    if details.service.account.is_none() {
        return Ok(None);
    }
    let clone = repository_clone(details.repository_directory.clone())?;
    let consent_key = consent_key(&details.service, &details.model)?;
    match consent_state(store, &clone, &consent_key)? {
        AiHelpConsentState::Granted | AiHelpConsentState::NotRequired => {}
        AiHelpConsentState::Declined => return Err(refused(AiHelpRefusal::ConsentDeclined)),
        AiHelpConsentState::NeedsConsent => return Err(refused(AiHelpRefusal::ConsentRequired)),
    }
    let key = stored_key(connection.handle.as_deref())?;
    if details.may_cost_money {
        store::record_ai_help_paid_use(store, &clone.directory, &clone.identity, &consent_key)?;
    }
    Ok(key)
}

pub async fn send(
    store: Arc<SqlStore>,
    prepared: AiHelpPreparedRequest,
    mut cancel: watch::Receiver<bool>,
) -> Result<AiHelpAskResponse> {
    if *cancel.borrow() {
        return Err(refused(AiHelpRefusal::Cancelled));
    }
    let details = prepared.details;
    let (details, key) = blocking(move || {
        let key = release_key(&store, &details)?;
        Ok((details, key))
    })
    .await?;
    let answer: AiHelpAnswer = ask_question(
        &details.service.address,
        key.as_ref(),
        &details.model,
        &details.prompt,
        &mut cancel,
    )
    .await?;
    Ok(AiHelpAskResponse {
        text: answer.text,
        model: answer.model,
        elapsed_ms: millis_of(answer.elapsed),
        cut_off: answer.cut_off,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct AiHelpTestAnswer {
    pub model: String,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AiHelpTestReport {
    pub answers: Vec<AiHelpTestAnswer>,
    pub paid: bool,
    pub local: bool,
}

pub async fn test_ai_help_connection(
    store: Arc<SqlStore>,
    cancel: watch::Receiver<bool>,
) -> Result<AiHelpTestReport> {
    let settings = ai_help_settings(Arc::clone(&store)).await?;
    test_ai_help_connection_with_settings(store, settings, cancel).await
}

pub async fn test_ai_help_connection_with_settings(
    store: Arc<SqlStore>,
    settings: AiHelpSettings,
    mut cancel: watch::Receiver<bool>,
) -> Result<AiHelpTestReport> {
    let (service, key) = keyed_connection(store, settings).await?;
    let models = service.models.distinct_models();
    let mut answers = Vec::with_capacity(models.len());
    for model in &models {
        let answer =
            ask_question(&service.address, key.as_ref(), model, AI_HELP_TEST_QUESTION, &mut cancel)
                .await
                .map_err(|error| match error {
                    Error::AiHelp { reason: AiHelpRefusal::Cancelled } => error,
                    error if models.len() == 1 => error,
                    error => {
                        Error::AiHelpModel { model: (*model).to_owned(), source: Box::new(error) }
                    }
                })?;
        answers
            .push(AiHelpTestAnswer { model: answer.model, elapsed_ms: millis_of(answer.elapsed) });
    }
    Ok(AiHelpTestReport {
        answers,
        paid: may_cost_money(&service.address)?,
        local: is_loopback_address(&service.address)?,
    })
}
