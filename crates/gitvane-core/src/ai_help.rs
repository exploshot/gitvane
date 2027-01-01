use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use git_engine::{CodeIndexReader, is_raw_path_identity};
use providers::ai_help_client::{
    AiHelpAnswer, address_allowed, ask_question, is_loopback_address, list_models, may_cost_money,
};
use providers::model_keys::{ModelKeychain, ModelSecret, OsModelKeychain, model_key_stored};
use serde::{Deserialize, Serialize};
use shared_errors::{AiHelpRefusal, Error, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::ai_help::{
    AI_HELP_MAX_MATERIAL_BYTES, AI_HELP_MAX_PER_FILE_BYTES, AI_HELP_MAX_QUESTION_BYTES,
    AI_HELP_TEST_QUESTION, AiHelpAccountIdentity, AiHelpAnswerFacts, AiHelpConsentScope,
    AiHelpConsentState, AiHelpFunction, AiHelpProblem, AiHelpService, AiHelpServiceIdentity,
    AiHelpSettings, MaterialOmission, MaterialShortenReason, OmittedMaterial, ShortenedMaterial,
    StoredAiHelpConsent,
};
use shared_types::endpoint::RepositoryEndpoint;
use shared_types::{
    CommitNode, DiffFile, DiffFileStatus, DiffLineOrigin, GraphPageRequest, GraphSeedFilter,
};
use store::{SavedAiHelpConsent, SqlStore};
use tokio::sync::watch;
use workspace_runtime::agent_run_accounts::account_usable;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::clone_identity::clone_identity;
use workspace_runtime::code_index::{holds_config_secret, is_secret_path, secret_lines};
use workspace_runtime::reads::{ReadOperation, ReadResult};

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
pub(crate) const BINARY_MARKER: [u8; 1] = [0];
const RENAME_ARROW: &str = " -> ";
const UNREADABLE_PATH: &str = "its name is not UTF-8";
const NOTE_MARK: char = '/';
const LEAVE_OUT_IGNORED: &str = "leave_out_ignored_material";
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

pub async fn commit_node_for_sha<E, F, Fut>(
    path: PathBuf,
    sha: &str,
    read: &F,
) -> std::result::Result<CommitNode, E>
where
    E: From<Error>,
    F: Fn(PathBuf, ReadOperation) -> Fut,
    Fut: Future<Output = std::result::Result<ReadResult, E>>,
{
    let request = GraphPageRequest {
        seed_filter: Some(GraphSeedFilter {
            hidden_refs: Vec::new(),
            solo_ref: Some(sha.to_owned()),
        }),
        pinned_sha: None,
        cursor: None,
        limit: 1,
    };
    let page = read(path, ReadOperation::GraphPage { request }).await?.into_graph_page()?;
    let commit = page.nodes.into_iter().next();
    Ok(commit.ok_or_else(|| Error::RevisionNotFound { revision: sha.to_owned() })?)
}

pub(crate) fn diff_candidate_path(file: &DiffFile) -> Option<String> {
    file.new_path.clone().or_else(|| file.old_path.clone())
}

pub(crate) fn file_has_secret_path(file: &DiffFile) -> bool {
    [&file.old_path, &file.new_path].into_iter().flatten().any(|path| is_secret_path(path))
}

fn former_path(file: &DiffFile) -> Option<(String, String)> {
    let (old, new) = (file.old_path.clone()?, file.new_path.clone()?);
    (old != new).then_some((new, old))
}

pub fn former_paths(files: &[DiffFile]) -> HashMap<String, String> {
    files.iter().filter_map(former_path).collect()
}

pub fn is_note_path(path: &str) -> bool {
    path.starts_with(NOTE_MARK)
}

pub fn everything_left_out(included: &[String]) -> bool {
    included.iter().all(|path| is_note_path(path))
}

fn path_omission(reader: &CodeIndexReader, path: &str) -> Result<Option<MaterialOmission>> {
    if is_raw_path_identity(path)? {
        return Ok(Some(MaterialOmission::Unreadable { detail: UNREADABLE_PATH.to_owned() }));
    }
    Ok(reader.is_ignored(path)?.then_some(MaterialOmission::Ignored))
}

fn leave_out_ignored_or_unreadable(
    repository: &Path,
    material: &mut [MaterialCandidate],
    former_paths: &HashMap<String, String>,
) -> Result<()> {
    let repository = repository
        .to_str()
        .ok_or_else(|| Error::Validation { reason: UNREADABLE_PATH.to_owned() })?;
    let reader = CodeIndexReader::open(repository)?;
    for candidate in material {
        if candidate.omission.is_some() || is_note_path(&candidate.path) {
            continue;
        }
        for path in std::iter::once(&candidate.path).chain(former_paths.get(&candidate.path)) {
            if let Some(omission) = path_omission(&reader, path)? {
                candidate.omission = Some(omission);
                break;
            }
        }
    }
    Ok(())
}

pub async fn leave_out_ignored_or_unreadable_blocking(
    repository: PathBuf,
    mut material: Vec<MaterialCandidate>,
    former_paths: HashMap<String, String>,
) -> Result<Vec<MaterialCandidate>> {
    run_blocking(LEAVE_OUT_IGNORED, move || {
        leave_out_ignored_or_unreadable(&repository, &mut material, &former_paths)?;
        Ok(material)
    })
    .await
}

fn rename_note(file: &DiffFile) -> Option<String> {
    let (old, new) = (file.old_path.as_deref()?, file.new_path.as_deref()?);
    matches!(file.status, DiffFileStatus::Renamed).then(|| renamed_line(old, new))
}

pub(crate) fn renamed_line(old: &str, new: &str) -> String {
    format!("renamed {old}{RENAME_ARROW}{new}")
}

fn rendered_hunks(file: &DiffFile) -> String {
    let mut text = String::new();
    for hunk in &file.hunks {
        text.push_str(&hunk.header);
        text.push('\n');
        for line in &hunk.lines {
            text.push(match line.origin {
                DiffLineOrigin::Context => ' ',
                DiffLineOrigin::Addition => '+',
                DiffLineOrigin::Deletion => '-',
            });
            text.push_str(&line.content);
            if !line.content.ends_with('\n') {
                text.push('\n');
            }
        }
    }
    text
}

pub(crate) fn rendered_file_content(file: &DiffFile) -> String {
    match rename_note(file) {
        Some(note) if file.hunks.is_empty() => note,
        Some(note) => format!("{note}\n{}", rendered_hunks(file)),
        None => rendered_hunks(file),
    }
}

pub(crate) fn material_candidate_for_file(file: &DiffFile) -> Option<MaterialCandidate> {
    let path = diff_candidate_path(file)?;
    if file_has_secret_path(file) {
        return Some(MaterialCandidate {
            path,
            content: Vec::new(),
            omission: Some(MaterialOmission::SecretLooking),
        });
    }
    if file.binary || git_engine::is_lfs_pointer_change(file) {
        return Some(MaterialCandidate { path, content: BINARY_MARKER.to_vec(), omission: None });
    }
    let content = rendered_file_content(file);
    Some(MaterialCandidate { path, content: content.into_bytes(), omission: None })
}

pub fn material_from_diff(files: &[DiffFile]) -> Vec<MaterialCandidate> {
    files.iter().filter_map(material_candidate_for_file).collect()
}

pub(crate) async fn blocking<T: Send + 'static>(
    task: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    run_blocking(AI_HELP_BLOCKING_OPERATION, task).await
}

pub(crate) fn now_ms() -> Result<i64> {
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

pub(crate) struct Connection {
    pub(crate) service: AiHelpServiceIdentity,
    pub(crate) handle: Option<String>,
}

pub(crate) fn connection(store: &SqlStore, settings: &AiHelpSettings) -> Result<Connection> {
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LocalAiHelpProblem {
    pub address: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LocalAiHelpSearch {
    pub service: Option<LocalAiHelpService>,
    pub silent: Vec<String>,
    pub problems: Vec<LocalAiHelpProblem>,
}

pub async fn find_local_ai_help_service(
    address: Option<String>,
    mut cancel: watch::Receiver<bool>,
) -> Result<LocalAiHelpSearch> {
    if *cancel.borrow() {
        return Err(refused(AiHelpRefusal::Cancelled));
    }
    let addresses = match address {
        Some(address) => {
            validate_ai_help_local_address(&address)?;
            vec![address]
        }
        None => LOCAL_SERVICE_CANDIDATES.map(str::to_owned).to_vec(),
    };
    let mut search = LocalAiHelpSearch::default();
    for address in addresses {
        match list_models(&address, None, &mut cancel).await {
            Ok(models) => {
                search.service = Some(LocalAiHelpService { address, models });
                break;
            }
            Err(error @ Error::AiHelp { reason: AiHelpRefusal::Cancelled }) => return Err(error),
            Err(Error::AiHelp { reason: AiHelpRefusal::ServiceNotRunning }) => {
                search.silent.push(address);
            }
            Err(error) => {
                search.problems.push(LocalAiHelpProblem { address, reason: error.to_string() });
            }
        }
    }
    Ok(search)
}

pub(crate) fn stored_key(handle: Option<&str>) -> Result<Option<ModelSecret>> {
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

pub async fn ai_help_off(store: Arc<SqlStore>) -> Result<bool> {
    Ok(matches!(ai_help_settings(store).await?.service, AiHelpService::Off))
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

pub async fn list_ai_help_models(
    store: Arc<SqlStore>,
    cancel: watch::Receiver<bool>,
) -> Result<Vec<String>> {
    let settings = ai_help_settings(Arc::clone(&store)).await?;
    let (service, key) = keyed_connection(store, settings).await?;
    let mut cancel = cancel;
    list_models(&service.address, key.as_ref(), &mut cancel).await
}

// a yes counts only for the text it was given to
const HISTORY_TEXT_VERSION: u8 = 2;
const CODE_SEARCH_TEXT_VERSION: u8 = 1;

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum ConsentKey {
    Worded(String, String, Option<AccountId>, AiHelpConsentScope, u8),
    Wider(String, String, Option<AccountId>, AiHelpConsentScope),
    StagedChanges(String, String, Option<AccountId>),
}

fn consent_key(
    service: &AiHelpServiceIdentity,
    model: &str,
    scope: AiHelpConsentScope,
) -> Result<String> {
    let account = service.account.as_ref().map(|account| account.id.clone());
    let (address, model) = (service.address.clone(), model.to_owned());
    let key = match scope {
        AiHelpConsentScope::StagedChanges => ConsentKey::StagedChanges(address, model, account),
        AiHelpConsentScope::History => {
            ConsentKey::Worded(address, model, account, scope, HISTORY_TEXT_VERSION)
        }
        AiHelpConsentScope::CodeSearch => {
            ConsentKey::Worded(address, model, account, scope, CODE_SEARCH_TEXT_VERSION)
        }
    };
    encoded_key(&key)
}

fn former_history_key(service: &AiHelpServiceIdentity, model: &str) -> Result<String> {
    let account = service.account.as_ref().map(|account| account.id.clone());
    let (address, model) = (service.address.clone(), model.to_owned());
    encoded_key(&ConsentKey::Wider(address, model, account, AiHelpConsentScope::History))
}

fn encoded_key(key: &ConsentKey) -> Result<String> {
    serde_json::to_string(key).map_err(|error| Error::Validation { reason: error.to_string() })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryClone {
    directory: String,
    identity: Option<String>,
}

impl RepositoryClone {
    fn of(repository: &RepositoryEndpoint) -> Result<Self> {
        Self::at(local_folder(repository)?)
    }

    pub(crate) fn at(folder: &Path) -> Result<Self> {
        Self::read(repository_directory(folder)?)
    }

    pub(crate) fn can_be_consented(&self) -> bool {
        self.identity.is_some()
    }

    fn read(directory: String) -> Result<Self> {
        let identity = clone_identity(Path::new(&directory))?;
        Ok(Self { directory, identity })
    }

    fn identity(&self) -> Result<&str> {
        self.identity.as_deref().ok_or_else(|| refused(AiHelpRefusal::CreationTimeUnavailable))
    }

    fn require_unchanged(&self) -> Result<()> {
        if Self::read(self.directory.clone())? != *self {
            return Err(refused(AiHelpRefusal::RepositoryChanged));
        }
        Ok(())
    }
}

pub async fn repository_clone(repository: RepositoryEndpoint) -> Result<RepositoryClone> {
    blocking(move || RepositoryClone::of(&repository)).await
}

fn local_folder(repository: &RepositoryEndpoint) -> Result<&Path> {
    repository.local_path().ok_or_else(|| refused(AiHelpRefusal::RemoteRepository))
}

fn utf8_path(path: &Path) -> Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::Validation { reason: INVALID_DIRECTORY.to_owned() })
}

pub(crate) fn repository_directory(folder: &Path) -> Result<String> {
    utf8_path(&git_engine::discover_repository_root(folder, false)?)
}

pub(crate) fn repository_cache_identity(folder: &Path) -> Result<String> {
    let text = utf8_path(folder)?;
    utf8_path(&git_engine::repository_identity(&text)?)
}

pub(crate) fn text_candidate(entry: &str, text: String) -> Option<MaterialCandidate> {
    (!text.is_empty()).then(|| MaterialCandidate {
        path: entry.to_owned(),
        content: text.into_bytes(),
        omission: None,
    })
}

pub(crate) fn consent_state(
    store: &SqlStore,
    clone: &RepositoryClone,
    service: &AiHelpServiceIdentity,
    model: &str,
    scope: AiHelpConsentScope,
) -> Result<AiHelpConsentState> {
    let identity = clone.identity()?;
    let stored = |key: String| store::get_ai_help_consent(store, &clone.directory, identity, &key);
    let mut answered = stored(consent_key(service, model, scope)?)?;
    if answered.is_none() && scope == AiHelpConsentScope::History {
        answered = stored(former_history_key(service, model)?)?.filter(|granted| !granted);
    }
    if answered.is_none() {
        let narrower = consent_key(service, model, AiHelpConsentScope::StagedChanges)?;
        answered = stored(narrower)?.filter(|granted| !granted);
    }
    match answered {
        Some(true) => Ok(AiHelpConsentState::Granted),
        Some(false) => Ok(AiHelpConsentState::Declined),
        None => Ok(AiHelpConsentState::NeedsConsent),
    }
}

fn consent_service(store: &SqlStore) -> Result<AiHelpServiceIdentity> {
    let service = connection(store, &store::get_ai_help_settings(store)?)?.service;
    if service.account.is_none() {
        return Err(refused(AiHelpRefusal::ConsentNotNeeded));
    }
    Ok(service)
}

#[derive(Debug, Clone)]
pub struct AiHelpConsentQuestion {
    clone: RepositoryClone,
    named_folder: Option<String>,
    service: AiHelpServiceIdentity,
    scope: AiHelpConsentScope,
}

impl AiHelpConsentQuestion {
    pub(crate) fn for_code_search(clone: RepositoryClone, service: AiHelpServiceIdentity) -> Self {
        Self { clone, named_folder: None, service, scope: AiHelpConsentScope::CodeSearch }
    }

    pub fn scope(&self) -> AiHelpConsentScope {
        self.scope
    }

    pub fn repository_directory(&self) -> &str {
        &self.clone.directory
    }

    pub fn named_folder(&self) -> Option<&str> {
        self.named_folder.as_deref()
    }

    pub fn service(&self) -> &AiHelpServiceIdentity {
        &self.service
    }
}

pub async fn ai_help_consent_question(
    store: Arc<SqlStore>,
    repository: RepositoryEndpoint,
    scope: AiHelpConsentScope,
) -> Result<AiHelpConsentQuestion> {
    blocking(move || {
        let folder = local_folder(&repository)?;
        let directory = repository_directory(folder)?;
        let named = folder.canonicalize().map_err(|error| Error::Repo {
            operation: AI_HELP_BLOCKING_OPERATION,
            path: Some(folder.to_path_buf()),
            detail: error.to_string(),
        })?;
        let named_folder = Some(utf8_path(&named)?).filter(|named| *named != directory);
        let service = match scope {
            AiHelpConsentScope::CodeSearch => crate::code_meaning::consent_service(&store)?
                .ok_or_else(|| refused(AiHelpRefusal::Off))?,
            AiHelpConsentScope::StagedChanges | AiHelpConsentScope::History => {
                consent_service(&store)?
            }
        };
        let clone = RepositoryClone::read(directory)?;
        clone.identity()?;
        Ok(AiHelpConsentQuestion { clone, named_folder, service, scope })
    })
    .await
}

pub async fn set_ai_help_consent(
    store: Arc<SqlStore>,
    question: AiHelpConsentQuestion,
    granted: bool,
) -> Result<()> {
    blocking(move || {
        let AiHelpConsentQuestion { clone, service, scope, .. } = question;
        let current = match scope {
            AiHelpConsentScope::CodeSearch => crate::code_meaning::consent_service(&store)?,
            AiHelpConsentScope::StagedChanges | AiHelpConsentScope::History => {
                Some(consent_service(&store)?)
            }
        };
        if current.as_ref() != Some(&service) {
            return Err(refused(AiHelpRefusal::ServiceChanged));
        }
        clone.require_unchanged()?;
        let scopes = if granted { scope.granted_with() } else { scope.declined_with() };
        for scope in scopes {
            let models = match scope {
                AiHelpConsentScope::CodeSearch => service.models.distinct_models(),
                AiHelpConsentScope::StagedChanges | AiHelpConsentScope::History => {
                    service.models.models_within(&[*scope])
                }
            };
            for model in models {
                store::set_ai_help_consent(
                    &store,
                    &clone.directory,
                    clone.identity()?,
                    &consent_key(&service, model, *scope)?,
                    granted,
                    now_ms()?,
                )?;
            }
        }
        Ok(())
    })
    .await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AiHelpConsentClone {
    Current,
    Earlier,
    Unreadable,
}

fn consent_clone(directory: &str, recorded: &str) -> AiHelpConsentClone {
    match clone_identity(Path::new(directory)) {
        Ok(Some(identity)) if identity == recorded => AiHelpConsentClone::Current,
        Ok(_) => AiHelpConsentClone::Earlier,
        Err(_) => AiHelpConsentClone::Unreadable,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AiHelpConsentRecord {
    pub id: String,
    pub repository_directory: String,
    pub address: String,
    pub model: String,
    pub account_label: Option<String>,
    pub set_at_ms: i64,
    pub granted: bool,
    pub scope: AiHelpConsentScope,
    pub made_for: AiHelpConsentClone,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnreadableAiHelpConsent {
    pub id: String,
    pub repository_directory: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AiHelpConsents {
    pub readable: Vec<AiHelpConsentRecord>,
    pub unreadable: Vec<UnreadableAiHelpConsent>,
}

fn consent_record(
    accounts: &[AccountProfile],
    id: String,
    repository_directory: String,
    stored: StoredAiHelpConsent,
) -> Result<Option<AiHelpConsentRecord>> {
    let key: ConsentKey = serde_json::from_str(&stored.service_identity)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    let (address, model, account, scope) = match key {
        ConsentKey::Wider(..) if stored.granted => return Ok(None),
        ConsentKey::Worded(address, model, account, scope, _)
        | ConsentKey::Wider(address, model, account, scope) => (address, model, account, scope),
        ConsentKey::StagedChanges(address, model, account) => {
            (address, model, account, AiHelpConsentScope::StagedChanges)
        }
    };
    let account_label = accounts
        .iter()
        .find(|profile| Some(&profile.id) == account.as_ref())
        .map(|profile| profile.label.clone());
    Ok(Some(AiHelpConsentRecord {
        id,
        made_for: consent_clone(&repository_directory, &stored.directory_identity),
        repository_directory,
        address,
        model,
        account_label,
        set_at_ms: stored.set_at_ms,
        granted: stored.granted,
        scope,
    }))
}

pub async fn list_ai_help_consents(store: Arc<SqlStore>) -> Result<AiHelpConsents> {
    blocking(move || {
        let registry = store.load_configured_account_registry()?;
        let mut consents = AiHelpConsents::default();
        for SavedAiHelpConsent { id, repository_directory, consent } in
            store::list_ai_help_consents(&store)?
        {
            let known_directory = repository_directory.as_ref().ok().cloned();
            let record = repository_directory.and_then(|directory| {
                consent_record(registry.accounts(), id.clone(), directory, consent?)
            });
            match record {
                Ok(record) => consents.readable.extend(record),
                Err(error) => consents.unreadable.push(UnreadableAiHelpConsent {
                    id,
                    repository_directory: known_directory,
                    reason: error.to_string(),
                }),
            }
        }
        Ok(consents)
    })
    .await
}

pub async fn forget_ai_help_consent(store: Arc<SqlStore>, id: String) -> Result<bool> {
    blocking(move || store::forget_ai_help_consent(&store, &id)).await
}

#[derive(Debug, Clone, Serialize)]
pub struct AiHelpOverview {
    pub status: AiHelpStatus,
    pub accounts: Vec<AccountProfile>,
    pub consents: AiHelpConsents,
    pub meaning: Option<shared_types::CodeMeaningChoice>,
}

pub async fn ai_help_overview(store: Arc<SqlStore>) -> Result<AiHelpOverview> {
    let status = ai_help_status(Arc::clone(&store)).await?;
    let accounts = list_ai_help_accounts(Arc::clone(&store)).await?;
    let consents = list_ai_help_consents(Arc::clone(&store)).await?;
    let meaning = crate::code_meaning::code_meaning_choice(store).await?;
    Ok(AiHelpOverview { status, accounts, consents, meaning })
}

#[derive(Debug, Clone)]
pub struct MaterialCandidate {
    pub path: String,
    pub content: Vec<u8>,
    pub omission: Option<MaterialOmission>,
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
        if let Some(reason) = candidate.omission {
            omitted.push(OmittedMaterial { path: candidate.path, reason });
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
        let lines: Vec<&str> = text.lines().collect();
        if secret_lines(&lines).contains(&true) || holds_config_secret(&candidate.path, &lines) {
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
    pub named_only: Vec<String>,
    pub request_bytes: usize,
    pub estimated_tokens: usize,
    pub local: bool,
    pub may_cost_money: bool,
    pub size_must_be_shown: bool,
    pub consent: AiHelpConsentState,
}

impl From<&AiHelpRequestDetails> for AiHelpAnswerFacts {
    fn from(details: &AiHelpRequestDetails) -> Self {
        Self {
            cut_off: false,
            omitted: details.omitted.clone(),
            shortened: details.shortened.clone(),
            named_only: details.named_only.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(transparent)]
pub struct AiHelpPreparedRequest {
    details: AiHelpRequestDetails,
    #[serde(skip)]
    clone: RepositoryClone,
    #[serde(skip)]
    size_shown: bool,
}

impl AiHelpPreparedRequest {
    #[must_use]
    pub fn size_shown(mut self) -> Self {
        self.size_shown = true;
        self
    }

    pub fn details(&self) -> &AiHelpRequestDetails {
        &self.details
    }

    pub(crate) fn list_as_named_only(&mut self, names: &[String]) {
        self.details.named_only =
            self.details.included.extract_if(.., |path| names.contains(path)).collect();
    }

    pub fn consent_question(&self) -> Option<AiHelpConsentQuestion> {
        matches!(self.details.consent, AiHelpConsentState::NeedsConsent).then(|| {
            AiHelpConsentQuestion {
                clone: self.clone.clone(),
                named_folder: None,
                service: self.details.service.clone(),
                scope: self.details.function.consent_scope(),
            }
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AiHelpAskResponse {
    pub text: String,
    pub model: Option<String>,
    pub elapsed_ms: u64,
    pub cut_off: bool,
    pub paid_use_unsaved: Option<String>,
}

pub async fn prepare(
    store: Arc<SqlStore>,
    request: AiHelpAskRequest,
) -> Result<AiHelpPreparedRequest> {
    blocking(move || prepared(&store, request, None)).await
}

pub(crate) async fn prepare_collected(
    store: Arc<SqlStore>,
    request: AiHelpAskRequest,
    collected_from: RepositoryClone,
) -> Result<AiHelpPreparedRequest> {
    blocking(move || prepared(&store, request, Some(collected_from))).await
}

fn prepared(
    store: &SqlStore,
    request: AiHelpAskRequest,
    collected_from: Option<RepositoryClone>,
) -> Result<AiHelpPreparedRequest> {
    if request.instruction.len() > AI_HELP_MAX_QUESTION_BYTES {
        return Err(refused(AiHelpRefusal::InstructionTooLarge));
    }
    let service = connection(store, &store::get_ai_help_settings(store)?)?.service;
    let model = service.models.model_for(request.function).to_owned();
    let clone = RepositoryClone::of(&request.repository)?;
    if collected_from.is_some_and(|before| before != clone) {
        return Err(refused(AiHelpRefusal::RepositoryChanged));
    }
    let may_cost_money = may_cost_money(&service.address)?;
    let (consent, size_must_be_shown) = if service.account.is_none() {
        (AiHelpConsentState::NotRequired, may_cost_money)
    } else {
        let scope = request.function.consent_scope();
        let key = consent_key(&service, &model, scope)?;
        let used =
            store::ai_help_paid_use_recorded(store, &clone.directory, clone.identity()?, &key)?;
        (consent_state(store, &clone, &service, &model, scope)?, may_cost_money && !used)
    };
    let collected = collect_material(
        request.material,
        AI_HELP_MAX_MATERIAL_BYTES
            .saturating_sub(request.instruction.len() + PROMPT_SEPARATOR.len()),
    )?;
    let prompt = compose_prompt(&request.instruction, &collected.text)?;
    Ok(AiHelpPreparedRequest {
        details: AiHelpRequestDetails {
            repository_directory: clone.directory.clone(),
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
            named_only: Vec::new(),
            may_cost_money,
            size_must_be_shown,
            consent,
        },
        clone,
        size_shown: false,
    })
}

struct PaidUse {
    clone: RepositoryClone,
    consent_key: String,
}

fn allowed_connection(
    store: &SqlStore,
    details: &AiHelpRequestDetails,
    clone: &RepositoryClone,
) -> Result<Connection> {
    let connection = connection(store, &store::get_ai_help_settings(store)?)?;
    if connection.service != details.service {
        return Err(refused(AiHelpRefusal::ServiceChanged));
    }
    clone.require_unchanged()?;
    if details.service.account.is_none() {
        return Ok(connection);
    }
    let scope = details.function.consent_scope();
    match consent_state(store, clone, &details.service, &details.model, scope)? {
        AiHelpConsentState::Granted | AiHelpConsentState::NotRequired => Ok(connection),
        AiHelpConsentState::Declined => Err(refused(AiHelpRefusal::ConsentDeclined)),
        AiHelpConsentState::NeedsConsent => Err(refused(AiHelpRefusal::ConsentRequired)),
    }
}

pub(crate) async fn require_still_allowed(
    store: Arc<SqlStore>,
    prepared: AiHelpPreparedRequest,
) -> Result<()> {
    blocking(move || {
        allowed_connection(&store, &prepared.details, &prepared.clone).map(|_connection| ())
    })
    .await
}

fn release_key(
    store: &SqlStore,
    details: &AiHelpRequestDetails,
    clone: RepositoryClone,
) -> Result<(Option<ModelSecret>, Option<PaidUse>)> {
    let connection = allowed_connection(store, details, &clone)?;
    if details.service.account.is_none() {
        return Ok((None, None));
    }
    let scope = details.function.consent_scope();
    let consent_key = consent_key(&details.service, &details.model, scope)?;
    let key = stored_key(connection.handle.as_deref())?;
    Ok((key, details.may_cost_money.then_some(PaidUse { clone, consent_key })))
}

fn answered(outcome: &Result<AiHelpAnswer>) -> bool {
    matches!(
        outcome,
        Ok(_)
            | Err(Error::AiHelp {
                reason: AiHelpRefusal::AnswerCutOff
                    | AiHelpRefusal::EmptyAnswer
                    | AiHelpRefusal::FormatNotUnderstood
            })
    )
}

async fn record_paid_use(store: Arc<SqlStore>, paid: Option<PaidUse>) -> Result<()> {
    let Some(PaidUse { clone, consent_key }) = paid else { return Ok(()) };
    blocking(move || {
        store::record_ai_help_paid_use(&store, &clone.directory, clone.identity()?, &consent_key)
    })
    .await
}

pub async fn send(
    store: Arc<SqlStore>,
    prepared: AiHelpPreparedRequest,
    mut cancel: watch::Receiver<bool>,
) -> Result<AiHelpAskResponse> {
    if *cancel.borrow() {
        return Err(refused(AiHelpRefusal::Cancelled));
    }
    let AiHelpPreparedRequest { details, clone, size_shown } = prepared;
    if details.size_must_be_shown && !size_shown {
        return Err(refused(AiHelpRefusal::SizeNotShown));
    }
    let releasing = Arc::clone(&store);
    let (details, key, paid) = blocking(move || {
        let (key, paid) = release_key(&releasing, &details, clone)?;
        Ok((details, key, paid))
    })
    .await?;
    let outcome = ask_question(
        &details.service.address,
        key.as_ref(),
        &details.model,
        &details.prompt,
        &mut cancel,
    )
    .await;
    let recorded = if answered(&outcome) { record_paid_use(store, paid).await } else { Ok(()) };
    let answer = outcome?;
    Ok(AiHelpAskResponse {
        paid_use_unsaved: recorded.err().map(|error| error.to_string()),
        text: answer.text,
        model: answer.model,
        elapsed_ms: millis_of(answer.elapsed),
        cut_off: answer.cut_off,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct AiHelpTestAnswer {
    pub asked: String,
    pub model: Option<String>,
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
        answers.push(AiHelpTestAnswer {
            asked: (*model).to_owned(),
            model: answer.model,
            elapsed_ms: millis_of(answer.elapsed),
        });
    }
    Ok(AiHelpTestReport {
        answers,
        paid: may_cost_money(&service.address)?,
        local: is_loopback_address(&service.address)?,
    })
}
