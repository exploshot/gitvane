use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use providers::ai_help_client::{
    AiHelpAnswer, address_allowed, ai_help_key_handle, ask_question, discover_local_service,
    is_loopback_address, list_models,
};
use providers::model_keys::{
    ModelKeychain, ModelSecret, OsModelKeychain, delete_model_key, model_key_stored,
    store_model_key,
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
use workspace_runtime::code_index::is_secret_path;
use workspace_runtime::repository_scope::repository_identity_from_directory;

const AI_HELP_BLOCKING_OPERATION: &str = "ai_help";
const UNTRUSTED_MATERIAL_OPEN: &str = "<repository-material untrusted-data=\"true\">\n";
const UNTRUSTED_MATERIAL_CLOSE: &str = "\n</repository-material>";
const FILE_HEADER_PREFIX: &str = "--- ";
const FILE_HEADER_SUFFIX: &str = " ---\n";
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
        AiHelpService::OpenRouter => Some(OPENROUTER_SERVICE_URL),
        AiHelpService::Off | AiHelpService::ConnectedAccount { .. } => None,
    }
}

async fn load_ai_help_key() -> Result<Option<ModelSecret>> {
    blocking(|| {
        let handle = ai_help_key_handle();
        if model_key_stored(&handle)? { Ok(Some(OsModelKeychain.read(&handle)?)) } else { Ok(None) }
    })
    .await
}

pub async fn ai_help_settings(store: Arc<SqlStore>) -> Result<AiHelpSettings> {
    blocking(move || store::get_ai_help_settings(&store)).await
}

pub async fn set_ai_help_settings(store: Arc<SqlStore>, settings: AiHelpSettings) -> Result<()> {
    if let Some(address) = service_address(&settings.service) {
        if !address_allowed(address) {
            return Err(refused(AiHelpRefusal::AddressNotAllowed));
        }
    }
    blocking(move || store::set_ai_help_settings(&store, &settings)).await
}

pub async fn set_ai_help_key(secret: ModelSecret) -> Result<()> {
    blocking(move || store_model_key(&ai_help_key_handle(), &secret)).await
}

pub async fn clear_ai_help_key() -> Result<()> {
    blocking(|| delete_model_key(&ai_help_key_handle())).await
}

pub async fn ai_help_key_present() -> Result<bool> {
    blocking(|| model_key_stored(&ai_help_key_handle())).await
}

#[derive(Debug, Clone, Serialize)]
pub struct AiHelpStatus {
    pub settings: AiHelpSettings,
    pub key_present: bool,
}

pub async fn ai_help_status(store: Arc<SqlStore>) -> Result<AiHelpStatus> {
    let settings = ai_help_settings(store).await?;
    let key_present = ai_help_key_present().await?;
    Ok(AiHelpStatus { settings, key_present })
}

pub async fn discover_local_ai_service(mut cancel: watch::Receiver<bool>) -> Option<String> {
    discover_local_service(&mut cancel).await
}

pub async fn list_ai_help_models(
    address: String,
    mut cancel: watch::Receiver<bool>,
) -> Result<Vec<String>> {
    if !address_allowed(&address) {
        return Err(refused(AiHelpRefusal::AddressNotAllowed));
    }
    let key = load_ai_help_key().await?;
    list_models(&address, key.as_ref(), &mut cancel).await
}

pub async fn ai_help_consent_state(
    store: Arc<SqlStore>,
    repository_directory: String,
    service: AiHelpService,
) -> Result<AiHelpConsentState> {
    let Some(address) = service_address(&service).map(str::to_owned) else {
        return Ok(AiHelpConsentState::NotRequired);
    };
    if is_loopback_address(&address)? {
        return Ok(AiHelpConsentState::NotRequired);
    }
    blocking(move || {
        let identity = repository_identity_from_directory(Path::new(&repository_directory))?;
        match store::get_ai_help_consent(&store, &repository_directory, &identity, &address)? {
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
    granted: bool,
) -> Result<()> {
    let Some(address) = service_address(&service).map(str::to_owned) else { return Ok(()) };
    blocking(move || {
        let identity = repository_identity_from_directory(Path::new(&repository_directory))?;
        store::set_ai_help_consent(
            &store,
            &repository_directory,
            &identity,
            &address,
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
    pub total_bytes: usize,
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

fn record_shortening(
    shortened: &mut Vec<ShortenedMaterial>,
    item: &MaterialItem,
    original_bytes: usize,
) {
    match shortened.iter_mut().find(|entry| entry.path == item.path) {
        Some(entry) => entry.kept_bytes = item.text.len(),
        None => shortened.push(ShortenedMaterial {
            path: item.path.clone(),
            reason: shorten_reason(&item.tier),
            kept_bytes: item.text.len(),
            original_bytes,
        }),
    }
}

pub fn collect_material(candidates: Vec<MaterialCandidate>) -> CollectedMaterial {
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
        let text = String::from_utf8_lossy(&candidate.content).into_owned();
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
            record_shortening(&mut shortened, item, original);
        }
    }

    let mut total: usize = items.iter().map(|item| item.text.len()).sum();
    let mut index = 0;
    while total > AI_HELP_MAX_MATERIAL_BYTES && index < items.len() {
        let original = items[index].text.len();
        if original > 0 {
            let over = total - AI_HELP_MAX_MATERIAL_BYTES;
            let cut = over.min(original);
            let new_len = original - cut;
            items[index].text = truncate_to(&items[index].text, new_len);
            total -= cut;
            let item = &items[index];
            record_shortening(&mut shortened, item, original.max(item.text.len()));
        }
        index += 1;
    }

    let text = items
        .iter()
        .map(|item| {
            format!("{FILE_HEADER_PREFIX}{}{FILE_HEADER_SUFFIX}{}\n\n", item.path, item.text)
        })
        .collect::<String>();
    let total_bytes = text.len();
    CollectedMaterial { text, omitted, shortened, total_bytes }
}

fn compose_prompt(instruction: &str, material: &str) -> String {
    if material.is_empty() {
        instruction.to_owned()
    } else {
        format!("{instruction}\n\n{UNTRUSTED_MATERIAL_OPEN}{material}{UNTRUSTED_MATERIAL_CLOSE}")
    }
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
}

fn active_address(service: &AiHelpService) -> Result<String> {
    match service {
        AiHelpService::Off => Err(refused(AiHelpRefusal::Off)),
        AiHelpService::ConnectedAccount { .. } => {
            Err(refused(AiHelpRefusal::ConnectedAccountNotSupported))
        }
        _ => match service_address(service) {
            Some(address) => Ok(address.to_owned()),
            None => Err(refused(AiHelpRefusal::Off)),
        },
    }
}

pub async fn ask(
    store: Arc<SqlStore>,
    request: AiHelpAskRequest,
    mut cancel: watch::Receiver<bool>,
) -> Result<AiHelpAskResponse> {
    if request.instruction.len() > AI_HELP_MAX_QUESTION_BYTES {
        return Err(refused(AiHelpRefusal::MaterialTooLarge));
    }
    let settings = ai_help_settings(Arc::clone(&store)).await?;
    let address = active_address(&settings.service)?;
    let paid = !is_loopback_address(&address)?;
    if paid {
        let repository_directory = request.repository_directory.clone();
        let identity_address = address.clone();
        let consent = blocking(move || {
            let identity = repository_identity_from_directory(Path::new(&repository_directory))?;
            store::get_ai_help_consent(&store, &repository_directory, &identity, &identity_address)
        })
        .await?;
        match consent {
            Some(true) => {}
            Some(false) => return Err(refused(AiHelpRefusal::ConsentDeclined)),
            None => return Err(refused(AiHelpRefusal::ConsentRequired)),
        }
    }
    let key = load_ai_help_key().await?;
    let model = settings.models.model_for(request.function).to_owned();
    let collected = collect_material(request.material);
    let prompt = compose_prompt(&request.instruction, &collected.text);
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
    })
}

pub async fn test_ai_help_connection(
    store: Arc<SqlStore>,
    mut cancel: watch::Receiver<bool>,
) -> Result<AiHelpAskResponse> {
    let settings = ai_help_settings(store).await?;
    let address = active_address(&settings.service)?;
    let paid = !is_loopback_address(&address)?;
    let key = load_ai_help_key().await?;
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
    })
}
