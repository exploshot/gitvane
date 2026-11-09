use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::mem::size_of;
use std::sync::Arc;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary};
use shared_errors::{Error, Result};
use shared_types::provider::ProviderKind;
use shared_types::{
    MAX_REVIEW_ANALYSIS_CHUNK_BYTES, MAX_REVIEW_ANALYSIS_JSON_BYTES,
    MAX_REVIEW_NODE_EXPANSION_BATCH, REVIEW_ANALYSIS_SCHEMA_VERSION, ReviewAnalysis,
    ReviewAnalysisInventory, ReviewAnalysisManifest, ReviewAnalysisPage,
    ReviewAnalysisPageValidator, ReviewAnalysisScope, ReviewDensity, ReviewFile, ReviewNodeId,
    ReviewStack, SetReviewDensityRequest, SetReviewNodeExpandedRequest,
    SetReviewNodesExpandedRequest,
};

use crate::engine::Snapshot;
use crate::sql::error::{
    bounded_value, list_limit_exceeded, map_backend_error, sql_err, sql_failure, transaction,
};
use crate::sql::limits::MAX_CONFIGURED_REVIEW_TEAMMATES;
use crate::sql::records::{fold_login, validate_login};
use crate::sql::repositories::provider_account as account_store;
use crate::sql::repositories::provider_repository as repository_store;
use crate::sql::repositories::pull_request as pull_request_store;
use crate::sql::schema::{
    provider_account, pull_request_review_comparison, pull_request_review_publication_state,
    review_analysis, review_analysis_chunk, review_analysis_configured_teammate,
    review_analysis_file_index, review_analysis_node_expansion, review_analysis_sections,
    review_analysis_settings,
};
use crate::sql::tables::{
    PROVIDER_ACCOUNT_TABLE, PULL_REQUEST_REVIEW_COMPARISON_TABLE,
    PULL_REQUEST_REVIEW_PUBLICATION_STATE_TABLE, REVIEW_ANALYSIS_CHUNK_TABLE,
    REVIEW_ANALYSIS_CONFIGURED_TEAMMATE_TABLE, REVIEW_ANALYSIS_FILE_INDEX_TABLE,
    REVIEW_ANALYSIS_NODE_EXPANSION_TABLE, REVIEW_ANALYSIS_SECTIONS_TABLE,
    REVIEW_ANALYSIS_SETTINGS_TABLE, REVIEW_ANALYSIS_TABLE,
};

diesel::define_sql_function! {
    fn length(value: Binary) -> BigInt;
}
use crate::sql::types::{CommitOid, RecordId, StoredProviderKind};

const REPLACE_OPERATION: &str = "review_analysis_replace_comparison";
const SAVE_OPERATION: &str = "review_analysis_save";
const GET_OPERATION: &str = "review_analysis_get";
const BACKFILL_OPERATION: &str = "review_analysis_file_index_backfill";
const PREINDEX_GENERATION: &str = "";
const SECTION_BACKFILL_OPERATION: &str = "review_analysis_section_index_backfill";
const SECTION_BACKFILL_USER_VERSION: i32 = 46;
const CORRUPT_SECTION_MANIFEST: &str = "stored review analysis manifest is malformed";
const SETTINGS_OPERATION: &str = "review_analysis_settings";
const TEAMMATES_OPERATION: &str = "review_analysis_configured_teammates";
const EXPANSION_OPERATION: &str = "review_analysis_node_expansion";
const FILE_NODE_KIND: &str = "file";
const SECTION_NODE_KIND: &str = "section";
const SECTION_NODE_SEPARATOR: char = ':';
const STALE_COMPARISON: &str = "review analysis comparison capture is stale";
const UNKNOWN_OWNERSHIP: &str = "review analysis scope does not name an owned pull request";
const MISSING_PUBLICATION_STATE: &str = "review publication state does not exist";
const PUBLICATION_GENERATION_OVERFLOW: &str = "review publication generation overflowed";
const PUBLICATION_EPOCH_OVERFLOW: &str = "review publication lifetime epoch overflowed";
const PROJECTION_GENERATION_OVERFLOW: &str = "review publication projection generation overflowed";
const INVALID_CAPTURE: &str = "review analysis comparison capture is invalid";
const INVALID_PROVENANCE: &str = "review analysis provenance is invalid";
const RETENTION_DAYS: i64 = 90;
const INVALID_RETENTION_DAYS: i64 = 7;
const SECONDS_PER_DAY: i64 = 86_400;
const MAX_INVALID_HEADS_PER_PULL_REQUEST: usize = 3;
const INVALID_HEAD_OVERFLOW_PROBE_ROWS: i64 = 1;
const INVALID_HEAD_PRUNE_BATCH_SIZE: i64 = 128;
const COMPLETION_CHUNK_BATCH_SIZE: i64 = 8;
const TEAMMATE_LIST_OVERFLOW_PROBE_ROWS: i64 = 1;
const MAX_CANDIDATE_METADATA_BYTES: usize = 65_536;
const DECODED_PAGE_MEMORY_MULTIPLIER: usize = 4;
pub(crate) const REVIEW_DECODED_PAGE_CACHE_BUDGET_BYTES: usize = MAX_REVIEW_ANALYSIS_CHUNK_BYTES
    * DECODED_PAGE_MEMORY_MULTIPLIER
    + size_of::<ReviewAnalysisPage>();

type ReviewPageKey = (RecordId, String, i32);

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
    analyses: HashMap<RecordId, (String, HashSet<i32>)>,
    tick: u64,
    bytes: usize,
    #[cfg(feature = "test-fixtures")]
    decodes: usize,
}

impl ReviewPageCache {
    pub(crate) fn clear(&mut self) {
        self.pages.clear();
        self.recency.clear();
        self.analyses.clear();
        self.bytes = 0;
    }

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
        ordinal: i32,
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
        ordinal: i32,
        file_id: &str,
        chunk: DbReviewAnalysisChunk,
    ) -> Result<ReviewFile> {
        #[cfg(feature = "test-fixtures")]
        {
            self.decodes += 1;
        }
        let payload_bytes = chunk.payload.len();
        let page = Arc::new(decode_file_page(chunk, generation)?);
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

fn decode_file_page(row: DbReviewAnalysisChunk, generation: &str) -> Result<ReviewAnalysisPage> {
    #[cfg(feature = "test-fixtures")]
    REVIEW_ANALYSIS_PAGE_DECODE_COUNT.with(|count| count.set(count.get() + 1));
    let bytes = usize::try_from(row.payload_bytes)
        .map_err(|_| invalid("review analysis stack page byte count is invalid"))?;
    if bytes != row.payload.len() || bytes > MAX_REVIEW_ANALYSIS_CHUNK_BYTES {
        return Err(invalid("review analysis stack page byte count is invalid"));
    }
    let page: ReviewAnalysisPage = serde_json::from_slice(&row.payload)
        .map_err(|error| invalid(format!("review analysis stack page is invalid: {error}")))?;
    if page.generation != generation
        || page.ordinal
            != u32::try_from(row.ordinal)
                .map_err(|_| invalid("review analysis stack page ordinal is invalid"))?
        || page.stack.id != row.stack_id
        || page.file_tree.stack_id != row.stack_id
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

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = pull_request_review_publication_state)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct DbPublicationState {
    pull_request_id: RecordId,
    lifetime_epoch: i64,
    publication_generation: i64,
    projection_generation: i64,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = pull_request_review_publication_state)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct DbNewPublicationState<'a> {
    pull_request_id: &'a RecordId,
    lifetime_epoch: i64,
    publication_generation: i64,
    projection_generation: i64,
}

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = pull_request_review_comparison)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct DbComparison {
    pull_request_id: RecordId,
    provider_account_id: RecordId,
    provider_repository_id: RecordId,
    target_provider_repository_id: RecordId,
    target_ref: String,
    target_tip_oid: CommitOid,
    head_oid: CommitOid,
    effective_base_oid: CommitOid,
    reconciliation_digest: String,
    candidate_metadata: String,
    captured_at: i64,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = pull_request_review_comparison)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct DbNewComparison<'a> {
    pull_request_id: &'a RecordId,
    provider_account_id: &'a RecordId,
    provider_repository_id: &'a RecordId,
    target_provider_repository_id: &'a RecordId,
    target_ref: &'a str,
    target_tip_oid: &'a CommitOid,
    head_oid: &'a CommitOid,
    effective_base_oid: &'a CommitOid,
    reconciliation_digest: &'a str,
    candidate_metadata: &'a str,
    captured_at: i64,
}

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = review_analysis)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct DbReviewAnalysis {
    id: RecordId,
    provider_account_id: RecordId,
    provider_repository_id: RecordId,
    pull_request_id: RecordId,
    effective_base_oid: CommitOid,
    head_oid: CommitOid,
    schema_version: String,
    generation: String,
    is_valid: bool,
    payload: Vec<u8>,
    payload_bytes: i32,
    reconciliation_digest: String,
    candidate_metadata: String,
    saved_at: i64,
    invalidated_at: Option<i64>,
    order_rule_digest: String,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = review_analysis)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct DbPreindexReviewAnalysis {
    id: String,
    provider_account_id: String,
    provider_repository_id: String,
    pull_request_id: String,
    effective_base_oid: String,
    head_oid: String,
    schema_version: String,
    generation: String,
    is_valid: bool,
    payload: Vec<u8>,
    payload_bytes: i32,
    reconciliation_digest: String,
    candidate_metadata: String,
    saved_at: i64,
    invalidated_at: Option<i64>,
    order_rule_digest: String,
}

impl DbPreindexReviewAnalysis {
    fn parse(self) -> Result<DbReviewAnalysis> {
        Ok(DbReviewAnalysis {
            id: RecordId::parse(&self.id)?,
            provider_account_id: RecordId::parse(&self.provider_account_id)?,
            provider_repository_id: RecordId::parse(&self.provider_repository_id)?,
            pull_request_id: RecordId::parse(&self.pull_request_id)?,
            effective_base_oid: CommitOid::parse(&self.effective_base_oid)?,
            head_oid: CommitOid::parse(&self.head_oid)?,
            schema_version: self.schema_version,
            generation: self.generation,
            is_valid: self.is_valid,
            payload: self.payload,
            payload_bytes: self.payload_bytes,
            reconciliation_digest: self.reconciliation_digest,
            candidate_metadata: self.candidate_metadata,
            saved_at: self.saved_at,
            invalidated_at: self.invalidated_at,
            order_rule_digest: self.order_rule_digest,
        })
    }
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = review_analysis)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct DbReviewAnalysisFileHeader {
    id: RecordId,
    provider_account_id: RecordId,
    provider_repository_id: RecordId,
    pull_request_id: RecordId,
    effective_base_oid: CommitOid,
    head_oid: CommitOid,
    schema_version: String,
    generation: String,
    is_valid: bool,
    payload_bytes: i32,
    reconciliation_digest: String,
    candidate_metadata: String,
    saved_at: i64,
    invalidated_at: Option<i64>,
    order_rule_digest: String,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = review_analysis)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct DbNewReviewAnalysis<'a> {
    id: &'a RecordId,
    provider_account_id: &'a RecordId,
    provider_repository_id: &'a RecordId,
    pull_request_id: &'a RecordId,
    effective_base_oid: &'a CommitOid,
    head_oid: &'a CommitOid,
    schema_version: &'a str,
    generation: &'a str,
    is_valid: bool,
    payload: &'a [u8],
    payload_bytes: i32,
    reconciliation_digest: &'a str,
    candidate_metadata: &'a str,
    saved_at: i64,
    invalidated_at: Option<i64>,
    order_rule_digest: &'a str,
}

#[derive(Debug, Queryable, Selectable)]
#[diesel(table_name = review_analysis_chunk)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct DbReviewAnalysisChunk {
    review_analysis_id: RecordId,
    ordinal: i32,
    stack_id: String,
    payload: Vec<u8>,
    payload_bytes: i32,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = review_analysis_chunk)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct DbNewReviewAnalysisChunk<'a> {
    review_analysis_id: &'a RecordId,
    ordinal: i32,
    stack_id: &'a str,
    payload: &'a [u8],
    payload_bytes: i32,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = review_analysis_file_index)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct DbNewReviewAnalysisFileIndex<'a> {
    review_analysis_id: &'a RecordId,
    file_id: &'a str,
    ordinal: i32,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = review_analysis_sections)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct DbNewReviewAnalysisSection<'a> {
    review_analysis_id: &'a RecordId,
    section_node_id: String,
    file_id: &'a str,
    ordinal: i32,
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

fn publication_state(
    connection: &mut SqliteConnection,
    pull_request_id: &RecordId,
) -> Result<DbPublicationState> {
    pull_request_review_publication_state::table
        .find(pull_request_id)
        .select(DbPublicationState::as_select())
        .first(connection)
        .optional()
        .map_err(|error| {
            map_backend_error(SAVE_OPERATION, PULL_REQUEST_REVIEW_PUBLICATION_STATE_TABLE, error)
        })?
        .ok_or_else(|| invalid(MISSING_PUBLICATION_STATE))
}

pub(crate) fn register_review_publication_for_pull_request(
    connection: &mut SqliteConnection,
    pull_request_id: &RecordId,
    inserted: bool,
) -> Result<()> {
    if !inserted {
        return Ok(());
    }
    let current: Option<DbPublicationState> = pull_request_review_publication_state::table
        .find(pull_request_id)
        .select(DbPublicationState::as_select())
        .first(connection)
        .optional()
        .map_err(|error| {
            map_backend_error(REPLACE_OPERATION, PULL_REQUEST_REVIEW_PUBLICATION_STATE_TABLE, error)
        })?;
    match current {
        Some(current) => {
            let lifetime_epoch = current
                .lifetime_epoch
                .checked_add(1)
                .ok_or_else(|| invalid(PUBLICATION_EPOCH_OVERFLOW))?;
            let publication_generation = current
                .publication_generation
                .checked_add(1)
                .ok_or_else(|| invalid(PUBLICATION_GENERATION_OVERFLOW))?;
            diesel::update(pull_request_review_publication_state::table.find(pull_request_id))
                .set((
                    pull_request_review_publication_state::lifetime_epoch.eq(lifetime_epoch),
                    pull_request_review_publication_state::publication_generation
                        .eq(publication_generation),
                ))
                .execute(connection)
                .map_err(|error| {
                    map_backend_error(
                        REPLACE_OPERATION,
                        PULL_REQUEST_REVIEW_PUBLICATION_STATE_TABLE,
                        error,
                    )
                })?;
        }
        None => {
            diesel::insert_into(pull_request_review_publication_state::table)
                .values(DbNewPublicationState {
                    pull_request_id,
                    lifetime_epoch: 1,
                    publication_generation: 1,
                    projection_generation: 0,
                })
                .execute(connection)
                .map_err(|error| {
                    map_backend_error(
                        REPLACE_OPERATION,
                        PULL_REQUEST_REVIEW_PUBLICATION_STATE_TABLE,
                        error,
                    )
                })?;
        }
    }
    Ok(())
}

fn advance_publication_generation(
    connection: &mut SqliteConnection,
    state: &DbPublicationState,
    expected_projection_generation: i64,
) -> Result<()> {
    let next = state
        .publication_generation
        .checked_add(1)
        .ok_or_else(|| invalid(PUBLICATION_GENERATION_OVERFLOW))?;
    let updated = diesel::update(
        pull_request_review_publication_state::table
            .find(&state.pull_request_id)
            .filter(pull_request_review_publication_state::lifetime_epoch.eq(state.lifetime_epoch))
            .filter(
                pull_request_review_publication_state::publication_generation
                    .eq(state.publication_generation),
            ),
    )
    .filter(
        pull_request_review_publication_state::projection_generation
            .eq(expected_projection_generation),
    )
    .set(pull_request_review_publication_state::publication_generation.eq(next))
    .execute(connection)
    .map_err(|error| {
        map_backend_error(REPLACE_OPERATION, PULL_REQUEST_REVIEW_PUBLICATION_STATE_TABLE, error)
    })?;
    if updated != 1 {
        return Err(invalid(STALE_COMPARISON));
    }
    Ok(())
}

fn next_projection_generation(state: &DbPublicationState) -> Result<i64> {
    state
        .projection_generation
        .checked_add(1)
        .ok_or_else(|| invalid(PROJECTION_GENERATION_OVERFLOW))
}

pub(crate) fn snapshot_review_publication(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    selector: &ReviewPublicationSelector,
) -> Result<ReviewPublicationBaseline> {
    let owned = resolve_publication_selector(snapshot, selector)?;
    let state = publication_state(connection, &owned.pull_request_id)?;
    Ok(ReviewPublicationBaseline {
        selector: selector.clone(),
        head_oid: owned.head_oid,
        registered_base_oid: owned.registered_base_oid,
        lifetime_epoch: state.lifetime_epoch,
        publication_generation: state.publication_generation,
        projection_generation: state.projection_generation,
    })
}

fn baseline_matches(
    baseline: &ReviewPublicationBaseline,
    owned: &OwnedScope,
    state: &DbPublicationState,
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

fn verify_capture(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    owned: &OwnedScope,
    capture: &ReviewComparisonCapture,
) -> Result<DbComparison> {
    let (target_repository_id, target_tip_oid, head_oid, effective_base_oid) =
        validate_capture_ownership(snapshot, owned, capture)?;
    let current = pull_request_review_comparison::table
        .find(&owned.pull_request_id)
        .select(DbComparison::as_select())
        .first(connection)
        .optional()
        .map_err(|error| {
            map_backend_error(SAVE_OPERATION, PULL_REQUEST_REVIEW_COMPARISON_TABLE, error)
        })?
        .ok_or_else(|| invalid(STALE_COMPARISON))?;
    let matches = current.pull_request_id == owned.pull_request_id
        && current.captured_at >= 0
        && current.provider_account_id == owned.account_id
        && current.provider_repository_id == owned.repository_id
        && current.target_provider_repository_id == target_repository_id
        && current.target_ref == capture.target_ref
        && current.target_tip_oid == target_tip_oid
        && current.head_oid == head_oid
        && current.effective_base_oid == effective_base_oid
        && current.reconciliation_digest == capture.reconciliation_digest
        && current.candidate_metadata == capture.candidate_metadata;
    if !matches {
        return Err(invalid(STALE_COMPARISON));
    }
    Ok(current)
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

fn comparison_matches(
    existing: &DbComparison,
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

fn invalidate_for_pull_request(
    connection: &mut SqliteConnection,
    pull_request_id: &RecordId,
    invalidated_at: i64,
) -> Result<()> {
    diesel::update(
        review_analysis::table
            .filter(review_analysis::pull_request_id.eq(pull_request_id))
            .filter(review_analysis::is_valid.eq(true)),
    )
    .set((
        review_analysis::is_valid.eq(false),
        review_analysis::invalidated_at.eq(Some(invalidated_at)),
    ))
    .execute(connection)
    .map_err(|error| map_backend_error(REPLACE_OPERATION, REVIEW_ANALYSIS_TABLE, error))?;
    Ok(())
}

pub(crate) fn invalidate_review_comparison_for_head_change(
    connection: &mut SqliteConnection,
    pull_request_id: &RecordId,
    head_changed: bool,
    observed_at: i64,
) -> Result<()> {
    if !head_changed {
        return Ok(());
    }
    let state = publication_state(connection, pull_request_id)?;
    invalidate_for_pull_request(connection, pull_request_id, observed_at)?;
    prune(connection, pull_request_id, observed_at)?;
    advance_publication_generation(connection, &state, state.projection_generation)
}

fn prune(connection: &mut SqliteConnection, pull_request_id: &RecordId, now: i64) -> Result<()> {
    let valid_cutoff = now
        .checked_sub(RETENTION_DAYS.saturating_mul(SECONDS_PER_DAY))
        .ok_or_else(|| invalid("review analysis retention timestamp underflowed"))?;
    let invalid_cutoff = now
        .checked_sub(INVALID_RETENTION_DAYS.saturating_mul(SECONDS_PER_DAY))
        .ok_or_else(|| invalid("review analysis retention timestamp underflowed"))?;
    diesel::delete(
        review_analysis::table.filter(review_analysis::pull_request_id.eq(pull_request_id)).filter(
            review_analysis::is_valid.eq(true).and(review_analysis::saved_at.lt(valid_cutoff)).or(
                review_analysis::is_valid.eq(false).and(
                    review_analysis::invalidated_at
                        .is_not_null()
                        .and(review_analysis::invalidated_at.lt(invalid_cutoff)),
                ),
            ),
        ),
    )
    .execute(connection)
    .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_TABLE, error))?;

    let newest_invalid_ids: Vec<RecordId> = review_analysis::table
        .filter(review_analysis::pull_request_id.eq(pull_request_id))
        .filter(review_analysis::is_valid.eq(false))
        .order((review_analysis::invalidated_at.desc(), review_analysis::id.desc()))
        .select(review_analysis::id)
        .limit(MAX_INVALID_HEADS_PER_PULL_REQUEST as i64 + INVALID_HEAD_OVERFLOW_PROBE_ROWS)
        .load(connection)
        .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_TABLE, error))?;
    if newest_invalid_ids.len() <= MAX_INVALID_HEADS_PER_PULL_REQUEST {
        return Ok(());
    }
    loop {
        let invalid_ids: Vec<RecordId> = review_analysis::table
            .filter(review_analysis::pull_request_id.eq(pull_request_id))
            .filter(review_analysis::is_valid.eq(false))
            .order((review_analysis::invalidated_at.desc(), review_analysis::id.desc()))
            .select(review_analysis::id)
            .limit(INVALID_HEAD_PRUNE_BATCH_SIZE)
            .offset(MAX_INVALID_HEADS_PER_PULL_REQUEST as i64)
            .load(connection)
            .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_TABLE, error))?;
        if invalid_ids.is_empty() {
            break;
        }
        diesel::delete(review_analysis::table.filter(review_analysis::id.eq_any(invalid_ids)))
            .execute(connection)
            .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_TABLE, error))?;
    }
    Ok(())
}

pub(crate) fn replace_current_review_comparison(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
    capture: &ReviewComparisonCapture,
) -> Result<()> {
    let owned = resolve_scope(snapshot, scope)?;
    let (target_repository_id, target_tip_oid, head_oid, effective_base_oid) =
        capture_values(capture)?;
    if head_oid != owned.head_oid || effective_base_oid != owned.base_oid {
        return Err(invalid(STALE_COMPARISON));
    }
    let target_repository = repository_store::find(snapshot, &target_repository_id)?
        .ok_or_else(|| invalid(UNKNOWN_OWNERSHIP))?;
    if target_repository.provider_account_id != owned.account_id {
        return Err(invalid(UNKNOWN_OWNERSHIP));
    }
    let existing = pull_request_review_comparison::table
        .find(&owned.pull_request_id)
        .select(DbComparison::as_select())
        .first(connection)
        .optional()
        .map_err(|error| {
            map_backend_error(REPLACE_OPERATION, PULL_REQUEST_REVIEW_COMPARISON_TABLE, error)
        })?;
    if existing.as_ref().map(|row| comparison_matches(row, &owned, capture)).transpose()?
        != Some(true)
    {
        invalidate_for_pull_request(connection, &owned.pull_request_id, capture.captured_at)?;
    }
    let new_row = DbNewComparison {
        pull_request_id: &owned.pull_request_id,
        provider_account_id: &owned.account_id,
        provider_repository_id: &owned.repository_id,
        target_provider_repository_id: &target_repository_id,
        target_ref: &capture.target_ref,
        target_tip_oid: &target_tip_oid,
        head_oid: &head_oid,
        effective_base_oid: &effective_base_oid,
        reconciliation_digest: &capture.reconciliation_digest,
        candidate_metadata: &capture.candidate_metadata,
        captured_at: capture.captured_at,
    };
    diesel::insert_into(pull_request_review_comparison::table)
        .values(&new_row)
        .on_conflict(pull_request_review_comparison::pull_request_id)
        .do_update()
        .set((
            pull_request_review_comparison::provider_account_id.eq(&owned.account_id),
            pull_request_review_comparison::provider_repository_id.eq(&owned.repository_id),
            pull_request_review_comparison::target_provider_repository_id.eq(&target_repository_id),
            pull_request_review_comparison::target_ref.eq(&capture.target_ref),
            pull_request_review_comparison::target_tip_oid.eq(&target_tip_oid),
            pull_request_review_comparison::head_oid.eq(&head_oid),
            pull_request_review_comparison::effective_base_oid.eq(&effective_base_oid),
            pull_request_review_comparison::reconciliation_digest
                .eq(&capture.reconciliation_digest),
            pull_request_review_comparison::candidate_metadata.eq(&capture.candidate_metadata),
            pull_request_review_comparison::captured_at.eq(capture.captured_at),
        ))
        .execute(connection)
        .map_err(|error| {
            map_backend_error(REPLACE_OPERATION, PULL_REQUEST_REVIEW_COMPARISON_TABLE, error)
        })?;
    prune(connection, &owned.pull_request_id, capture.captured_at)
}

pub(crate) fn save_review_analysis(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    analysis: &ReviewAnalysis,
    inventory: &ReviewAnalysisInventory,
    capture: &ReviewComparisonCapture,
    saved_at: i64,
) -> Result<()> {
    save_review_analysis_contents(
        connection,
        snapshot,
        ReviewAnalysisSave {
            analysis,
            inventory,
            capture,
            saved_at,
            publish_pages: true,
            staged: false,
        },
    )?;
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

fn save_review_analysis_contents(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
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
    if staged {
        validate_capture_ownership(snapshot, &owned, capture)?;
    } else {
        verify_capture(connection, snapshot, &owned, capture)?;
    }
    let generation = RecordId::generate()?;
    let manifest = if publish_pages {
        analysis.manifest(inventory, generation.as_str())?
    } else {
        partition_manifest(analysis, inventory, generation.as_str())?
    };
    let payload = bounded_chunk_bytes(&manifest, "manifest")?;
    let payload_bytes = i32::try_from(payload.len())
        .map_err(|_| invalid("review analysis JSON byte count is unrepresentable"))?;
    if !staged {
        diesel::update(
            review_analysis::table
                .filter(review_analysis::pull_request_id.eq(&owned.pull_request_id))
                .filter(review_analysis::is_valid.eq(true))
                .filter(
                    review_analysis::effective_base_oid
                        .ne(&owned.base_oid)
                        .or(review_analysis::head_oid.ne(&owned.head_oid)),
                ),
        )
        .set((
            review_analysis::is_valid.eq(false),
            review_analysis::invalidated_at.eq(Some(saved_at)),
        ))
        .execute(connection)
        .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_TABLE, error))?;
    }
    let existing: Option<RecordId> = review_analysis::table
        .filter(review_analysis::provider_account_id.eq(&owned.account_id))
        .filter(review_analysis::provider_repository_id.eq(&owned.repository_id))
        .filter(review_analysis::pull_request_id.eq(&owned.pull_request_id))
        .filter(review_analysis::effective_base_oid.eq(&owned.base_oid))
        .filter(review_analysis::head_oid.eq(&owned.head_oid))
        .filter(review_analysis::is_valid.eq(true))
        .select(review_analysis::id)
        .first(connection)
        .optional()
        .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_TABLE, error))?;
    let existing = if staged { None } else { existing };
    let analysis_id = match existing {
        Some(existing) => {
            diesel::update(review_analysis::table.find(&existing))
                .set((
                    review_analysis::schema_version.eq(REVIEW_ANALYSIS_SCHEMA_VERSION),
                    review_analysis::generation.eq(generation.as_str()),
                    review_analysis::payload.eq(&payload),
                    review_analysis::payload_bytes.eq(payload_bytes),
                    review_analysis::reconciliation_digest.eq(&capture.reconciliation_digest),
                    review_analysis::order_rule_digest.eq(&analysis.order_rule_digest),
                    review_analysis::candidate_metadata.eq(&capture.candidate_metadata),
                    review_analysis::saved_at.eq(saved_at),
                ))
                .execute(connection)
                .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_TABLE, error))?;
            existing
        }
        None => {
            let id = RecordId::generate()?;
            let row = DbNewReviewAnalysis {
                id: &id,
                provider_account_id: &owned.account_id,
                provider_repository_id: &owned.repository_id,
                pull_request_id: &owned.pull_request_id,
                effective_base_oid: &owned.base_oid,
                head_oid: &owned.head_oid,
                schema_version: REVIEW_ANALYSIS_SCHEMA_VERSION,
                generation: generation.as_str(),
                is_valid: !staged,
                payload: &payload,
                payload_bytes,
                reconciliation_digest: &capture.reconciliation_digest,
                candidate_metadata: &capture.candidate_metadata,
                saved_at,
                invalidated_at: staged.then_some(saved_at),
                order_rule_digest: &analysis.order_rule_digest,
            };
            diesel::insert_into(review_analysis::table)
                .values(&row)
                .execute(connection)
                .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_TABLE, error))?;
            id
        }
    };
    diesel::delete(
        review_analysis_chunk::table
            .filter(review_analysis_chunk::review_analysis_id.eq(&analysis_id)),
    )
    .execute(connection)
    .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_CHUNK_TABLE, error))?;
    diesel::delete(
        review_analysis_file_index::table
            .filter(review_analysis_file_index::review_analysis_id.eq(&analysis_id)),
    )
    .execute(connection)
    .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_FILE_INDEX_TABLE, error))?;
    diesel::delete(
        review_analysis_sections::table
            .filter(review_analysis_sections::review_analysis_id.eq(&analysis_id)),
    )
    .execute(connection)
    .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_SECTIONS_TABLE, error))?;
    if publish_pages {
        for page in analysis.pages(generation.as_str()) {
            let page = page?;
            let page_payload = bounded_chunk_bytes(&page, "stack page")?;
            let ordinal = i32::try_from(page.ordinal)
                .map_err(|_| invalid("review analysis page ordinal is unrepresentable"))?;
            let page_bytes = i32::try_from(page_payload.len())
                .map_err(|_| invalid("review analysis stack page byte count is unrepresentable"))?;
            let row = DbNewReviewAnalysisChunk {
                review_analysis_id: &analysis_id,
                ordinal,
                stack_id: &page.stack.id,
                payload: &page_payload,
                payload_bytes: page_bytes,
            };
            diesel::insert_into(review_analysis_chunk::table)
                .values(&row)
                .execute(connection)
                .map_err(|error| {
                    map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_CHUNK_TABLE, error)
                })?;
            for file_id in &page.stack.file_ids {
                let index = DbNewReviewAnalysisFileIndex {
                    review_analysis_id: &analysis_id,
                    file_id,
                    ordinal,
                };
                diesel::insert_into(review_analysis_file_index::table)
                    .values(&index)
                    .execute(connection)
                    .map_err(|error| {
                        map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_FILE_INDEX_TABLE, error)
                    })?;
            }
            insert_page_sections(connection, &analysis_id, &page, ordinal)?;
        }
    }
    if !staged {
        prune(connection, &owned.pull_request_id, saved_at)?;
    }
    Ok(generation.to_string())
}

fn insert_page_sections(
    connection: &mut SqliteConnection,
    analysis_id: &RecordId,
    page: &ReviewAnalysisPage,
    ordinal: i32,
) -> Result<()> {
    for file in &page.files {
        if let Some(tree) = &file.section_tree {
            for section in &tree.sections {
                diesel::insert_into(review_analysis_sections::table)
                    .values(DbNewReviewAnalysisSection {
                        review_analysis_id: analysis_id,
                        section_node_id: section_node_id(&file.id, &section.id),
                        file_id: &file.id,
                        ordinal,
                    })
                    .execute(connection)
                    .map_err(|error| {
                        map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_SECTIONS_TABLE, error)
                    })?;
            }
        }
    }
    Ok(())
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

pub(crate) fn publish_review_analysis(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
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
    let owned = resolve_scope(snapshot, &analysis.scope)?;
    let state = publication_state(connection, &owned.pull_request_id)?;
    if !baseline_matches(baseline, &owned, &state) {
        return Err(invalid(STALE_COMPARISON));
    }
    replace_current_review_comparison(connection, snapshot, &analysis.scope, capture)?;
    save_review_analysis(connection, snapshot, analysis, inventory, capture, saved_at)?;
    advance_publication_generation(connection, &state, next_projection_generation(&state)?)
}

pub(crate) fn begin_review_analysis_publication(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    baseline: &ReviewPublicationBaseline,
    analysis: &ReviewAnalysis,
    inventory: &ReviewAnalysisInventory,
    capture: &ReviewComparisonCapture,
    saved_at: i64,
) -> Result<ReviewAnalysisManifest> {
    if saved_at < 0 || inventory.scope != analysis.scope {
        return Err(invalid("review analysis publication input is invalid"));
    }
    let owned = resolve_scope(snapshot, &analysis.scope)?;
    let state = publication_state(connection, &owned.pull_request_id)?;
    if !baseline_matches(baseline, &owned, &state) {
        return Err(invalid(STALE_COMPARISON));
    }
    let generation = save_review_analysis_contents(
        connection,
        snapshot,
        ReviewAnalysisSave {
            analysis,
            inventory,
            capture,
            saved_at,
            publish_pages: false,
            staged: true,
        },
    )?;
    advance_publication_generation(connection, &state, state.projection_generation)?;
    let row =
        fetch_review_analysis_generation_row(connection, snapshot, &analysis.scope, &generation)?
            .ok_or_else(|| invalid("review analysis publication manifest is missing"))?;
    decode_manifest(&row, &analysis.scope)
}

pub(crate) fn publish_review_analysis_stack(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
    page: &ReviewAnalysisPage,
) -> Result<ReviewAnalysisManifest> {
    let row = fetch_review_analysis_generation_row(connection, snapshot, scope, &page.generation)?
        .ok_or_else(|| invalid("review analysis publication manifest is missing"))?;
    let mut manifest = decode_manifest(&row, scope)?;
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
    let page_payload = bounded_chunk_bytes(page, "stack page")?;
    let ordinal = i32::try_from(page.ordinal)
        .map_err(|_| invalid("review analysis page ordinal is unrepresentable"))?;
    let page_bytes = i32::try_from(page_payload.len())
        .map_err(|_| invalid("review analysis stack page byte count is unrepresentable"))?;
    diesel::insert_into(review_analysis_chunk::table)
        .values(DbNewReviewAnalysisChunk {
            review_analysis_id: &row.id,
            ordinal,
            stack_id: &page.stack.id,
            payload: &page_payload,
            payload_bytes: page_bytes,
        })
        .execute(connection)
        .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_CHUNK_TABLE, error))?;
    for file_id in &page.stack.file_ids {
        diesel::insert_into(review_analysis_file_index::table)
            .values(DbNewReviewAnalysisFileIndex { review_analysis_id: &row.id, file_id, ordinal })
            .execute(connection)
            .map_err(|error| {
                map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_FILE_INDEX_TABLE, error)
            })?;
    }
    insert_page_sections(connection, &row.id, page, ordinal)?;
    manifest.pending_stack_ids.remove(0);
    let payload = bounded_chunk_bytes(&manifest, "manifest")?;
    let payload_bytes = i32::try_from(payload.len())
        .map_err(|_| invalid("review analysis JSON byte count is unrepresentable"))?;
    diesel::update(review_analysis::table.find(&row.id))
        .set((
            review_analysis::payload.eq(payload),
            review_analysis::payload_bytes.eq(payload_bytes),
        ))
        .execute(connection)
        .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_TABLE, error))?;
    Ok(manifest)
}

pub(crate) fn complete_review_analysis_publication(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
    generation: &str,
    capture: &ReviewComparisonCapture,
) -> Result<()> {
    let row = fetch_review_analysis_generation_row(connection, snapshot, scope, generation)?
        .ok_or_else(|| invalid("review analysis publication manifest is missing"))?;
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
    let chunk_count: i64 = review_analysis_chunk::table
        .filter(review_analysis_chunk::review_analysis_id.eq(&row.id))
        .count()
        .get_result(connection)
        .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_CHUNK_TABLE, error))?;
    let expected_chunk_count = i32::try_from(manifest.stack_ids.len())
        .map_err(|_| invalid("review analysis page ordinal is unrepresentable"))?;
    if chunk_count != i64::from(expected_chunk_count) {
        return Err(invalid("review analysis stack page is missing"));
    }
    let mut next_ordinal = 0;
    while next_ordinal < expected_chunk_count {
        let chunks = review_analysis_chunk::table
            .filter(review_analysis_chunk::review_analysis_id.eq(&row.id))
            .filter(review_analysis_chunk::ordinal.ge(next_ordinal))
            .order(review_analysis_chunk::ordinal.asc())
            .limit(COMPLETION_CHUNK_BATCH_SIZE)
            .select(DbReviewAnalysisChunk::as_select())
            .load::<DbReviewAnalysisChunk>(connection)
            .map_err(|error| {
                map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_CHUNK_TABLE, error)
            })?;
        if chunks.is_empty() {
            return Err(invalid("review analysis stack page is missing"));
        }
        for chunk in chunks {
            if chunk.ordinal != next_ordinal {
                return Err(invalid("review analysis stack page is missing"));
            }
            validator.accept(&decode_page(chunk, &manifest)?)?;
            next_ordinal += 1;
        }
    }
    validator.finish()?;
    let indexed_files: i64 = review_analysis_file_index::table
        .filter(review_analysis_file_index::review_analysis_id.eq(&row.id))
        .count()
        .get_result(connection)
        .map_err(|error| {
            map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_FILE_INDEX_TABLE, error)
        })?;
    if indexed_files
        != i64::try_from(manifest.file_ids.len())
            .map_err(|_| invalid("review analysis file count is unrepresentable"))?
    {
        return Err(invalid("review analysis file index is incomplete"));
    }
    replace_current_review_comparison(connection, snapshot, scope, capture)?;
    diesel::update(
        review_analysis::table
            .filter(review_analysis::pull_request_id.eq(&row.pull_request_id))
            .filter(review_analysis::is_valid.eq(true)),
    )
    .set((
        review_analysis::is_valid.eq(false),
        review_analysis::invalidated_at.eq(Some(row.saved_at)),
    ))
    .execute(connection)
    .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_TABLE, error))?;
    manifest.complete = true;
    let payload = bounded_chunk_bytes(&manifest, "manifest")?;
    let payload_bytes = i32::try_from(payload.len())
        .map_err(|_| invalid("review analysis JSON byte count is unrepresentable"))?;
    diesel::update(review_analysis::table.find(&row.id))
        .set((
            review_analysis::is_valid.eq(true),
            review_analysis::invalidated_at.eq(None::<i64>),
            review_analysis::payload.eq(payload),
            review_analysis::payload_bytes.eq(payload_bytes),
        ))
        .execute(connection)
        .map_err(|error| map_backend_error(SAVE_OPERATION, REVIEW_ANALYSIS_TABLE, error))?;
    prune(connection, &row.pull_request_id, row.saved_at)?;
    Ok(())
}

fn fetch_review_analysis_generation_row(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
    generation: &str,
) -> Result<Option<DbReviewAnalysis>> {
    let owned = resolve_scope(snapshot, scope)?;
    review_analysis::table
        .filter(review_analysis::provider_account_id.eq(&owned.account_id))
        .filter(review_analysis::provider_repository_id.eq(&owned.repository_id))
        .filter(review_analysis::pull_request_id.eq(&owned.pull_request_id))
        .filter(review_analysis::effective_base_oid.eq(&owned.base_oid))
        .filter(review_analysis::head_oid.eq(&owned.head_oid))
        .filter(review_analysis::generation.eq(generation))
        .select(DbReviewAnalysis::as_select())
        .first(connection)
        .optional()
        .map_err(|error| map_backend_error(GET_OPERATION, REVIEW_ANALYSIS_TABLE, error))
}

fn fetch_review_analysis_row(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
) -> Result<Option<DbReviewAnalysis>> {
    let owned = resolve_scope(snapshot, scope)?;
    let comparison: Option<DbComparison> = pull_request_review_comparison::table
        .find(&owned.pull_request_id)
        .select(DbComparison::as_select())
        .first(connection)
        .optional()
        .map_err(|error| {
            map_backend_error(GET_OPERATION, PULL_REQUEST_REVIEW_COMPARISON_TABLE, error)
        })?;
    let Some(comparison) = comparison else { return Ok(None) };
    if comparison.pull_request_id != owned.pull_request_id
        || comparison.captured_at < 0
        || comparison.provider_account_id != owned.account_id
        || comparison.provider_repository_id != owned.repository_id
        || comparison.head_oid != owned.head_oid
        || comparison.effective_base_oid != owned.base_oid
    {
        return Ok(None);
    }
    let row: Option<DbReviewAnalysis> = review_analysis::table
        .filter(review_analysis::provider_account_id.eq(&owned.account_id))
        .filter(review_analysis::provider_repository_id.eq(&owned.repository_id))
        .filter(review_analysis::pull_request_id.eq(&owned.pull_request_id))
        .filter(review_analysis::effective_base_oid.eq(&owned.base_oid))
        .filter(review_analysis::head_oid.eq(&owned.head_oid))
        .filter(review_analysis::is_valid.eq(true))
        .select(DbReviewAnalysis::as_select())
        .first(connection)
        .optional()
        .map_err(|error| map_backend_error(GET_OPERATION, REVIEW_ANALYSIS_TABLE, error))?;
    let Some(row) = row else { return Ok(None) };
    let payload_bytes = usize::try_from(row.payload_bytes)
        .map_err(|_| invalid("review analysis payload byte count is invalid"))?;
    if payload_bytes != row.payload.len() || payload_bytes > MAX_REVIEW_ANALYSIS_JSON_BYTES {
        return Err(invalid("review analysis payload byte count is invalid"));
    }
    if row.id.as_str().is_empty()
        || row.saved_at < 0
        || row.schema_version != REVIEW_ANALYSIS_SCHEMA_VERSION
        || row.invalidated_at.is_some()
        || !row.is_valid
        || row.provider_account_id != owned.account_id
        || row.provider_repository_id != owned.repository_id
        || row.pull_request_id != owned.pull_request_id
        || row.effective_base_oid != owned.base_oid
        || row.head_oid != owned.head_oid
        || row.reconciliation_digest != comparison.reconciliation_digest
        || row.candidate_metadata != comparison.candidate_metadata
    {
        return Err(invalid(INVALID_PROVENANCE));
    }
    Ok(Some(row))
}

fn fetch_review_analysis_file_header(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
) -> Result<Option<DbReviewAnalysisFileHeader>> {
    let owned = resolve_scope(snapshot, scope)?;
    let comparison: Option<DbComparison> = pull_request_review_comparison::table
        .find(&owned.pull_request_id)
        .select(DbComparison::as_select())
        .first(connection)
        .optional()
        .map_err(|error| {
            map_backend_error(GET_OPERATION, PULL_REQUEST_REVIEW_COMPARISON_TABLE, error)
        })?;
    let Some(comparison) = comparison else { return Ok(None) };
    if comparison.pull_request_id != owned.pull_request_id
        || comparison.captured_at < 0
        || comparison.provider_account_id != owned.account_id
        || comparison.provider_repository_id != owned.repository_id
        || comparison.head_oid != owned.head_oid
        || comparison.effective_base_oid != owned.base_oid
    {
        return Ok(None);
    }
    let row: Option<(DbReviewAnalysisFileHeader, i64)> = review_analysis::table
        .filter(review_analysis::provider_account_id.eq(&owned.account_id))
        .filter(review_analysis::provider_repository_id.eq(&owned.repository_id))
        .filter(review_analysis::pull_request_id.eq(&owned.pull_request_id))
        .filter(review_analysis::effective_base_oid.eq(&owned.base_oid))
        .filter(review_analysis::head_oid.eq(&owned.head_oid))
        .filter(review_analysis::is_valid.eq(true))
        .select((DbReviewAnalysisFileHeader::as_select(), length(review_analysis::payload)))
        .first(connection)
        .optional()
        .map_err(|error| map_backend_error(GET_OPERATION, REVIEW_ANALYSIS_TABLE, error))?;
    let Some((row, payload_length)) = row else { return Ok(None) };
    let payload_bytes = usize::try_from(row.payload_bytes)
        .map_err(|_| invalid("review analysis payload byte count is invalid"))?;
    if i64::from(row.payload_bytes) != payload_length
        || payload_bytes > MAX_REVIEW_ANALYSIS_JSON_BYTES
    {
        return Err(invalid("review analysis payload byte count is invalid"));
    }
    if row.id.as_str().is_empty()
        || row.saved_at < 0
        || row.schema_version != REVIEW_ANALYSIS_SCHEMA_VERSION
        || row.invalidated_at.is_some()
        || !row.is_valid
        || row.provider_account_id != owned.account_id
        || row.provider_repository_id != owned.repository_id
        || row.pull_request_id != owned.pull_request_id
        || row.effective_base_oid != owned.base_oid
        || row.head_oid != owned.head_oid
        || row.reconciliation_digest != comparison.reconciliation_digest
        || row.candidate_metadata != comparison.candidate_metadata
    {
        return Err(invalid(INVALID_PROVENANCE));
    }
    shared_types::validate_id(&row.generation, "review analysis generation")?;
    Ok(Some(row))
}

fn decode_manifest(
    row: &DbReviewAnalysis,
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

fn decode_page(
    row: DbReviewAnalysisChunk,
    manifest: &ReviewAnalysisManifest,
) -> Result<ReviewAnalysisPage> {
    #[cfg(feature = "test-fixtures")]
    REVIEW_ANALYSIS_PAGE_DECODE_COUNT.with(|count| count.set(count.get() + 1));
    let bytes = usize::try_from(row.payload_bytes)
        .map_err(|_| invalid("review analysis stack page byte count is invalid"))?;
    if bytes != row.payload.len() || bytes > MAX_REVIEW_ANALYSIS_CHUNK_BYTES {
        return Err(invalid("review analysis stack page byte count is invalid"));
    }
    let page: ReviewAnalysisPage = serde_json::from_slice(&row.payload)
        .map_err(|error| invalid(format!("review analysis stack page is invalid: {error}")))?;
    let ordinal = usize::try_from(row.ordinal)
        .map_err(|_| invalid("review analysis stack page ordinal is invalid"))?;
    let expected_next = if ordinal + 1 < manifest.stack_ids.len() {
        Some(
            u32::try_from(ordinal + 1)
                .map_err(|_| invalid("review analysis next page ordinal is unrepresentable"))?,
        )
    } else {
        None
    };
    if page.generation != manifest.generation
        || page.ordinal != row.ordinal as u32
        || page.next_ordinal != expected_next
        || manifest.stack_ids.get(ordinal) != Some(&row.stack_id)
        || page.stack.id != row.stack_id
        || page.file_tree.stack_id != row.stack_id
    {
        return Err(invalid("review analysis stack page identity is invalid"));
    }
    Ok(page)
}

fn decode_indexed_page(row: DbReviewAnalysisChunk, generation: &str) -> Result<ReviewAnalysisPage> {
    #[cfg(feature = "test-fixtures")]
    REVIEW_ANALYSIS_PAGE_DECODE_COUNT.with(|count| count.set(count.get() + 1));
    let bytes = usize::try_from(row.payload_bytes)
        .map_err(|_| invalid("review analysis stack page byte count is invalid"))?;
    if bytes != row.payload.len() || bytes > MAX_REVIEW_ANALYSIS_CHUNK_BYTES {
        return Err(invalid("review analysis stack page byte count is invalid"));
    }
    let page: ReviewAnalysisPage = serde_json::from_slice(&row.payload)
        .map_err(|error| invalid(format!("review analysis stack page is invalid: {error}")))?;
    let ordinal = u32::try_from(row.ordinal)
        .map_err(|_| invalid("review analysis stack page ordinal is invalid"))?;
    if page.generation != generation
        || page.ordinal != ordinal
        || page.next_ordinal.is_some_and(|next| ordinal.checked_add(1) != Some(next))
        || page.stack.id != row.stack_id
        || page.file_tree.stack_id != row.stack_id
    {
        return Err(invalid("review analysis stack page identity is invalid"));
    }
    Ok(page)
}

#[derive(diesel::QueryableByName)]
struct SectionBackfillVersion {
    #[diesel(sql_type = diesel::sql_types::Integer)]
    user_version: i32,
}

pub(crate) fn review_analysis_sections_backfill_pending(
    connection: &mut SqliteConnection,
) -> Result<bool> {
    // see NGG-1951
    let version: SectionBackfillVersion = diesel::sql_query("PRAGMA user_version")
        .get_result(connection)
        .map_err(sql_err(SECTION_BACKFILL_OPERATION, REVIEW_ANALYSIS_SECTIONS_TABLE))?;
    Ok(version.user_version < SECTION_BACKFILL_USER_VERSION)
}

pub fn backfill_review_analysis_sections(connection: &mut SqliteConnection) -> Result<()> {
    if !review_analysis_sections_backfill_pending(connection)? {
        return Ok(());
    }
    let mut last_id = String::new();
    loop {
        let pending: Option<String> = review_analysis::table
            .filter(review_analysis::id.gt(&last_id))
            .order(review_analysis::id.asc())
            .select(review_analysis::id)
            .first(connection)
            .optional()
            .map_err(sql_err(SECTION_BACKFILL_OPERATION, REVIEW_ANALYSIS_TABLE))?;
        let Some(pending) = pending else { break };
        last_id = pending.clone();
        transaction(connection, SECTION_BACKFILL_OPERATION, REVIEW_ANALYSIS_TABLE, |connection| {
            backfill_sections_for_analysis(connection, &pending)
        })?;
    }
    // see NGG-1951
    connection
        .batch_execute(&format!("PRAGMA user_version = {SECTION_BACKFILL_USER_VERSION}"))
        .map_err(sql_err(SECTION_BACKFILL_OPERATION, REVIEW_ANALYSIS_SECTIONS_TABLE))
}

fn backfill_sections_for_analysis(connection: &mut SqliteConnection, id: &str) -> Result<()> {
    let row: DbReviewAnalysis = review_analysis::table
        .find(id)
        .select(DbReviewAnalysis::as_select())
        .first(connection)
        .map_err(|error| {
            map_backend_error(SECTION_BACKFILL_OPERATION, REVIEW_ANALYSIS_TABLE, error)
        })?;
    let payload_bytes = match usize::try_from(row.payload_bytes) {
        Ok(payload_bytes) => payload_bytes,
        Err(_) => return delete_corrupt_section_analysis(connection, &row.id),
    };
    if payload_bytes != row.payload.len() || payload_bytes > MAX_REVIEW_ANALYSIS_JSON_BYTES {
        return delete_corrupt_section_analysis(connection, &row.id);
    }
    let manifest: ReviewAnalysisManifest =
        serde_json::from_slice(&row.payload).map_err(|error| {
            sql_failure(
                SECTION_BACKFILL_OPERATION,
                REVIEW_ANALYSIS_TABLE,
                format!("{CORRUPT_SECTION_MANIFEST} for {}: {error}", row.id),
            )
        })?;
    for position in 0..manifest.stack_ids.len() {
        let ordinal = i32::try_from(position)
            .map_err(|_| invalid("review analysis page ordinal is unrepresentable"))?;
        let chunk = review_analysis_chunk::table
            .filter(review_analysis_chunk::review_analysis_id.eq(&row.id))
            .filter(review_analysis_chunk::ordinal.eq(ordinal))
            .select(DbReviewAnalysisChunk::as_select())
            .first(connection)
            .optional()
            .map_err(|error| {
                map_backend_error(SECTION_BACKFILL_OPERATION, REVIEW_ANALYSIS_CHUNK_TABLE, error)
            })?;
        let Some(chunk) = chunk else {
            if manifest.pending_stack_ids.contains(&manifest.stack_ids[position]) {
                continue;
            }
            return delete_corrupt_section_analysis(connection, &row.id);
        };
        let page = match decode_page(chunk, &manifest) {
            Ok(page) => page,
            Err(Error::Validation { .. }) => {
                return delete_corrupt_section_analysis(connection, &row.id);
            }
            Err(error) => return Err(error),
        };
        for file in &page.files {
            if let Some(tree) = &file.section_tree {
                for section in &tree.sections {
                    diesel::insert_into(review_analysis_sections::table)
                        .values(DbNewReviewAnalysisSection {
                            review_analysis_id: &row.id,
                            section_node_id: section_node_id(&file.id, &section.id),
                            file_id: &file.id,
                            ordinal,
                        })
                        .on_conflict_do_nothing()
                        .execute(connection)
                        .map_err(|error| {
                            map_backend_error(
                                SECTION_BACKFILL_OPERATION,
                                REVIEW_ANALYSIS_SECTIONS_TABLE,
                                error,
                            )
                        })?;
                }
            }
        }
    }
    Ok(())
}

fn delete_corrupt_section_analysis(connection: &mut SqliteConnection, id: &RecordId) -> Result<()> {
    diesel::delete(review_analysis::table.find(id)).execute(connection).map_err(|error| {
        map_backend_error(SECTION_BACKFILL_OPERATION, REVIEW_ANALYSIS_TABLE, error)
    })?;
    Ok(())
}

fn next_unindexed_review_analysis(
    connection: &mut SqliteConnection,
    after_id: &str,
) -> Result<Option<String>> {
    review_analysis::table
        .left_join(review_analysis_file_index::table)
        .filter(review_analysis::id.gt(after_id))
        .filter(review_analysis::generation.eq(PREINDEX_GENERATION))
        .filter(review_analysis_file_index::review_analysis_id.nullable().is_null())
        .order(review_analysis::id.asc())
        .select(review_analysis::id)
        .first(connection)
        .optional()
        .map_err(sql_err(BACKFILL_OPERATION, REVIEW_ANALYSIS_TABLE))
}

pub(crate) fn review_analysis_file_index_backfill_pending(
    connection: &mut SqliteConnection,
) -> Result<bool> {
    Ok(next_unindexed_review_analysis(connection, "")?.is_some())
}

pub fn backfill_review_analysis_file_index(connection: &mut SqliteConnection) -> Result<()> {
    let mut last_id = String::new();
    loop {
        let pending = next_unindexed_review_analysis(connection, &last_id)?;
        let Some(pending) = pending else { return Ok(()) };
        last_id = pending.clone();
        match transaction(connection, BACKFILL_OPERATION, REVIEW_ANALYSIS_TABLE, |connection| {
            let row: DbPreindexReviewAnalysis = review_analysis::table
                .find(&pending)
                .select(DbPreindexReviewAnalysis::as_select())
                .first(connection)
                .map_err(|error| {
                    map_backend_error(BACKFILL_OPERATION, REVIEW_ANALYSIS_TABLE, error)
                })?;
            let (analysis_id, generation, order_rule_digest) =
                validate_preindex_analysis(connection, row.parse()?)?;
            diesel::update(review_analysis::table.find(&analysis_id))
                .set((
                    review_analysis::generation.eq(&generation),
                    review_analysis::order_rule_digest.eq(&order_rule_digest),
                ))
                .execute(connection)
                .map_err(|error| {
                    map_backend_error(BACKFILL_OPERATION, REVIEW_ANALYSIS_TABLE, error)
                })?;
            Ok(())
        }) {
            Ok(()) => {}
            Err(Error::Validation { .. }) => {
                transaction(connection, BACKFILL_OPERATION, REVIEW_ANALYSIS_TABLE, |connection| {
                    diesel::delete(review_analysis::table.filter(review_analysis::id.eq(&pending)))
                        .execute(connection)
                        .map_err(|error| {
                            map_backend_error(BACKFILL_OPERATION, REVIEW_ANALYSIS_TABLE, error)
                        })?;
                    Ok(())
                })?;
            }
            Err(error) => return Err(error),
        }
    }
}

fn validate_preindex_analysis(
    connection: &mut SqliteConnection,
    mut row: DbReviewAnalysis,
) -> Result<(RecordId, String, String)> {
    let payload_bytes = usize::try_from(row.payload_bytes)
        .map_err(|_| invalid("review analysis payload byte count is invalid"))?;
    if payload_bytes != row.payload.len() || payload_bytes > MAX_REVIEW_ANALYSIS_JSON_BYTES {
        return Err(invalid("review analysis payload byte count is invalid"));
    }
    let stored_manifest: ReviewAnalysisManifest = serde_json::from_slice(&row.payload)
        .map_err(|error| invalid(format!("review analysis manifest is invalid: {error}")))?;
    row.generation = stored_manifest.generation.clone();
    row.order_rule_digest = stored_manifest.order_rule_digest.clone();
    let provider_kind = provider_account::table
        .find(&row.provider_account_id)
        .select(provider_account::provider_kind)
        .first(connection)
        .optional()
        .map_err(|error| map_backend_error(BACKFILL_OPERATION, PROVIDER_ACCOUNT_TABLE, error))?
        .ok_or_else(|| invalid(INVALID_PROVENANCE))?;
    let scope = ReviewAnalysisScope {
        provider_kind: review_provider_kind(provider_kind),
        provider_account_id: row.provider_account_id.as_str().to_owned(),
        provider_repository_id: row.provider_repository_id.as_str().to_owned(),
        pull_request_id: row.pull_request_id.as_str().to_owned(),
        base_oid: row.effective_base_oid.as_str().to_owned(),
        head_oid: row.head_oid.as_str().to_owned(),
    };
    let manifest = decode_manifest(&row, &scope)?;
    let chunk_count: i64 = review_analysis_chunk::table
        .filter(review_analysis_chunk::review_analysis_id.eq(&row.id))
        .count()
        .get_result(connection)
        .map_err(|error| {
            map_backend_error(BACKFILL_OPERATION, REVIEW_ANALYSIS_CHUNK_TABLE, error)
        })?;
    let expected = i64::try_from(manifest.stack_ids.len())
        .map_err(|_| invalid("review analysis page count is unrepresentable"))?;
    if chunk_count != expected {
        return Err(invalid("review analysis page inventory is incomplete"));
    }
    let mut validator = ReviewAnalysisPageValidator::new(&manifest)?;
    for position in 0..manifest.stack_ids.len() {
        let ordinal = i32::try_from(position)
            .map_err(|_| invalid("review analysis page ordinal is unrepresentable"))?;
        let chunk = review_analysis_chunk::table
            .filter(review_analysis_chunk::review_analysis_id.eq(&row.id))
            .filter(review_analysis_chunk::ordinal.eq(ordinal))
            .select(DbReviewAnalysisChunk::as_select())
            .first(connection)
            .optional()
            .map_err(|error| {
                map_backend_error(BACKFILL_OPERATION, REVIEW_ANALYSIS_CHUNK_TABLE, error)
            })?
            .ok_or_else(|| invalid("review analysis stack page is missing"))?;
        if chunk.review_analysis_id != row.id {
            return Err(invalid("review analysis stack page owner is invalid"));
        }
        let page = decode_page(chunk, &manifest)?;
        validator.accept(&page)?;
        for file_id in &page.stack.file_ids {
            diesel::insert_into(review_analysis_file_index::table)
                .values(DbNewReviewAnalysisFileIndex {
                    review_analysis_id: &row.id,
                    file_id,
                    ordinal,
                })
                .execute(connection)
                .map_err(|error| {
                    map_backend_error(BACKFILL_OPERATION, REVIEW_ANALYSIS_FILE_INDEX_TABLE, error)
                })?;
        }
    }
    validator.finish()?;
    Ok((row.id, row.generation, row.order_rule_digest))
}

pub(crate) fn get_review_analysis_manifest(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
) -> Result<Option<ReviewAnalysisManifest>> {
    fetch_review_analysis_row(connection, snapshot, scope)?
        .map(|row| decode_manifest(&row, scope))
        .transpose()
}

pub(crate) fn get_review_analysis_order_rule_digest(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
) -> Result<Option<String>> {
    Ok(fetch_review_analysis_file_header(connection, snapshot, scope)?
        .map(|row| row.order_rule_digest))
}

pub(crate) fn get_review_analysis_page(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
    ordinal: u32,
) -> Result<Option<ReviewAnalysisPage>> {
    let Some(row) = fetch_review_analysis_file_header(connection, snapshot, scope)? else {
        return Ok(None);
    };
    let ordinal = i32::try_from(ordinal)
        .map_err(|_| invalid("review analysis page ordinal is unrepresentable"))?;
    let chunk = review_analysis_chunk::table
        .filter(review_analysis_chunk::review_analysis_id.eq(&row.id))
        .filter(review_analysis_chunk::ordinal.eq(ordinal))
        .select(DbReviewAnalysisChunk::as_select())
        .first(connection)
        .optional()
        .map_err(|error| map_backend_error(GET_OPERATION, REVIEW_ANALYSIS_CHUNK_TABLE, error))?;
    match chunk {
        Some(chunk) if chunk.review_analysis_id == row.id && chunk.ordinal == ordinal => {
            decode_indexed_page(chunk, &row.generation).map(Some)
        }
        Some(_) => Err(invalid("review analysis stack page identity is invalid")),
        None => {
            let indexed_ordinal: Option<i32> = review_analysis_file_index::table
                .filter(review_analysis_file_index::review_analysis_id.eq(&row.id))
                .filter(review_analysis_file_index::ordinal.eq(ordinal))
                .select(review_analysis_file_index::ordinal)
                .first(connection)
                .optional()
                .map_err(|error| {
                    map_backend_error(GET_OPERATION, REVIEW_ANALYSIS_FILE_INDEX_TABLE, error)
                })?;
            if indexed_ordinal.is_some() {
                Err(invalid("review analysis stack page is missing"))
            } else {
                Ok(None)
            }
        }
    }
}

pub(crate) fn get_review_analysis_file(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
    file_id: &str,
) -> Result<Option<ReviewFile>> {
    get_review_analysis_file_cached(
        connection,
        snapshot,
        scope,
        file_id,
        &mut ReviewPageCache::default(),
    )
}

pub(crate) fn get_review_analysis_file_cached(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
    file_id: &str,
    cache: &mut ReviewPageCache,
) -> Result<Option<ReviewFile>> {
    let Some(row) = fetch_review_analysis_file_header(connection, snapshot, scope)? else {
        return Ok(None);
    };
    get_review_analysis_file_from_header(connection, &row, file_id, cache)
}

pub(crate) fn has_review_analysis(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
) -> Result<bool> {
    fetch_review_analysis_file_header(connection, snapshot, scope).map(|row| row.is_some())
}

fn review_file_ordinal(
    connection: &mut SqliteConnection,
    analysis_id: &RecordId,
    file_id: &str,
) -> Result<Option<i32>> {
    review_analysis_file_index::table
        .filter(review_analysis_file_index::review_analysis_id.eq(analysis_id))
        .filter(review_analysis_file_index::file_id.eq(file_id))
        .select(review_analysis_file_index::ordinal)
        .first(connection)
        .optional()
        .map_err(|error| map_backend_error(GET_OPERATION, REVIEW_ANALYSIS_FILE_INDEX_TABLE, error))
}

fn get_review_analysis_file_from_header(
    connection: &mut SqliteConnection,
    row: &DbReviewAnalysisFileHeader,
    file_id: &str,
    cache: &mut ReviewPageCache,
) -> Result<Option<ReviewFile>> {
    let ordinal = review_file_ordinal(connection, &row.id, file_id)?;
    let Some(ordinal) = ordinal else { return Ok(None) };
    if let Some(file) = cache.cached_file(&row.id, &row.generation, ordinal, file_id)? {
        return Ok(Some(file));
    }
    let chunk = review_analysis_chunk::table
        .filter(review_analysis_chunk::review_analysis_id.eq(&row.id))
        .filter(review_analysis_chunk::ordinal.eq(ordinal))
        .select(DbReviewAnalysisChunk::as_select())
        .first(connection)
        .optional()
        .map_err(|error| map_backend_error(GET_OPERATION, REVIEW_ANALYSIS_CHUNK_TABLE, error))?
        .ok_or_else(|| invalid("review analysis file page is missing"))?;
    if chunk.review_analysis_id != row.id || chunk.ordinal != ordinal {
        return Err(invalid("review analysis file page identity is invalid"));
    }
    cache.file(&row.id, &row.generation, ordinal, file_id, chunk).map(Some)
}

pub(crate) fn current_review_analysis_scope(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    selector: &ReviewPublicationSelector,
) -> Result<Option<ReviewAnalysisScope>> {
    let owned = resolve_publication_selector(snapshot, selector)?;
    let comparison: Option<DbComparison> = pull_request_review_comparison::table
        .find(&owned.pull_request_id)
        .select(DbComparison::as_select())
        .first(connection)
        .optional()
        .map_err(|error| {
            map_backend_error(GET_OPERATION, PULL_REQUEST_REVIEW_COMPARISON_TABLE, error)
        })?;
    let Some(comparison) = comparison else { return Ok(None) };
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
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
    ordinal: u32,
) -> Result<Option<Vec<ReviewNodeId>>> {
    let Some(analysis) = fetch_review_analysis_file_header(connection, snapshot, scope)? else {
        return Ok(None);
    };
    let ordinal = i32::try_from(ordinal)
        .map_err(|_| invalid("review analysis page ordinal is unrepresentable"))?;
    let rows: Vec<(String, String, Option<String>)> = review_analysis_node_expansion::table
        .filter(review_analysis_node_expansion::review_analysis_id.eq(&analysis.id))
        .filter(
            review_analysis_node_expansion::node_kind.eq_any([FILE_NODE_KIND, SECTION_NODE_KIND]),
        )
        .filter(
            review_analysis_node_expansion::file_id.eq_any(
                review_analysis_file_index::table
                    .filter(review_analysis_file_index::review_analysis_id.eq(&analysis.id))
                    .filter(review_analysis_file_index::ordinal.eq(ordinal))
                    .select(review_analysis_file_index::file_id),
            ),
        )
        .select((
            review_analysis_node_expansion::node_kind,
            review_analysis_node_expansion::file_id,
            review_analysis_node_expansion::section_id,
        ))
        .order((
            review_analysis_node_expansion::node_kind.asc(),
            review_analysis_node_expansion::file_id.asc(),
            review_analysis_node_expansion::section_id.asc(),
        ))
        .load(connection)
        .map_err(|error| {
            map_backend_error(EXPANSION_OPERATION, REVIEW_ANALYSIS_NODE_EXPANSION_TABLE, error)
        })?;
    rows.into_iter()
        .map(|(kind, file_id, section_id)| match (kind.as_str(), section_id) {
            (FILE_NODE_KIND, None) => Ok(ReviewNodeId::File { file_id }),
            (SECTION_NODE_KIND, Some(section_id)) => {
                Ok(ReviewNodeId::Section { file_id, section_id })
            }
            _ => Err(invalid("review analysis expansion row is invalid")),
        })
        .collect::<Result<Vec<_>>>()
        .map(Some)
}

pub(crate) fn set_review_density(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    request: &SetReviewDensityRequest,
) -> Result<()> {
    let account_id = RecordId::parse(&request.provider_account_id)?;
    account_store::find(snapshot, &account_id)?.ok_or_else(|| invalid(UNKNOWN_OWNERSHIP))?;
    diesel::insert_into(review_analysis_settings::table)
        .values((
            review_analysis_settings::provider_account_id.eq(&account_id),
            review_analysis_settings::density.eq(density_label(request.density)),
        ))
        .on_conflict(review_analysis_settings::provider_account_id)
        .do_update()
        .set(review_analysis_settings::density.eq(density_label(request.density)))
        .execute(connection)
        .map_err(|error| {
            map_backend_error(SETTINGS_OPERATION, REVIEW_ANALYSIS_SETTINGS_TABLE, error)
        })?;
    Ok(())
}

pub(crate) fn review_density(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    provider_account_id: &str,
) -> Result<Option<ReviewDensity>> {
    let account_id = RecordId::parse(provider_account_id)?;
    account_store::find(snapshot, &account_id)?.ok_or_else(|| invalid(UNKNOWN_OWNERSHIP))?;
    let stored: Option<String> = review_analysis_settings::table
        .find(&account_id)
        .select(review_analysis_settings::density)
        .first(connection)
        .optional()
        .map_err(|error| {
            map_backend_error(SETTINGS_OPERATION, REVIEW_ANALYSIS_SETTINGS_TABLE, error)
        })?;
    stored.map(|value| parse_density(&value)).transpose()
}

pub(crate) fn replace_configured_review_teammates(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    provider_account_id: &str,
    logins: &[String],
) -> Result<()> {
    let account_id = RecordId::parse(provider_account_id)?;
    account_store::find(snapshot, &account_id)?.ok_or_else(|| invalid(UNKNOWN_OWNERSHIP))?;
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
    diesel::delete(
        review_analysis_configured_teammate::table
            .filter(review_analysis_configured_teammate::provider_account_id.eq(&account_id)),
    )
    .execute(connection)
    .map_err(|error| {
        map_backend_error(TEAMMATES_OPERATION, REVIEW_ANALYSIS_CONFIGURED_TEAMMATE_TABLE, error)
    })?;
    for login in normalized {
        diesel::insert_into(review_analysis_configured_teammate::table)
            .values((
                review_analysis_configured_teammate::provider_account_id.eq(&account_id),
                review_analysis_configured_teammate::login.eq(login),
            ))
            .execute(connection)
            .map_err(|error| {
                map_backend_error(
                    TEAMMATES_OPERATION,
                    REVIEW_ANALYSIS_CONFIGURED_TEAMMATE_TABLE,
                    error,
                )
            })?;
    }
    Ok(())
}

pub(crate) fn list_configured_review_teammates(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    provider_account_id: &str,
) -> Result<Vec<String>> {
    let account_id = RecordId::parse(provider_account_id)?;
    account_store::find(snapshot, &account_id)?.ok_or_else(|| invalid(UNKNOWN_OWNERSHIP))?;
    let rows: Vec<String> = review_analysis_configured_teammate::table
        .filter(review_analysis_configured_teammate::provider_account_id.eq(account_id))
        .select(review_analysis_configured_teammate::login)
        .order(review_analysis_configured_teammate::login.asc())
        .limit(MAX_CONFIGURED_REVIEW_TEAMMATES as i64 + TEAMMATE_LIST_OVERFLOW_PROBE_ROWS)
        .load(connection)
        .map_err(|error| {
            map_backend_error(TEAMMATES_OPERATION, REVIEW_ANALYSIS_CONFIGURED_TEAMMATE_TABLE, error)
        })?;
    if rows.len() > MAX_CONFIGURED_REVIEW_TEAMMATES {
        return Err(list_limit_exceeded(
            TEAMMATES_OPERATION,
            REVIEW_ANALYSIS_CONFIGURED_TEAMMATE_TABLE,
            MAX_CONFIGURED_REVIEW_TEAMMATES as i64,
        ));
    }
    Ok(rows)
}

pub(crate) fn set_review_node_expanded(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    request: &SetReviewNodeExpandedRequest,
) -> Result<()> {
    let stored = fetch_review_analysis_file_header(connection, snapshot, &request.scope)?
        .ok_or_else(|| invalid(STALE_COMPARISON))?;
    let analysis_id = stored.id.clone();
    let (node_kind, file_id, section_id) = node_parts(&request.node_id)?;
    let node_exists = match section_id {
        Some(section_id) => review_analysis_sections::table
            .filter(review_analysis_sections::review_analysis_id.eq(&analysis_id))
            .filter(
                review_analysis_sections::section_node_id.eq(section_node_id(file_id, section_id)),
            )
            .filter(review_analysis_sections::file_id.eq(file_id))
            .select(review_analysis_sections::ordinal)
            .first::<i32>(connection)
            .optional()
            .map_err(|error| {
                map_backend_error(EXPANSION_OPERATION, REVIEW_ANALYSIS_SECTIONS_TABLE, error)
            })?
            .is_some(),
        None => review_file_ordinal(connection, &analysis_id, file_id)?.is_some(),
    };
    if !node_exists {
        return Err(invalid("review analysis node does not belong to the current analysis"));
    }
    if request.expanded {
        diesel::insert_into(review_analysis_node_expansion::table)
            .values((
                review_analysis_node_expansion::review_analysis_id.eq(&analysis_id),
                review_analysis_node_expansion::node_kind.eq(node_kind),
                review_analysis_node_expansion::file_id.eq(file_id),
                review_analysis_node_expansion::section_id.eq(section_id),
            ))
            .on_conflict_do_nothing()
            .execute(connection)
            .map_err(|error| {
                map_backend_error(EXPANSION_OPERATION, REVIEW_ANALYSIS_NODE_EXPANSION_TABLE, error)
            })?;
    } else {
        let deleted = match section_id {
            Some(section_id) => diesel::delete(
                review_analysis_node_expansion::table
                    .filter(review_analysis_node_expansion::review_analysis_id.eq(&analysis_id))
                    .filter(review_analysis_node_expansion::node_kind.eq(node_kind))
                    .filter(review_analysis_node_expansion::file_id.eq(file_id))
                    .filter(review_analysis_node_expansion::section_id.eq(section_id)),
            )
            .execute(connection),
            None => diesel::delete(
                review_analysis_node_expansion::table
                    .filter(review_analysis_node_expansion::review_analysis_id.eq(&analysis_id))
                    .filter(review_analysis_node_expansion::node_kind.eq(node_kind))
                    .filter(review_analysis_node_expansion::file_id.eq(file_id))
                    .filter(review_analysis_node_expansion::section_id.is_null()),
            )
            .execute(connection),
        };
        deleted.map_err(|error| {
            map_backend_error(EXPANSION_OPERATION, REVIEW_ANALYSIS_NODE_EXPANSION_TABLE, error)
        })?;
    }
    Ok(())
}

pub(crate) fn set_review_nodes_expanded(
    connection: &mut SqliteConnection,
    snapshot: &Snapshot,
    request: &SetReviewNodesExpandedRequest,
) -> Result<()> {
    if request.node_ids.is_empty() || request.node_ids.len() > MAX_REVIEW_NODE_EXPANSION_BATCH {
        return Err(Error::Validation {
            reason: format!(
                "review node expansion batch must contain 1..={MAX_REVIEW_NODE_EXPANSION_BATCH} nodes"
            ),
        });
    }
    for node_id in &request.node_ids {
        set_review_node_expanded(
            connection,
            snapshot,
            &SetReviewNodeExpandedRequest {
                scope: request.scope.clone(),
                node_id: node_id.clone(),
                expanded: request.expanded,
            },
        )?;
    }
    Ok(())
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
