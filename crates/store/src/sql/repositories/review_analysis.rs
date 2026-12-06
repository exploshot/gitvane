use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::mem::size_of;
use std::sync::Arc;

use shared_errors::{Error, Result, ReviewRepositoryRejection};
use shared_types::provider::ProviderKind;
use shared_types::{
    MAX_REVIEW_ANALYSIS_CHUNK_BYTES, MAX_REVIEW_ANALYSIS_JSON_BYTES,
    MAX_REVIEW_NODE_EXPANSION_BATCH, REVIEW_ANALYSIS_SCHEMA_VERSION, ReviewAnalysis,
    ReviewAnalysisInventory, ReviewAnalysisManifest, ReviewAnalysisPage,
    ReviewAnalysisPageValidator, ReviewAnalysisScope, ReviewDensity, ReviewFile, ReviewNodeId,
    ReviewStack, SetReviewDensityRequest, SetReviewNodeExpandedRequest,
    SetReviewNodesExpandedRequest,
};

use crate::durable_engine::DurableEngine;
use crate::engine::{
    REVIEW_ANALYSES, REVIEW_ANALYSIS_CHUNKS, REVIEW_ANALYSIS_FILE_INDEX,
    REVIEW_ANALYSIS_NODE_EXPANSIONS, REVIEW_ANALYSIS_SECTIONS, REVIEW_ANALYSIS_SETTINGS,
    REVIEW_ANALYSIS_TEAMMATES, REVIEW_COMPARISONS, REVIEW_PUBLICATION_STATES, RecordKey,
    RecordVersion, Snapshot, WriteSet,
};
use crate::sql::error::{bounded_value, list_limit_exceeded};
use crate::sql::limits::MAX_CONFIGURED_REVIEW_TEAMMATES;
use crate::sql::pull_request_sync::ReviewAnalysisEffect;
use crate::sql::records::{RepositoryProviderLinkRecord, fold_login, validate_login};
use crate::sql::repositories::provider_account as account_store;
use crate::sql::repositories::provider_repository as repository_store;
use crate::sql::repositories::pull_request as pull_request_store;
use crate::sql::repositories::repository_provider_link;
use crate::sql::review_analysis_records::{
    StoredReviewAnalysis, StoredReviewAnalysisChunk, StoredReviewAnalysisSection,
    StoredReviewComparison, StoredReviewNodeExpansion, StoredReviewPublicationState,
};
use crate::sql::types::{CommitOid, RecordId, StoredProviderKind};

const FILE_NODE_KIND: &str = "file";
const SECTION_NODE_KIND: &str = "section";
const SECTION_NODE_SEPARATOR: char = ':';
const STALE_COMPARISON: &str = "review analysis comparison capture is stale";
const UNKNOWN_OWNERSHIP: &str = "review analysis scope does not name an owned pull request";
const MISSING_PUBLICATION_STATE: &str = "review publication state does not exist";
const MISSING_PUBLICATION_MANIFEST: &str = "review analysis publication manifest is missing";
const PENDING_ARRAY_OPEN: u8 = b'[';
const PENDING_ARRAY_SEPARATOR: u8 = b',';
const PENDING_ARRAY_CLOSE: u8 = b']';
const PUBLICATION_GENERATION_OVERFLOW: &str = "review publication generation overflowed";
const PUBLICATION_EPOCH_OVERFLOW: &str = "review publication lifetime epoch overflowed";
const PROJECTION_GENERATION_OVERFLOW: &str = "review publication projection generation overflowed";
const INVALID_CAPTURE: &str = "review analysis comparison capture is invalid";
const INVALID_PROVENANCE: &str = "review analysis provenance is invalid";
const RETENTION_DAYS: i64 = 90;
const INVALID_RETENTION_DAYS: i64 = 7;
const SECONDS_PER_DAY: i64 = 86_400;
const MAX_INVALID_HEADS_PER_PULL_REQUEST: usize = 3;
const MAX_CANDIDATE_METADATA_BYTES: usize = 65_536;
const DECODED_PAGE_MEMORY_MULTIPLIER: usize = 4;
const TEAMMATES_OPERATION: &str = "review_analysis_configured_teammates";

pub(crate) const REVIEW_DECODED_PAGE_CACHE_BUDGET_BYTES: usize = MAX_REVIEW_ANALYSIS_CHUNK_BYTES
    * DECODED_PAGE_MEMORY_MULTIPLIER
    + size_of::<ReviewAnalysisPage>();

type ReviewPageKey = (RecordId, String, u32);

struct CachedReviewPage {
    tick: u64,
    bytes: usize,
    page: Arc<ReviewAnalysisPage>,
    file_positions: HashMap<String, usize>,
}

#[derive(Default)]
pub(crate) struct ReviewPageCache {
    pages: HashMap<ReviewPageKey, CachedReviewPage>,
    recency: BTreeMap<u64, ReviewPageKey>,
    analyses: HashMap<RecordId, (String, HashSet<u32>)>,
    tick: u64,
    bytes: usize,
    #[cfg(feature = "test-fixtures")]
    decodes: usize,
}

impl ReviewPageCache {
    #[cfg(feature = "test-fixtures")]
    pub(crate) fn decode_count(&self) -> usize {
        self.decodes
    }

    #[cfg(feature = "test-fixtures")]
    pub(crate) fn resident_bytes(&self) -> usize {
        self.bytes
    }

    fn next_tick(&mut self) -> Result<u64> {
        self.tick = self
            .tick
            .checked_add(1)
            .ok_or_else(|| invalid("review analysis page cache recency overflowed"))?;
        Ok(self.tick)
    }

    fn remove_page(&mut self, key: &ReviewPageKey) -> Result<()> {
        let entry = self
            .pages
            .remove(key)
            .ok_or_else(|| invalid("review analysis page cache accounting is invalid"))?;
        self.recency
            .remove(&entry.tick)
            .ok_or_else(|| invalid("review analysis page cache accounting is invalid"))?;
        self.bytes = self
            .bytes
            .checked_sub(entry.bytes)
            .ok_or_else(|| invalid("review analysis page cache accounting is invalid"))?;
        let (_, ordinals) = self
            .analyses
            .get_mut(&key.0)
            .ok_or_else(|| invalid("review analysis page cache accounting is invalid"))?;
        if !ordinals.remove(&key.2) {
            return Err(invalid("review analysis page cache accounting is invalid"));
        }
        if ordinals.is_empty() {
            self.analyses.remove(&key.0);
        }
        Ok(())
    }

    fn evict_stale_generation(&mut self, analysis_id: &RecordId, generation: &str) -> Result<()> {
        if let Some((cached_generation, ordinals)) = self.analyses.get(analysis_id)
            && cached_generation != generation
        {
            let keys: Vec<_> = ordinals
                .iter()
                .map(|ordinal| (analysis_id.clone(), cached_generation.clone(), *ordinal))
                .collect();
            for key in keys {
                self.remove_page(&key)?;
            }
        }
        Ok(())
    }

    fn cached_file(
        &mut self,
        analysis_id: &RecordId,
        generation: &str,
        ordinal: u32,
        file_id: &str,
    ) -> Result<Option<ReviewFile>> {
        self.evict_stale_generation(analysis_id, generation)?;
        let key = (analysis_id.clone(), generation.to_owned(), ordinal);
        if self.pages.contains_key(&key) {
            let tick = self.next_tick()?;
            let entry = self
                .pages
                .get_mut(&key)
                .ok_or_else(|| invalid("review analysis page cache accounting is invalid"))?;
            let file = file_at_position(&entry.page, &entry.file_positions, file_id)?;
            self.recency
                .remove(&entry.tick)
                .ok_or_else(|| invalid("review analysis page cache accounting is invalid"))?;
            entry.tick = tick;
            if self.recency.insert(tick, key).is_some() {
                return Err(invalid("review analysis page cache accounting is invalid"));
            }
            return Ok(Some(file));
        }
        Ok(None)
    }

    fn file(
        &mut self,
        analysis_id: &RecordId,
        generation: &str,
        ordinal: u32,
        file_id: &str,
        chunk: StoredReviewAnalysisChunk,
    ) -> Result<ReviewFile> {
        #[cfg(feature = "test-fixtures")]
        {
            self.decodes += 1;
        }
        let payload_bytes = chunk.payload.len();
        let page = Arc::new(decode_file_page(chunk, ordinal, generation)?);
        let file_positions = page
            .files
            .iter()
            .enumerate()
            .map(|(index, file)| (file.id.clone(), index))
            .collect::<HashMap<_, _>>();
        if file_positions.len() != page.files.len()
            || page.stack.file_ids.len() != page.files.len()
            || page.stack.file_ids.iter().collect::<HashSet<_>>().len() != page.files.len()
            || !page.stack.file_ids.iter().all(|id| file_positions.contains_key(id))
        {
            return Err(invalid("review analysis file page is invalid"));
        }
        let file = file_at_position(&page, &file_positions, file_id)?;
        let bytes = payload_bytes
            .saturating_mul(DECODED_PAGE_MEMORY_MULTIPLIER)
            .saturating_add(size_of::<ReviewAnalysisPage>());
        if bytes <= REVIEW_DECODED_PAGE_CACHE_BUDGET_BYTES {
            while self.bytes.saturating_add(bytes) > REVIEW_DECODED_PAGE_CACHE_BUDGET_BYTES {
                let key =
                    self.recency.first_key_value().map(|(_, key)| key.clone()).ok_or_else(
                        || invalid("review analysis page cache accounting is invalid"),
                    )?;
                self.remove_page(&key)?;
            }
            let tick = self.next_tick()?;
            let key = (analysis_id.clone(), generation.to_owned(), ordinal);
            if self.pages.contains_key(&key) || self.recency.insert(tick, key.clone()).is_some() {
                return Err(invalid("review analysis page cache accounting is invalid"));
            }
            self.bytes += bytes;
            let (_, ordinals) = self
                .analyses
                .entry(analysis_id.clone())
                .or_insert_with(|| (generation.to_owned(), HashSet::new()));
            if !ordinals.insert(ordinal) {
                return Err(invalid("review analysis page cache accounting is invalid"));
            }
            self.pages.insert(key, CachedReviewPage { tick, bytes, page, file_positions });
        }
        Ok(file)
    }
}

fn decode_file_page(
    row: StoredReviewAnalysisChunk,
    ordinal: u32,
    generation: &str,
) -> Result<ReviewAnalysisPage> {
    #[cfg(feature = "test-fixtures")]
    REVIEW_ANALYSIS_PAGE_DECODE_COUNT.with(|count| count.set(count.get() + 1));
    if row.payload.len() > MAX_REVIEW_ANALYSIS_CHUNK_BYTES {
        return Err(invalid("review analysis stack page byte count is invalid"));
    }
    let page: ReviewAnalysisPage = serde_json::from_slice(&row.payload)
        .map_err(|error| invalid(format!("review analysis stack page is invalid: {error}")))?;
    if page.generation != generation
        || page.ordinal != ordinal
        || page.stack.id != row.stack_id
        || page.file_tree.stack_id != row.stack_id
    {
        return Err(invalid("review analysis stack page identity is invalid"));
    }
    Ok(page)
}

fn decode_indexed_page(
    row: StoredReviewAnalysisChunk,
    ordinal: u32,
    generation: &str,
) -> Result<ReviewAnalysisPage> {
    let page = decode_file_page(row, ordinal, generation)?;
    if page.next_ordinal.is_some_and(|next| ordinal.checked_add(1) != Some(next)) {
        return Err(invalid("review analysis stack page identity is invalid"));
    }
    Ok(page)
}

fn decode_page(
    row: StoredReviewAnalysisChunk,
    ordinal: u32,
    manifest: &ReviewAnalysisManifest,
) -> Result<ReviewAnalysisPage> {
    let stack_index = usize::try_from(ordinal)
        .map_err(|_| invalid("review analysis stack page ordinal is invalid"))?;
    let stack_id = row.stack_id.clone();
    let page = decode_file_page(row, ordinal, &manifest.generation)?;
    let expected_next = if stack_index + 1 < manifest.stack_ids.len() {
        Some(
            ordinal
                .checked_add(1)
                .ok_or_else(|| invalid("review analysis next page ordinal is unrepresentable"))?,
        )
    } else {
        None
    };
    if page.next_ordinal != expected_next || manifest.stack_ids.get(stack_index) != Some(&stack_id)
    {
        return Err(invalid("review analysis stack page identity is invalid"));
    }
    Ok(page)
}

#[cfg(feature = "test-fixtures")]
std::thread_local! {
    static REVIEW_ANALYSIS_PAGE_DECODE_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(feature = "test-fixtures")]
pub fn take_review_analysis_page_decode_count() -> usize {
    REVIEW_ANALYSIS_PAGE_DECODE_COUNT.with(|count| count.replace(0))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewComparisonCapture {
    pub target_provider_repository_id: String,
    pub target_ref: String,
    pub target_tip_oid: String,
    pub head_oid: String,
    pub effective_base_oid: String,
    pub reconciliation_digest: String,
    pub candidate_metadata: String,
    pub captured_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewPublicationSelector {
    pub provider_account_id: String,
    pub provider_repository_id: String,
    pub pull_request_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewPublicationBaseline {
    selector: ReviewPublicationSelector,
    head_oid: CommitOid,
    registered_base_oid: Option<CommitOid>,
    lifetime_epoch: i64,
    publication_generation: i64,
    projection_generation: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OwnedScope {
    account_id: RecordId,
    repository_id: RecordId,
    pull_request_id: RecordId,
    base_oid: CommitOid,
    head_oid: CommitOid,
    registered_base_oid: Option<CommitOid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OwnedPullRequest {
    account_id: RecordId,
    repository_id: RecordId,
    pull_request_id: RecordId,
    head_oid: CommitOid,
    registered_base_oid: Option<CommitOid>,
    provider_kind: StoredProviderKind,
}

fn section_node_id(file_id: &str, section_id: &str) -> String {
    format!("{file_id}{SECTION_NODE_SEPARATOR}{section_id}")
}

fn bounded_chunk_bytes<T: serde::Serialize>(value: &T, subject: &str) -> Result<Vec<u8>> {
    let payload = serde_json::to_vec(value)
        .map_err(|error| invalid(format!("review analysis {subject} JSON is invalid: {error}")))?;
    if payload.len() > MAX_REVIEW_ANALYSIS_CHUNK_BYTES {
        return Err(invalid(format!(
            "review analysis {subject} exceeds {MAX_REVIEW_ANALYSIS_CHUNK_BYTES} bytes"
        )));
    }
    Ok(payload)
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::Validation { reason: reason.into() }
}

fn provider_kind(kind: ProviderKind) -> StoredProviderKind {
    match kind {
        ProviderKind::GitHub => StoredProviderKind::GitHub,
        ProviderKind::GitLab => StoredProviderKind::GitLab,
    }
}

fn review_provider_kind(kind: StoredProviderKind) -> ProviderKind {
    match kind {
        StoredProviderKind::GitHub => ProviderKind::GitHub,
        StoredProviderKind::GitLab => ProviderKind::GitLab,
    }
}

fn validate_digest(value: &str) -> Result<()> {
    let valid = value.len() == 64
        && value.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase());
    if !valid {
        return Err(invalid(format!("{INVALID_CAPTURE}: reconciliation digest")));
    }
    Ok(())
}

fn validate_metadata(value: &str) -> Result<()> {
    if value.len() > MAX_CANDIDATE_METADATA_BYTES {
        return Err(invalid(format!("{INVALID_CAPTURE}: candidate metadata exceeds its limit")));
    }
    let metadata: serde_json::Value = serde_json::from_str(value)
        .map_err(|_| invalid(format!("{INVALID_CAPTURE}: candidate metadata is not JSON")))?;
    if !metadata.is_object() {
        return Err(invalid(format!("{INVALID_CAPTURE}: candidate metadata is not an object")));
    }
    Ok(())
}

fn capture_values(
    capture: &ReviewComparisonCapture,
) -> Result<(RecordId, CommitOid, CommitOid, CommitOid)> {
    if capture.target_ref.is_empty()
        || capture.target_ref.len() > 512
        || capture.target_ref.chars().any(char::is_control)
        || capture.captured_at < 0
    {
        return Err(invalid(format!("{INVALID_CAPTURE}: target ref or timestamp")));
    }
    validate_digest(&capture.reconciliation_digest)?;
    validate_metadata(&capture.candidate_metadata)?;
    Ok((
        RecordId::parse(&capture.target_provider_repository_id)?,
        CommitOid::parse(&capture.target_tip_oid)?,
        CommitOid::parse(&capture.head_oid)?,
        CommitOid::parse(&capture.effective_base_oid)?,
    ))
}

fn resolve_publication_selector(
    snapshot: &Snapshot,
    selector: &ReviewPublicationSelector,
) -> Result<OwnedPullRequest> {
    let account_id = RecordId::parse(&selector.provider_account_id)?;
    let repository_id = RecordId::parse(&selector.provider_repository_id)?;
    let pull_request_id = RecordId::parse(&selector.pull_request_id)?;
    let account =
        account_store::find(snapshot, &account_id)?.ok_or_else(|| invalid(UNKNOWN_OWNERSHIP))?;
    let repository = repository_store::find(snapshot, &repository_id)?
        .ok_or_else(|| invalid(UNKNOWN_OWNERSHIP))?;
    let pull_request = pull_request_store::find(snapshot, &pull_request_id)?
        .ok_or_else(|| invalid(UNKNOWN_OWNERSHIP))?;
    if repository.provider_account_id != account_id
        || pull_request.provider_repository_id != repository_id
    {
        return Err(invalid(UNKNOWN_OWNERSHIP));
    }
    Ok(OwnedPullRequest {
        account_id,
        repository_id,
        pull_request_id,
        head_oid: pull_request.head_oid,
        registered_base_oid: pull_request.base_oid,
        provider_kind: account.provider_kind,
    })
}

fn resolve_scope(snapshot: &Snapshot, scope: &ReviewAnalysisScope) -> Result<OwnedScope> {
    let base_oid = CommitOid::parse(&scope.base_oid)?;
    let head_oid = CommitOid::parse(&scope.head_oid)?;
    let selector = ReviewPublicationSelector {
        provider_account_id: scope.provider_account_id.clone(),
        provider_repository_id: scope.provider_repository_id.clone(),
        pull_request_id: scope.pull_request_id.clone(),
    };
    let owned = resolve_publication_selector(snapshot, &selector)?;
    if owned.provider_kind != provider_kind(scope.provider_kind) || owned.head_oid != head_oid {
        return Err(invalid(UNKNOWN_OWNERSHIP));
    }
    Ok(OwnedScope {
        account_id: owned.account_id,
        repository_id: owned.repository_id,
        pull_request_id: owned.pull_request_id,
        base_oid,
        head_oid,
        registered_base_oid: owned.registered_base_oid,
    })
}

fn file_at_position(
    page: &ReviewAnalysisPage,
    positions: &HashMap<String, usize>,
    file_id: &str,
) -> Result<ReviewFile> {
    positions
        .get(file_id)
        .and_then(|index| page.files.get(*index))
        .cloned()
        .ok_or_else(|| invalid("review analysis file page is invalid"))
}

fn partition_manifest(
    analysis: &ReviewAnalysis,
    inventory: &ReviewAnalysisInventory,
    generation: &str,
) -> Result<ReviewAnalysisManifest> {
    if analysis.scope != inventory.scope
        || inventory.completeness != shared_types::ReviewInventoryCompleteness::Complete
    {
        return Err(invalid("review analysis partition inventory is invalid"));
    }
    let mut ordered_files = inventory.files.iter().collect::<Vec<_>>();
    ordered_files.sort_by(|left, right| left.path.cmp(&right.path));
    let file_ids = ordered_files.iter().map(|file| file.id.clone()).collect::<Vec<_>>();
    let expected = file_ids.iter().map(String::as_str).collect::<BTreeSet<_>>();
    let actual = analysis
        .stacks
        .iter()
        .flat_map(|stack| stack.file_ids.iter().map(String::as_str))
        .collect::<Vec<_>>();
    if expected.len() != file_ids.len()
        || actual.len() != file_ids.len()
        || actual.iter().copied().collect::<BTreeSet<_>>() != expected
    {
        return Err(invalid("review analysis stacks do not partition the file inventory"));
    }
    let stack_ids = analysis.stacks.iter().map(|stack| stack.id.clone()).collect::<Vec<_>>();
    let stack_summaries =
        analysis.stacks.iter().map(ReviewStack::summary).collect::<Result<Vec<_>>>()?;
    let manifest = ReviewAnalysisManifest {
        schema_version: analysis.schema_version.clone(),
        generation: generation.to_owned(),
        scope: analysis.scope.clone(),
        intent: analysis.intent.clone(),
        summary: analysis.summary.clone(),
        confidence: analysis.confidence,
        order_rule_version: analysis.order_rule_version,
        order_rule_digest: analysis.order_rule_digest.clone(),
        relations_truncated: analysis.relations_truncated,
        stack_ids: stack_ids.clone(),
        stack_summaries,
        file_ids,
        file_tree_stack_ids: stack_ids.clone(),
        pending_stack_ids: stack_ids,
        complete: false,
    };
    ReviewAnalysisPageValidator::new(&manifest)?;
    Ok(manifest)
}

fn decode_manifest(
    row: &StoredReviewAnalysis,
    scope: &ReviewAnalysisScope,
) -> Result<ReviewAnalysisManifest> {
    let manifest: ReviewAnalysisManifest = serde_json::from_slice(&row.payload)
        .map_err(|error| invalid(format!("review analysis manifest is invalid: {error}")))?;
    shared_types::validate_id(&manifest.generation, "review analysis generation")?;
    if manifest.schema_version != row.schema_version
        || manifest.order_rule_digest != row.order_rule_digest
        || manifest.generation != row.generation
        || manifest.scope != *scope
        || manifest.scope.base_oid != row.effective_base_oid.as_str()
        || manifest.scope.head_oid != row.head_oid.as_str()
        || manifest.stack_ids.is_empty()
        || manifest.stack_ids.iter().collect::<BTreeSet<_>>().len() != manifest.stack_ids.len()
        || manifest.pending_stack_ids.len() > manifest.stack_ids.len()
        || &manifest.stack_ids[manifest.stack_ids.len() - manifest.pending_stack_ids.len()..]
            != manifest.pending_stack_ids.as_slice()
        || manifest.complete && !manifest.pending_stack_ids.is_empty()
    {
        return Err(invalid(INVALID_PROVENANCE));
    }
    Ok(manifest)
}

fn pull_request_key(pull_request_id: &RecordId) -> RecordKey {
    RecordKey::new().text(pull_request_id.as_str())
}

fn analysis_key(pull_request_id: &RecordId, analysis_id: &str) -> RecordKey {
    pull_request_key(pull_request_id).text(analysis_id)
}

fn analysis_prefix(analysis_id: &str) -> RecordKey {
    RecordKey::new().text(analysis_id)
}

fn chunk_key(analysis_id: &str, ordinal: u32) -> RecordKey {
    analysis_prefix(analysis_id).u32(ordinal)
}

fn file_index_key(analysis_id: &str, file_id: &str) -> RecordKey {
    analysis_prefix(analysis_id).text(file_id)
}

fn section_key(analysis_id: &str, section_node_id: &str) -> RecordKey {
    analysis_prefix(analysis_id).text(section_node_id)
}

fn expansion_key(
    analysis_id: &str,
    kind: &str,
    file_id: &str,
    section_id: Option<&str>,
) -> RecordKey {
    let key = analysis_prefix(analysis_id).text(kind).text(file_id);
    match section_id {
        Some(section_id) => key.text(section_id),
        None => key.text(""),
    }
}

fn teammate_key(account_id: &RecordId, login: &str) -> RecordKey {
    RecordKey::new().text(account_id.as_str()).text(login)
}

fn comparison(
    snapshot: &Snapshot,
    pull_request_id: &RecordId,
) -> Result<Option<StoredReviewComparison>> {
    Ok(snapshot
        .get(&REVIEW_COMPARISONS, &pull_request_key(pull_request_id))?
        .map(|record| record.value))
}

fn publication_state(
    snapshot: &Snapshot,
    pull_request_id: &RecordId,
) -> Result<StoredReviewPublicationState> {
    snapshot
        .get(&REVIEW_PUBLICATION_STATES, &pull_request_key(pull_request_id))?
        .map(|record| record.value)
        .ok_or_else(|| invalid(MISSING_PUBLICATION_STATE))
}

struct ReviewAggregate {
    pull_request_id: RecordId,
    state: Option<StoredReviewPublicationState>,
    state_version: RecordVersion,
    state_dirty: bool,
    comparison: Option<StoredReviewComparison>,
    comparison_dirty: bool,
    analyses: BTreeMap<String, StoredReviewAnalysis>,
    dirty: BTreeSet<String>,
    removed: BTreeSet<String>,
}

impl ReviewAggregate {
    fn load(snapshot: &Snapshot, pull_request_id: &RecordId) -> Result<Self> {
        let key = pull_request_key(pull_request_id);
        let state = snapshot.get(&REVIEW_PUBLICATION_STATES, &key)?.map(|record| record.value);
        let analyses = snapshot
            .scan_prefix(&REVIEW_ANALYSES, &key)?
            .into_iter()
            .map(|(_, record)| (record.value.id.as_str().to_owned(), record.value))
            .collect();
        Ok(Self {
            pull_request_id: pull_request_id.clone(),
            state,
            state_version: snapshot.version(&REVIEW_PUBLICATION_STATES, &key)?,
            state_dirty: false,
            comparison: comparison(snapshot, pull_request_id)?,
            comparison_dirty: false,
            analyses,
            dirty: BTreeSet::new(),
            removed: BTreeSet::new(),
        })
    }

    fn state(&self) -> Result<StoredReviewPublicationState> {
        self.state.ok_or_else(|| invalid(MISSING_PUBLICATION_STATE))
    }

    fn state_mut(&mut self) -> Result<&mut StoredReviewPublicationState> {
        self.state_dirty = true;
        self.state.as_mut().ok_or_else(|| invalid(MISSING_PUBLICATION_STATE))
    }

    fn register_inserted(&mut self) -> Result<()> {
        self.state_dirty = true;
        self.state = Some(match self.state {
            Some(current) => StoredReviewPublicationState {
                lifetime_epoch: current
                    .lifetime_epoch
                    .checked_add(1)
                    .ok_or_else(|| invalid(PUBLICATION_EPOCH_OVERFLOW))?,
                publication_generation: current
                    .publication_generation
                    .checked_add(1)
                    .ok_or_else(|| invalid(PUBLICATION_GENERATION_OVERFLOW))?,
                projection_generation: current.projection_generation,
            },
            None => StoredReviewPublicationState {
                lifetime_epoch: 1,
                publication_generation: 1,
                projection_generation: 0,
            },
        });
        Ok(())
    }

    fn advance_generation(&mut self, expected_projection_generation: i64) -> Result<()> {
        let state = self.state_mut()?;
        if state.projection_generation != expected_projection_generation {
            return Err(invalid(STALE_COMPARISON));
        }
        state.publication_generation = state
            .publication_generation
            .checked_add(1)
            .ok_or_else(|| invalid(PUBLICATION_GENERATION_OVERFLOW))?;
        Ok(())
    }

    fn set_comparison(&mut self, comparison: StoredReviewComparison) -> Result<()> {
        let state = self.state_mut()?;
        state.projection_generation = state
            .projection_generation
            .checked_add(1)
            .ok_or_else(|| invalid(PROJECTION_GENERATION_OVERFLOW))?;
        self.comparison = Some(comparison);
        self.comparison_dirty = true;
        Ok(())
    }

    fn invalidate_valid(&mut self, at: i64, selected: impl Fn(&StoredReviewAnalysis) -> bool) {
        for analysis in self.analyses.values_mut() {
            if analysis.is_valid && selected(analysis) {
                analysis.is_valid = false;
                analysis.invalidated_at = Some(at);
                self.dirty.insert(analysis.id.as_str().to_owned());
            }
        }
    }

    fn remove(&mut self, analysis_id: &str) {
        self.analyses.remove(analysis_id);
        self.dirty.remove(analysis_id);
        self.removed.insert(analysis_id.to_owned());
    }

    fn prune(&mut self, now: i64) -> Result<()> {
        let valid_cutoff = now
            .checked_sub(RETENTION_DAYS.saturating_mul(SECONDS_PER_DAY))
            .ok_or_else(|| invalid("review analysis retention timestamp underflowed"))?;
        let invalid_cutoff = now
            .checked_sub(INVALID_RETENTION_DAYS.saturating_mul(SECONDS_PER_DAY))
            .ok_or_else(|| invalid("review analysis retention timestamp underflowed"))?;
        let expired = self
            .analyses
            .values()
            .filter(|analysis| {
                if analysis.is_valid {
                    analysis.saved_at < valid_cutoff
                } else {
                    analysis.invalidated_at.is_some_and(|at| at < invalid_cutoff)
                }
            })
            .map(|analysis| analysis.id.as_str().to_owned())
            .collect::<Vec<_>>();
        for analysis_id in expired {
            self.remove(&analysis_id);
        }
        let mut invalid_heads = self
            .analyses
            .values()
            .filter(|analysis| !analysis.is_valid)
            .map(|analysis| (analysis.invalidated_at, analysis.id.as_str().to_owned()))
            .collect::<Vec<_>>();
        invalid_heads.sort_by(|left, right| right.cmp(left));
        for (_, analysis_id) in invalid_heads.into_iter().skip(MAX_INVALID_HEADS_PER_PULL_REQUEST) {
            self.remove(&analysis_id);
        }
        Ok(())
    }

    fn analysis_mut(&mut self, analysis_id: &str) -> Result<&mut StoredReviewAnalysis> {
        self.dirty.insert(analysis_id.to_owned());
        self.analyses.get_mut(analysis_id).ok_or_else(|| invalid(MISSING_PUBLICATION_MANIFEST))
    }

    fn insert_analysis(&mut self, analysis: StoredReviewAnalysis) {
        let analysis_id = analysis.id.as_str().to_owned();
        self.dirty.insert(analysis_id.clone());
        self.analyses.insert(analysis_id, analysis);
    }

    fn generation_row(&self, owned: &OwnedScope, generation: &str) -> Result<StoredReviewAnalysis> {
        self.analyses
            .values()
            .find(|row| is_generation_row(row, owned, generation))
            .cloned()
            .ok_or_else(|| invalid(MISSING_PUBLICATION_MANIFEST))
    }

    fn finish(mut self, writes: &mut WriteSet) -> Result<()> {
        for analysis_id in &self.dirty {
            let analysis = self
                .analyses
                .get(analysis_id)
                .ok_or_else(|| invalid(MISSING_PUBLICATION_MANIFEST))?;
            writes.put(
                &REVIEW_ANALYSES,
                &analysis_key(&self.pull_request_id, analysis_id),
                analysis,
            )?;
        }
        for analysis_id in &self.removed {
            writes.delete(&REVIEW_ANALYSES, &analysis_key(&self.pull_request_id, analysis_id))?;
            let prefix = analysis_prefix(analysis_id);
            writes.delete_prefix(&REVIEW_ANALYSIS_CHUNKS, &prefix)?;
            writes.delete_prefix(&REVIEW_ANALYSIS_FILE_INDEX, &prefix)?;
            writes.delete_prefix(&REVIEW_ANALYSIS_SECTIONS, &prefix)?;
            writes.delete_prefix(&REVIEW_ANALYSIS_NODE_EXPANSIONS, &prefix)?;
        }
        if self.comparison_dirty
            && let Some(comparison) = &self.comparison
        {
            writes.put(
                &REVIEW_COMPARISONS,
                &pull_request_key(&self.pull_request_id),
                comparison,
            )?;
        }
        if self.state_dirty
            && let Some(state) = &self.state
        {
            writes.put_if(
                &REVIEW_PUBLICATION_STATES,
                &pull_request_key(&self.pull_request_id),
                self.state_version,
                state,
            )?;
        }
        self.dirty.clear();
        Ok(())
    }
}

fn is_generation_row(row: &StoredReviewAnalysis, owned: &OwnedScope, generation: &str) -> bool {
    row.provider_account_id == owned.account_id
        && row.provider_repository_id == owned.repository_id
        && row.effective_base_oid == owned.base_oid
        && row.head_oid == owned.head_oid
        && row.generation == generation
}

fn generation_row(
    snapshot: &Snapshot,
    owned: &OwnedScope,
    generation: &str,
) -> Result<StoredReviewAnalysis> {
    snapshot
        .scan_prefix(&REVIEW_ANALYSES, &pull_request_key(&owned.pull_request_id))?
        .into_iter()
        .map(|(_, record)| record.value)
        .find(|row| is_generation_row(row, owned, generation))
        .ok_or_else(|| invalid(MISSING_PUBLICATION_MANIFEST))
}

pub(crate) struct ReviewPublicationCursor {
    scope: ReviewAnalysisScope,
    row: StoredReviewAnalysis,
    manifest: ReviewAnalysisManifest,
    pending_offset: usize,
}

impl ReviewPublicationCursor {
    fn decode(scope: &ReviewAnalysisScope, mut row: StoredReviewAnalysis) -> Result<Self> {
        let manifest = decode_manifest(&row, scope)?;
        row.payload = bounded_chunk_bytes(&manifest, "manifest")?;
        let pending = serde_json::to_vec(&manifest.pending_stack_ids)
            .map_err(|error| invalid(format!("review analysis manifest is invalid: {error}")))?;
        let pending_end = row
            .payload
            .iter()
            .rposition(|byte| *byte == PENDING_ARRAY_CLOSE)
            .ok_or_else(|| invalid(INVALID_PROVENANCE))?;
        let pending_offset = (pending_end + 1)
            .checked_sub(pending.len())
            .ok_or_else(|| invalid(INVALID_PROVENANCE))?;
        if row.payload.get(pending_offset..=pending_end) != Some(pending.as_slice()) {
            return Err(invalid(INVALID_PROVENANCE));
        }
        Ok(Self { scope: scope.clone(), row, manifest, pending_offset })
    }

    fn describes(&self, scope: &ReviewAnalysisScope, row: &StoredReviewAnalysis) -> bool {
        self.scope == *scope && self.row == *row
    }

    fn payload_without_first_pending(&self, stack_id: &str) -> Result<Vec<u8>> {
        let element = serde_json::to_vec(stack_id)
            .map_err(|error| invalid(format!("review analysis stack id is invalid: {error}")))?;
        let payload = &self.row.payload;
        let first = self.pending_offset + 1;
        let after = first + element.len();
        let resume = match payload.get(after) {
            Some(&PENDING_ARRAY_SEPARATOR) => after + 1,
            Some(&PENDING_ARRAY_CLOSE) => after,
            Some(_) | None => return Err(invalid(INVALID_PROVENANCE)),
        };
        if payload.get(self.pending_offset) != Some(&PENDING_ARRAY_OPEN)
            || payload.get(first..after) != Some(element.as_slice())
        {
            return Err(invalid(INVALID_PROVENANCE));
        }
        let head = payload.get(..first).ok_or_else(|| invalid(INVALID_PROVENANCE))?;
        let tail = payload.get(resume..).ok_or_else(|| invalid(INVALID_PROVENANCE))?;
        Ok([head, tail].concat())
    }
}

fn stage_page(
    writes: &mut WriteSet,
    analysis_id: &RecordId,
    page: &ReviewAnalysisPage,
) -> Result<()> {
    let analysis_id = analysis_id.as_str();
    writes.put(
        &REVIEW_ANALYSIS_CHUNKS,
        &chunk_key(analysis_id, page.ordinal),
        &StoredReviewAnalysisChunk {
            stack_id: page.stack.id.clone(),
            payload: bounded_chunk_bytes(page, "stack page")?,
        },
    )?;
    for file_id in &page.stack.file_ids {
        writes.put(
            &REVIEW_ANALYSIS_FILE_INDEX,
            &file_index_key(analysis_id, file_id),
            &page.ordinal,
        )?;
    }
    for file in &page.files {
        if let Some(tree) = &file.section_tree {
            for section in &tree.sections {
                writes.put(
                    &REVIEW_ANALYSIS_SECTIONS,
                    &section_key(analysis_id, &section_node_id(&file.id, &section.id)),
                    &StoredReviewAnalysisSection {
                        file_id: file.id.clone(),
                        ordinal: page.ordinal,
                    },
                )?;
            }
        }
    }
    Ok(())
}

fn comparison_matches(
    existing: &StoredReviewComparison,
    owned: &OwnedScope,
    capture: &ReviewComparisonCapture,
) -> Result<bool> {
    let (target_repository_id, target_tip_oid, head_oid, effective_base_oid) =
        capture_values(capture)?;
    Ok(existing.pull_request_id == owned.pull_request_id
        && existing.captured_at >= 0
        && existing.provider_account_id == owned.account_id
        && existing.provider_repository_id == owned.repository_id
        && existing.target_provider_repository_id == target_repository_id
        && existing.target_ref == capture.target_ref
        && existing.target_tip_oid == target_tip_oid
        && existing.head_oid == head_oid
        && existing.effective_base_oid == effective_base_oid
        && existing.reconciliation_digest == capture.reconciliation_digest
        && existing.candidate_metadata == capture.candidate_metadata)
}

fn validate_capture_ownership(
    snapshot: &Snapshot,
    owned: &OwnedScope,
    capture: &ReviewComparisonCapture,
) -> Result<(RecordId, CommitOid, CommitOid, CommitOid)> {
    let values = capture_values(capture)?;
    let (target_repository_id, _, head_oid, effective_base_oid) = &values;
    if head_oid != &owned.head_oid || effective_base_oid != &owned.base_oid {
        return Err(invalid(STALE_COMPARISON));
    }
    let target_repository = repository_store::find(snapshot, target_repository_id)?
        .ok_or_else(|| invalid(UNKNOWN_OWNERSHIP))?;
    if target_repository.provider_account_id != owned.account_id {
        return Err(invalid(UNKNOWN_OWNERSHIP));
    }
    Ok(values)
}

fn baseline_matches(
    baseline: &ReviewPublicationBaseline,
    owned: &OwnedScope,
    state: &StoredReviewPublicationState,
) -> bool {
    baseline.selector.provider_account_id == owned.account_id.as_str()
        && baseline.selector.provider_repository_id == owned.repository_id.as_str()
        && baseline.selector.pull_request_id == owned.pull_request_id.as_str()
        && baseline.head_oid == owned.head_oid
        && baseline.registered_base_oid == owned.registered_base_oid
        && baseline.lifetime_epoch == state.lifetime_epoch
        && baseline.publication_generation == state.publication_generation
        && baseline.projection_generation == state.projection_generation
}

pub(crate) fn snapshot_review_publication(
    snapshot: &Snapshot,
    selector: &ReviewPublicationSelector,
) -> Result<ReviewPublicationBaseline> {
    let owned = resolve_publication_selector(snapshot, selector)?;
    let state = publication_state(snapshot, &owned.pull_request_id)?;
    Ok(ReviewPublicationBaseline {
        selector: selector.clone(),
        head_oid: owned.head_oid,
        registered_base_oid: owned.registered_base_oid,
        lifetime_epoch: state.lifetime_epoch,
        publication_generation: state.publication_generation,
        projection_generation: state.projection_generation,
    })
}

fn stage_replace_comparison(
    snapshot: &Snapshot,
    aggregate: &mut ReviewAggregate,
    owned: &OwnedScope,
    capture: &ReviewComparisonCapture,
) -> Result<()> {
    let (target_repository_id, target_tip_oid, head_oid, effective_base_oid) =
        validate_capture_ownership(snapshot, owned, capture)?;
    let unchanged = match &aggregate.comparison {
        Some(existing) => comparison_matches(existing, owned, capture)?,
        None => false,
    };
    if !unchanged {
        aggregate.invalidate_valid(capture.captured_at, |_| true);
    }
    aggregate.set_comparison(StoredReviewComparison {
        pull_request_id: owned.pull_request_id.clone(),
        provider_account_id: owned.account_id.clone(),
        provider_repository_id: owned.repository_id.clone(),
        target_provider_repository_id: target_repository_id,
        target_ref: capture.target_ref.clone(),
        target_tip_oid,
        head_oid,
        effective_base_oid,
        reconciliation_digest: capture.reconciliation_digest.clone(),
        candidate_metadata: capture.candidate_metadata.clone(),
        captured_at: capture.captured_at,
    })?;
    aggregate.prune(capture.captured_at)
}

pub(crate) fn stage_review_effects(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    effects: &[ReviewAnalysisEffect],
    observed_at: i64,
) -> Result<()> {
    let mut aggregates: BTreeMap<String, ReviewAggregate> = BTreeMap::new();
    for effect in effects {
        if !effect.inserted && !effect.invalidates_comparison {
            continue;
        }
        let aggregate = match aggregates.entry(effect.pull_request_id.as_str().to_owned()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                entry.insert(ReviewAggregate::load(snapshot, &effect.pull_request_id)?)
            }
        };
        if effect.inserted {
            aggregate.register_inserted()?;
        }
        if effect.invalidates_comparison {
            let projection_generation = aggregate.state()?.projection_generation;
            aggregate.invalidate_valid(observed_at, |_| true);
            aggregate.prune(observed_at)?;
            aggregate.advance_generation(projection_generation)?;
        }
    }
    for aggregate in aggregates.into_values() {
        aggregate.finish(writes)?;
    }
    Ok(())
}

struct ReviewAnalysisSave<'a> {
    analysis: &'a ReviewAnalysis,
    inventory: &'a ReviewAnalysisInventory,
    capture: &'a ReviewComparisonCapture,
    saved_at: i64,
    publish_pages: bool,
    staged: bool,
}

fn stage_save(
    snapshot: &Snapshot,
    aggregate: &mut ReviewAggregate,
    writes: &mut WriteSet,
    save: ReviewAnalysisSave<'_>,
) -> Result<String> {
    let ReviewAnalysisSave { analysis, inventory, capture, saved_at, publish_pages, staged } = save;
    if saved_at < 0 {
        return Err(invalid("review analysis saved timestamp is invalid"));
    }
    let owned = resolve_scope(snapshot, &analysis.scope)?;
    if inventory.scope != analysis.scope {
        return Err(invalid("review analysis inventory scope does not match analysis"));
    }
    validate_capture_ownership(snapshot, &owned, capture)?;
    let generation = RecordId::generate()?;
    let manifest = if publish_pages {
        analysis.manifest(inventory, generation.as_str())?
    } else {
        partition_manifest(analysis, inventory, generation.as_str())?
    };
    let payload = bounded_chunk_bytes(&manifest, "manifest")?;
    if !staged {
        aggregate.invalidate_valid(saved_at, |row| {
            row.effective_base_oid != owned.base_oid || row.head_oid != owned.head_oid
        });
    }
    let existing_id = if staged {
        None
    } else {
        aggregate
            .analyses
            .values()
            .find(|row| {
                row.is_valid
                    && row.provider_account_id == owned.account_id
                    && row.provider_repository_id == owned.repository_id
                    && row.effective_base_oid == owned.base_oid
                    && row.head_oid == owned.head_oid
            })
            .map(|row| row.id.clone())
    };
    let analysis_id = match existing_id {
        Some(existing_id) => {
            let row = aggregate.analysis_mut(existing_id.as_str())?;
            row.schema_version = REVIEW_ANALYSIS_SCHEMA_VERSION.to_owned();
            row.generation = generation.as_str().to_owned();
            row.payload = payload;
            row.reconciliation_digest = capture.reconciliation_digest.clone();
            row.order_rule_digest = analysis.order_rule_digest.clone();
            row.candidate_metadata = capture.candidate_metadata.clone();
            row.saved_at = saved_at;
            existing_id
        }
        None => {
            let id = RecordId::generate()?;
            aggregate.insert_analysis(StoredReviewAnalysis {
                id: id.clone(),
                provider_account_id: owned.account_id.clone(),
                provider_repository_id: owned.repository_id.clone(),
                pull_request_id: owned.pull_request_id.clone(),
                effective_base_oid: owned.base_oid.clone(),
                head_oid: owned.head_oid.clone(),
                schema_version: REVIEW_ANALYSIS_SCHEMA_VERSION.to_owned(),
                generation: generation.as_str().to_owned(),
                is_valid: !staged,
                payload,
                reconciliation_digest: capture.reconciliation_digest.clone(),
                candidate_metadata: capture.candidate_metadata.clone(),
                saved_at,
                invalidated_at: staged.then_some(saved_at),
                order_rule_digest: analysis.order_rule_digest.clone(),
            });
            id
        }
    };
    let prefix = analysis_prefix(analysis_id.as_str());
    writes.delete_prefix(&REVIEW_ANALYSIS_CHUNKS, &prefix)?;
    writes.delete_prefix(&REVIEW_ANALYSIS_FILE_INDEX, &prefix)?;
    writes.delete_prefix(&REVIEW_ANALYSIS_SECTIONS, &prefix)?;
    if publish_pages {
        for page in analysis.pages(generation.as_str()) {
            stage_page(writes, &analysis_id, &page?)?;
        }
    }
    if !staged {
        aggregate.prune(saved_at)?;
    }
    Ok(generation.to_string())
}

pub(crate) fn publish_review_analysis(
    engine: &DurableEngine,
    baseline: &ReviewPublicationBaseline,
    analysis: &ReviewAnalysis,
    inventory: &ReviewAnalysisInventory,
    capture: &ReviewComparisonCapture,
    saved_at: i64,
) -> Result<()> {
    if saved_at < 0 {
        return Err(invalid("review analysis saved timestamp is invalid"));
    }
    if inventory.scope != analysis.scope {
        return Err(invalid("review analysis inventory scope does not match analysis"));
    }
    engine.commit_optimistic(|snapshot| {
        let owned = resolve_scope(snapshot, &analysis.scope)?;
        let mut aggregate = ReviewAggregate::load(snapshot, &owned.pull_request_id)?;
        let state = aggregate.state()?;
        if !baseline_matches(baseline, &owned, &state) {
            return Err(invalid(STALE_COMPARISON));
        }
        let next_projection_generation = state
            .projection_generation
            .checked_add(1)
            .ok_or_else(|| invalid(PROJECTION_GENERATION_OVERFLOW))?;
        let mut writes = WriteSet::new();
        stage_replace_comparison(snapshot, &mut aggregate, &owned, capture)?;
        stage_save(
            snapshot,
            &mut aggregate,
            &mut writes,
            ReviewAnalysisSave {
                analysis,
                inventory,
                capture,
                saved_at,
                publish_pages: true,
                staged: false,
            },
        )?;
        aggregate.advance_generation(next_projection_generation)?;
        aggregate.finish(&mut writes)?;
        Ok((writes, ()))
    })
}

pub(crate) fn begin_review_analysis_publication(
    engine: &DurableEngine,
    baseline: &ReviewPublicationBaseline,
    analysis: &ReviewAnalysis,
    inventory: &ReviewAnalysisInventory,
    capture: &ReviewComparisonCapture,
    saved_at: i64,
) -> Result<ReviewAnalysisManifest> {
    if saved_at < 0 || inventory.scope != analysis.scope {
        return Err(invalid("review analysis publication input is invalid"));
    }
    engine.commit_optimistic(|snapshot| {
        let owned = resolve_scope(snapshot, &analysis.scope)?;
        let mut aggregate = ReviewAggregate::load(snapshot, &owned.pull_request_id)?;
        let state = aggregate.state()?;
        if !baseline_matches(baseline, &owned, &state) {
            return Err(invalid(STALE_COMPARISON));
        }
        let mut writes = WriteSet::new();
        let generation = stage_save(
            snapshot,
            &mut aggregate,
            &mut writes,
            ReviewAnalysisSave {
                analysis,
                inventory,
                capture,
                saved_at,
                publish_pages: false,
                staged: true,
            },
        )?;
        aggregate.advance_generation(state.projection_generation)?;
        let row = aggregate.generation_row(&owned, &generation)?;
        let manifest = decode_manifest(&row, &analysis.scope)?;
        aggregate.finish(&mut writes)?;
        Ok((writes, manifest))
    })
}

pub(crate) fn publish_review_analysis_stack(
    engine: &DurableEngine,
    scope: &ReviewAnalysisScope,
    page: &ReviewAnalysisPage,
    cursor: Option<ReviewPublicationCursor>,
) -> Result<(ReviewAnalysisManifest, ReviewPublicationCursor)> {
    let (fresh, row) = engine.commit_optimistic(|snapshot| {
        let owned = resolve_scope(snapshot, scope)?;
        let row = generation_row(snapshot, &owned, &page.generation)?;
        let fresh = match cursor.as_ref().filter(|cursor| cursor.describes(scope, &row)) {
            Some(_) => None,
            None => Some(ReviewPublicationCursor::decode(scope, row)?),
        };
        let current = fresh
            .as_ref()
            .or(cursor.as_ref())
            .ok_or_else(|| invalid(MISSING_PUBLICATION_MANIFEST))?;
        let manifest = &current.manifest;
        if manifest.complete || manifest.pending_stack_ids.first() != Some(&page.stack.id) {
            return Err(invalid("review analysis stack publication is out of order"));
        }
        let ordinal = usize::try_from(page.ordinal)
            .map_err(|_| invalid("review analysis page ordinal is unrepresentable"))?;
        if let Some(summary) = manifest.stack_summaries.get(ordinal)
            && (summary.title != page.stack.title
                || usize::try_from(summary.file_count)
                    .map_err(|_| invalid("review stack file count is unrepresentable"))?
                    != page.files.len())
        {
            return Err(invalid("review stack page does not match its manifest summary"));
        }
        if manifest.stack_ids.get(ordinal) != Some(&page.stack.id)
            || page.generation != manifest.generation
            || page.file_tree.stack_id != page.stack.id
            || page.files.len() != page.stack.file_ids.len()
            || page.files.iter().map(|file| file.id.as_str()).collect::<BTreeSet<_>>()
                != page.stack.file_ids.iter().map(String::as_str).collect::<BTreeSet<_>>()
        {
            return Err(invalid("review analysis stack page identity is invalid"));
        }
        let mut writes = WriteSet::new();
        stage_page(&mut writes, &current.row.id, page)?;
        let published = StoredReviewAnalysis {
            payload: current.payload_without_first_pending(&page.stack.id)?,
            ..current.row.clone()
        };
        writes.put(
            &REVIEW_ANALYSES,
            &analysis_key(&owned.pull_request_id, published.id.as_str()),
            &published,
        )?;
        Ok((writes, (fresh, published)))
    })?;
    let previous = fresh.or(cursor).ok_or_else(|| invalid(MISSING_PUBLICATION_MANIFEST))?;
    let mut manifest = previous.manifest;
    manifest.pending_stack_ids.remove(0);
    Ok((
        manifest.clone(),
        ReviewPublicationCursor {
            scope: previous.scope,
            row,
            manifest,
            pending_offset: previous.pending_offset,
        },
    ))
}

pub(crate) fn complete_review_analysis_publication(
    engine: &DurableEngine,
    scope: &ReviewAnalysisScope,
    generation: &str,
    capture: &ReviewComparisonCapture,
    expected_link: Option<&RepositoryProviderLinkRecord>,
) -> Result<()> {
    engine.commit_optimistic(|snapshot| {
        if let Some(expected_link) = expected_link {
            let current = repository_provider_link::find_by_provider_repository(
                snapshot,
                &expected_link.provider_repository_id,
            )?;
            if expected_link.provider_repository_id.as_str()
                != scope.provider_repository_id.as_str()
                || current.as_ref() != Some(expected_link)
            {
                return Err(Error::ReviewRepository {
                    reason: ReviewRepositoryRejection::IdentityMismatch,
                });
            }
        }
        let owned = resolve_scope(snapshot, scope)?;
        let mut aggregate = ReviewAggregate::load(snapshot, &owned.pull_request_id)?;
        let row = aggregate.generation_row(&owned, generation)?;
        let mut manifest = decode_manifest(&row, scope)?;
        if row.is_valid
            || row.invalidated_at.is_none()
            || row.reconciliation_digest != capture.reconciliation_digest
            || row.candidate_metadata != capture.candidate_metadata
            || manifest.generation != generation
            || manifest.complete
            || !manifest.pending_stack_ids.is_empty()
        {
            return Err(invalid("review analysis publication is incomplete"));
        }
        let mut validator = ReviewAnalysisPageValidator::new(&manifest)?;
        let stack_count = u32::try_from(manifest.stack_ids.len())
            .map_err(|_| invalid("review analysis page ordinal is unrepresentable"))?;
        for ordinal in 0..stack_count {
            let chunk = snapshot
                .get(&REVIEW_ANALYSIS_CHUNKS, &chunk_key(row.id.as_str(), ordinal))?
                .ok_or_else(|| invalid("review analysis stack page is missing"))?;
            validator.accept(&decode_page(chunk.value, ordinal, &manifest)?)?;
        }
        validator.finish()?;
        let indexed_files = snapshot
            .scan_prefix(&REVIEW_ANALYSIS_FILE_INDEX, &analysis_prefix(row.id.as_str()))?
            .len();
        if indexed_files != manifest.file_ids.len() {
            return Err(invalid("review analysis file index is incomplete"));
        }
        stage_replace_comparison(snapshot, &mut aggregate, &owned, capture)?;
        aggregate.invalidate_valid(row.saved_at, |_| true);
        manifest.complete = true;
        let payload = bounded_chunk_bytes(&manifest, "manifest")?;
        let completed = aggregate.analysis_mut(row.id.as_str())?;
        completed.is_valid = true;
        completed.invalidated_at = None;
        completed.payload = payload;
        aggregate.prune(row.saved_at)?;
        let mut writes = WriteSet::new();
        aggregate.finish(&mut writes)?;
        Ok((writes, ()))
    })
}

fn fetch_review_analysis_header(
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
) -> Result<Option<StoredReviewAnalysis>> {
    let owned = resolve_scope(snapshot, scope)?;
    let Some(comparison) = comparison(snapshot, &owned.pull_request_id)? else {
        return Ok(None);
    };
    if comparison.pull_request_id != owned.pull_request_id
        || comparison.captured_at < 0
        || comparison.provider_account_id != owned.account_id
        || comparison.provider_repository_id != owned.repository_id
        || comparison.head_oid != owned.head_oid
        || comparison.effective_base_oid != owned.base_oid
    {
        return Ok(None);
    }
    let row = snapshot
        .scan_prefix(&REVIEW_ANALYSES, &pull_request_key(&owned.pull_request_id))?
        .into_iter()
        .map(|(_, record)| record.value)
        .find(|row| {
            row.provider_account_id == owned.account_id
                && row.provider_repository_id == owned.repository_id
                && row.effective_base_oid == owned.base_oid
                && row.head_oid == owned.head_oid
                && row.is_valid
        });
    let Some(row) = row else { return Ok(None) };
    if row.payload.len() > MAX_REVIEW_ANALYSIS_JSON_BYTES {
        return Err(invalid("review analysis payload byte count is invalid"));
    }
    if row.id.as_str().is_empty()
        || row.saved_at < 0
        || row.schema_version != REVIEW_ANALYSIS_SCHEMA_VERSION
        || row.invalidated_at.is_some()
        || row.pull_request_id != owned.pull_request_id
        || row.reconciliation_digest != comparison.reconciliation_digest
        || row.candidate_metadata != comparison.candidate_metadata
    {
        return Err(invalid(INVALID_PROVENANCE));
    }
    shared_types::validate_id(&row.generation, "review analysis generation")?;
    Ok(Some(row))
}

pub(crate) fn current_comparison(
    snapshot: &Snapshot,
    pull_request_id: &RecordId,
) -> Result<Option<StoredReviewComparison>> {
    comparison(snapshot, pull_request_id)
}

pub(crate) fn get_review_analysis_manifest(
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
) -> Result<Option<ReviewAnalysisManifest>> {
    fetch_review_analysis_header(snapshot, scope)?
        .map(|row| decode_manifest(&row, scope))
        .transpose()
}

pub(crate) fn get_review_analysis_order_rule_digest(
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
) -> Result<Option<String>> {
    Ok(fetch_review_analysis_header(snapshot, scope)?.map(|row| row.order_rule_digest))
}

pub(crate) fn get_review_analysis_page(
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
    ordinal: u32,
) -> Result<Option<ReviewAnalysisPage>> {
    let Some(row) = fetch_review_analysis_header(snapshot, scope)? else {
        return Ok(None);
    };
    let analysis_id = row.id.as_str();
    match snapshot.get(&REVIEW_ANALYSIS_CHUNKS, &chunk_key(analysis_id, ordinal))? {
        Some(chunk) => decode_indexed_page(chunk.value, ordinal, &row.generation).map(Some),
        None => {
            let indexed = snapshot
                .scan_prefix(&REVIEW_ANALYSIS_FILE_INDEX, &analysis_prefix(analysis_id))?
                .into_iter()
                .any(|(_, record)| record.value == ordinal);
            if indexed { Err(invalid("review analysis stack page is missing")) } else { Ok(None) }
        }
    }
}

pub(crate) fn get_review_analysis_file_cached(
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
    file_id: &str,
    cache: &mut ReviewPageCache,
) -> Result<Option<ReviewFile>> {
    let Some(row) = fetch_review_analysis_header(snapshot, scope)? else {
        return Ok(None);
    };
    let Some(ordinal) = review_file_ordinal(snapshot, row.id.as_str(), file_id)? else {
        return Ok(None);
    };
    if let Some(file) = cache.cached_file(&row.id, &row.generation, ordinal, file_id)? {
        return Ok(Some(file));
    }
    let chunk = snapshot
        .get(&REVIEW_ANALYSIS_CHUNKS, &chunk_key(row.id.as_str(), ordinal))?
        .ok_or_else(|| invalid("review analysis file page is missing"))?;
    cache.file(&row.id, &row.generation, ordinal, file_id, chunk.value).map(Some)
}

pub(crate) fn has_review_analysis(
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
) -> Result<bool> {
    fetch_review_analysis_header(snapshot, scope).map(|row| row.is_some())
}

fn review_file_ordinal(
    snapshot: &Snapshot,
    analysis_id: &str,
    file_id: &str,
) -> Result<Option<u32>> {
    Ok(snapshot
        .get(&REVIEW_ANALYSIS_FILE_INDEX, &file_index_key(analysis_id, file_id))?
        .map(|record| record.value))
}

pub(crate) fn current_review_analysis_scope(
    snapshot: &Snapshot,
    selector: &ReviewPublicationSelector,
) -> Result<Option<ReviewAnalysisScope>> {
    let owned = resolve_publication_selector(snapshot, selector)?;
    let Some(comparison) = comparison(snapshot, &owned.pull_request_id)? else {
        return Ok(None);
    };
    if comparison.pull_request_id != owned.pull_request_id
        || comparison.captured_at < 0
        || comparison.provider_account_id != owned.account_id
        || comparison.provider_repository_id != owned.repository_id
        || comparison.head_oid != owned.head_oid
    {
        return Ok(None);
    }
    Ok(Some(ReviewAnalysisScope {
        provider_kind: review_provider_kind(owned.provider_kind),
        provider_account_id: owned.account_id.as_str().to_string(),
        provider_repository_id: owned.repository_id.as_str().to_string(),
        pull_request_id: owned.pull_request_id.as_str().to_string(),
        base_oid: comparison.effective_base_oid.as_str().to_string(),
        head_oid: comparison.head_oid.as_str().to_string(),
    }))
}

pub(crate) fn load_review_node_expansions(
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
    ordinal: u32,
) -> Result<Option<Vec<ReviewNodeId>>> {
    let Some(analysis) = fetch_review_analysis_header(snapshot, scope)? else {
        return Ok(None);
    };
    let analysis_id = analysis.id.as_str();
    let mut nodes = Vec::new();
    for (_, record) in
        snapshot.scan_prefix(&REVIEW_ANALYSIS_NODE_EXPANSIONS, &analysis_prefix(analysis_id))?
    {
        let expansion = record.value;
        if review_file_ordinal(snapshot, analysis_id, &expansion.file_id)? != Some(ordinal) {
            continue;
        }
        nodes.push(match expansion.section_id {
            None => ReviewNodeId::File { file_id: expansion.file_id },
            Some(section_id) => ReviewNodeId::Section { file_id: expansion.file_id, section_id },
        });
    }
    Ok(Some(nodes))
}

fn require_account(snapshot: &Snapshot, provider_account_id: &str) -> Result<RecordId> {
    let account_id = RecordId::parse(provider_account_id)?;
    account_store::find(snapshot, &account_id)?.ok_or_else(|| invalid(UNKNOWN_OWNERSHIP))?;
    Ok(account_id)
}

pub(crate) fn set_review_density(
    engine: &DurableEngine,
    request: &SetReviewDensityRequest,
) -> Result<()> {
    engine.commit_optimistic(|snapshot| {
        let account_id = require_account(snapshot, &request.provider_account_id)?;
        let mut writes = WriteSet::new();
        writes.put(
            &REVIEW_ANALYSIS_SETTINGS,
            &RecordKey::new().text(account_id.as_str()),
            &density_label(request.density).to_owned(),
        )?;
        Ok((writes, ()))
    })
}

pub(crate) fn review_density(
    snapshot: &Snapshot,
    provider_account_id: &str,
) -> Result<Option<ReviewDensity>> {
    let account_id = require_account(snapshot, provider_account_id)?;
    snapshot
        .get(&REVIEW_ANALYSIS_SETTINGS, &RecordKey::new().text(account_id.as_str()))?
        .map(|record| parse_density(&record.value))
        .transpose()
}

pub(crate) fn replace_configured_review_teammates(
    engine: &DurableEngine,
    provider_account_id: &str,
    logins: &[String],
) -> Result<()> {
    engine.commit_optimistic(|snapshot| {
        let account_id = require_account(snapshot, provider_account_id)?;
        if logins.len() > MAX_CONFIGURED_REVIEW_TEAMMATES {
            return Err(invalid("review analysis teammate set exceeds limit"));
        }
        let mut normalized = BTreeSet::new();
        for login in logins {
            validate_login(login)?;
            let folded = fold_login(login);
            if folded.len() > 256 || !normalized.insert(folded) {
                return Err(invalid("review analysis teammate set is invalid"));
            }
        }
        let mut writes = WriteSet::new();
        writes.delete_prefix(
            &REVIEW_ANALYSIS_TEAMMATES,
            &RecordKey::new().text(account_id.as_str()),
        )?;
        for login in normalized {
            writes.put(&REVIEW_ANALYSIS_TEAMMATES, &teammate_key(&account_id, &login), &login)?;
        }
        Ok((writes, ()))
    })
}

pub(crate) fn list_configured_review_teammates(
    snapshot: &Snapshot,
    provider_account_id: &str,
) -> Result<Vec<String>> {
    let account_id = require_account(snapshot, provider_account_id)?;
    let rows = snapshot
        .scan_prefix(&REVIEW_ANALYSIS_TEAMMATES, &RecordKey::new().text(account_id.as_str()))?
        .into_iter()
        .map(|(_, record)| record.value)
        .collect::<Vec<_>>();
    if rows.len() > MAX_CONFIGURED_REVIEW_TEAMMATES {
        return Err(list_limit_exceeded(
            TEAMMATES_OPERATION,
            REVIEW_ANALYSIS_TEAMMATES.name(),
            MAX_CONFIGURED_REVIEW_TEAMMATES as i64,
        ));
    }
    Ok(rows)
}

fn stage_node_expansion(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    analysis_id: &str,
    node_id: &ReviewNodeId,
    expanded: bool,
) -> Result<()> {
    let (node_kind, file_id, section_id) = node_parts(node_id)?;
    let node_exists = match section_id {
        Some(section_id) => snapshot
            .get(
                &REVIEW_ANALYSIS_SECTIONS,
                &section_key(analysis_id, &section_node_id(file_id, section_id)),
            )?
            .is_some_and(|record| record.value.file_id == file_id),
        None => review_file_ordinal(snapshot, analysis_id, file_id)?.is_some(),
    };
    if !node_exists {
        return Err(invalid("review analysis node does not belong to the current analysis"));
    }
    let key = expansion_key(analysis_id, node_kind, file_id, section_id);
    if expanded {
        writes.put(
            &REVIEW_ANALYSIS_NODE_EXPANSIONS,
            &key,
            &StoredReviewNodeExpansion {
                file_id: file_id.to_owned(),
                section_id: section_id.map(str::to_owned),
            },
        )?;
    } else {
        writes.delete(&REVIEW_ANALYSIS_NODE_EXPANSIONS, &key)?;
    }
    Ok(())
}

pub(crate) fn set_review_node_expanded(
    engine: &DurableEngine,
    request: &SetReviewNodeExpandedRequest,
) -> Result<()> {
    set_review_nodes_in_scope(
        engine,
        &request.scope,
        std::slice::from_ref(&request.node_id),
        request.expanded,
    )
}

pub(crate) fn set_review_nodes_expanded(
    engine: &DurableEngine,
    request: &SetReviewNodesExpandedRequest,
) -> Result<()> {
    if request.node_ids.is_empty() || request.node_ids.len() > MAX_REVIEW_NODE_EXPANSION_BATCH {
        return Err(Error::Validation {
            reason: format!(
                "review node expansion batch must contain 1..={MAX_REVIEW_NODE_EXPANSION_BATCH} nodes"
            ),
        });
    }
    set_review_nodes_in_scope(engine, &request.scope, &request.node_ids, request.expanded)
}

fn set_review_nodes_in_scope(
    engine: &DurableEngine,
    scope: &ReviewAnalysisScope,
    node_ids: &[ReviewNodeId],
    expanded: bool,
) -> Result<()> {
    engine.commit_optimistic(|snapshot| {
        let stored = fetch_review_analysis_header(snapshot, scope)?
            .ok_or_else(|| invalid(STALE_COMPARISON))?;
        let mut writes = WriteSet::new();
        for node_id in node_ids {
            stage_node_expansion(snapshot, &mut writes, stored.id.as_str(), node_id, expanded)?;
        }
        Ok((writes, ()))
    })
}

fn density_label(density: ReviewDensity) -> &'static str {
    match density {
        ReviewDensity::PointOne => "0.1x",
        ReviewDensity::One => "1x",
        ReviewDensity::Ten => "10x",
    }
}

fn parse_density(value: &str) -> Result<ReviewDensity> {
    match value {
        "0.1x" => Ok(ReviewDensity::PointOne),
        "1x" => Ok(ReviewDensity::One),
        "10x" => Ok(ReviewDensity::Ten),
        _ => Err(invalid(format!("review analysis density is invalid: {}", bounded_value(value)))),
    }
}

fn node_parts(node_id: &ReviewNodeId) -> Result<(&'static str, &str, Option<&str>)> {
    match node_id {
        ReviewNodeId::File { file_id } => {
            validate_node_id(file_id)?;
            Ok((FILE_NODE_KIND, file_id, None))
        }
        ReviewNodeId::Section { file_id, section_id } => {
            validate_node_id(file_id)?;
            validate_node_id(section_id)?;
            Ok((SECTION_NODE_KIND, file_id, Some(section_id)))
        }
    }
}

fn validate_node_id(value: &str) -> Result<()> {
    let valid = !value.is_empty()
        && value.len() <= 64
        && value.bytes().enumerate().all(|(index, byte)| {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || (byte == b'-' && index > 0 && index + 1 < value.len())
        });
    if !valid {
        return Err(invalid("review analysis node id is invalid"));
    }
    Ok(())
}
