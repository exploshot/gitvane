use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use providers::ai_help_client::{
    AiHelpAnswer, address_allowed, ai_help_key_handle, ask_question, is_loopback_address,
    list_models, may_cost_money,
};
use providers::model_keys::{
    ModelKeychain, ModelSecret, OsModelKeychain, model_key_stored, store_model_key,
};
use serde::Serialize;
use shared_errors::{AiHelpRefusal, Error, Result};
use shared_types::account_registry::OPENROUTER_SERVICE_URL;
use shared_types::ai_help::{
    AI_HELP_MAX_MATERIAL_BYTES, AI_HELP_MAX_PER_FILE_BYTES, AI_HELP_MAX_QUESTION_BYTES,
    AI_HELP_TEST_QUESTION, AiHelpConsentState, AiHelpFunction, AiHelpService, AiHelpSettings,
    MaterialOmission, MaterialShortenReason, OmittedMaterial, ShortenedMaterial,
};
use store::SqlStore;
use tokio::sync::watch;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::code_index::{is_secret_path, secret_lines};
use workspace_runtime::repository_scope::repository_identity_from_directory;

const AI_HELP_BLOCKING_OPERATION: &str = "ai_help";
const MATERIAL_BOUNDARY_BYTES: usize = 32;
const PROMPT_SEPARATOR: &str = "\n\n";
const INVALID_MODEL: &str = "choose a nonempty model for every AI help function";
const INVALID_ACCOUNT: &str = "choose an enabled OpenRouter model account";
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

fn service_address(service: &AiHelpService) -> Option<&str> {
    match service {
        AiHelpService::Local { address } | AiHelpService::Compatible { address } => {
            Some(address.as_str())
        }
        AiHelpService::OpenRouter { .. } => Some(OPENROUTER_SERVICE_URL),
        AiHelpService::Off => None,
    }
}

fn key_handle(store: &SqlStore, service: &AiHelpService) -> Result<Option<String>> {
    match service {
        AiHelpService::Off => Ok(None),
        AiHelpService::OpenRouter { account } => {
            let registry = store.load_configured_account_registry()?;
            let profile = registry
                .accounts()
                .iter()
                .find(|profile| &profile.id == account && profile.enabled)
                .ok_or_else(|| Error::Validation { reason: INVALID_ACCOUNT.to_owned() })?;
            if profile.credential.service_url(profile.tool) != Some(OPENROUTER_SERVICE_URL) {
                return Err(Error::Validation { reason: INVALID_ACCOUNT.to_owned() });
            }
            let handle = profile
                .credential
                .key_handle()
                .ok_or_else(|| Error::Validation { reason: INVALID_ACCOUNT.to_owned() })?;
            Ok(Some(handle.to_owned()))
        }
        AiHelpService::Local { address } | AiHelpService::Compatible { address } => {
            ai_help_key_handle(address).map(Some)
        }
    }
}

async fn load_ai_help_key(
    store: Arc<SqlStore>,
    service: AiHelpService,
) -> Result<Option<ModelSecret>> {
    blocking(move || {
        let Some(handle) = key_handle(&store, &service)? else { return Ok(None) };
        if model_key_stored(&handle)? {
            Ok(Some(OsModelKeychain.read(&handle)?))
        } else if matches!(service, AiHelpService::OpenRouter { .. }) {
            Err(Error::ModelKeyMissing)
        } else {
            Ok(None)
        }
    })
    .await
}

pub async fn ai_help_settings(store: Arc<SqlStore>) -> Result<AiHelpSettings> {
    blocking(move || store::get_ai_help_settings(&store)).await
}

pub async fn set_ai_help_settings(
    store: Arc<SqlStore>,
    settings: AiHelpSettings,
    secret: Option<ModelSecret>,
) -> Result<()> {
    if let Some(address) = service_address(&settings.service) {
        if !address_allowed(address) {
            return Err(refused(AiHelpRefusal::AddressNotAllowed));
        }
        if matches!(settings.service, AiHelpService::Local { .. }) && !is_loopback_address(address)?
        {
            return Err(refused(AiHelpRefusal::AddressNotAllowed));
        }
        if AiHelpFunction::ALL
            .iter()
            .any(|function| settings.models.model_for(*function).trim().is_empty())
        {
            return Err(Error::Validation { reason: INVALID_MODEL.to_owned() });
        }
    }
    blocking(move || {
        let handle = key_handle(&store, &settings.service)?;
        if let Some(secret) = secret {
            if matches!(settings.service, AiHelpService::Off | AiHelpService::OpenRouter { .. }) {
                return Err(Error::Validation { reason: INVALID_ACCOUNT.to_owned() });
            }
            store_model_key(&handle.ok_or(Error::ModelKeyMissing)?, &secret)?;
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
    let key_present = blocking(move || match key_handle(&store, &service)? {
        Some(handle) => model_key_stored(&handle),
        None => Ok(false),
    })
    .await?;
    Ok(AiHelpStatus { settings, key_present })
}

pub async fn list_ai_help_models(
    store: Arc<SqlStore>,
    mut cancel: watch::Receiver<bool>,
) -> Result<Vec<String>> {
    let settings = ai_help_settings(Arc::clone(&store)).await?;
    let address = active_address(&settings.service)?;
    let key = load_ai_help_key(store, settings.service).await?;
    list_models(&address, key.as_ref(), &mut cancel).await
}

fn consent_identity(service: &AiHelpService, model: &str) -> Result<String> {
    serde_json::to_string(&(service, service_address(service), model))
        .map_err(|error| Error::Validation { reason: error.to_string() })
}

pub async fn ai_help_consent_state(
    store: Arc<SqlStore>,
    repository_directory: String,
    service: AiHelpService,
    model: String,
) -> Result<AiHelpConsentState> {
    let Some(address) = service_address(&service).map(str::to_owned) else {
        return Ok(AiHelpConsentState::NotRequired);
    };
    if is_loopback_address(&address)? {
        return Ok(AiHelpConsentState::NotRequired);
    }
    let service_identity = consent_identity(&service, &model)?;
    blocking(move || {
        let identity = repository_identity_from_directory(Path::new(&repository_directory))?;
        match store::get_ai_help_consent(
            &store,
            &repository_directory,
            &identity,
            &service_identity,
        )? {
            Some(true) => Ok(AiHelpConsentState::Granted),
            Some(false) => Ok(AiHelpConsentState::Declined),
            None => Ok(AiHelpConsentState::NeedsConsent),
        }
    })
    .await
}

pub async fn set_ai_help_consent(
    store: Arc<SqlStore>,
    repository_directory: String,
    service: AiHelpService,
    model: String,
    granted: bool,
) -> Result<()> {
    if service_address(&service).is_none() {
        return Ok(());
    }
    let service_identity = consent_identity(&service, &model)?;
    blocking(move || {
        let identity = repository_identity_from_directory(Path::new(&repository_directory))?;
        store::set_ai_help_consent(
            &store,
            &repository_directory,
            &identity,
            &service_identity,
            granted,
            now_ms()?,
        )
    })
    .await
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
    pub cut_off: bool,
}

fn active_address(service: &AiHelpService) -> Result<String> {
    service_address(service).map(str::to_owned).ok_or_else(|| refused(AiHelpRefusal::Off))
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
    let address = active_address(&settings.service)?;
    let paid = may_cost_money(&address)?;
    let model = settings.models.model_for(request.function).to_owned();
    match ai_help_consent_state(
        Arc::clone(&store),
        request.repository_directory.clone(),
        settings.service.clone(),
        model.clone(),
    )
    .await?
    {
        AiHelpConsentState::Granted | AiHelpConsentState::NotRequired => {}
        AiHelpConsentState::Declined => return Err(refused(AiHelpRefusal::ConsentDeclined)),
        AiHelpConsentState::NeedsConsent => return Err(refused(AiHelpRefusal::ConsentRequired)),
    }
    let key = load_ai_help_key(store, settings.service).await?;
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
        cut_off: answer.cut_off,
    })
}

pub async fn test_ai_help_connection(
    store: Arc<SqlStore>,
    mut cancel: watch::Receiver<bool>,
) -> Result<AiHelpAskResponse> {
    let settings = ai_help_settings(Arc::clone(&store)).await?;
    let address = active_address(&settings.service)?;
    let paid = may_cost_money(&address)?;
    let key = load_ai_help_key(store, settings.service.clone()).await?;
    let model = settings.models.model_for(AiHelpFunction::Message).to_owned();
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
        cut_off: answer.cut_off,
    })
}
