use diesel::prelude::*;
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use shared_types::{PrQuery, PrQueryState};

use crate::sql::error::map_backend_error;
use crate::sql::filter::SavedPrViewRecord;
use crate::sql::limits::SAVED_PR_VIEW_LIST_LIMIT;
use crate::sql::records::ProviderAccountRecord;
use crate::sql::repositories::preset_seed::PresetSeedRepository;
use crate::sql::repositories::saved_pr_view::SavedPrViewRepository;
use crate::sql::schema::saved_pr_view::dsl as saved_pr_view_dsl;
use crate::sql::tables::SAVED_PR_VIEW_TABLE;
use crate::sql::types::RecordId;

pub const DEFAULT_PRESET_COUNT: usize = 4;
pub const PRESET_ID_PREFIX: &str = "0000000000000000";

pub const PRESET_ASSIGNED_TO_ME_SLOT: u8 = 1;
pub const PRESET_REVIEW_REQUESTED_SLOT: u8 = 2;
pub const PRESET_FAILING_CI_SLOT: u8 = 3;
pub const PRESET_STACKED_ON_MY_BRANCHES_SLOT: u8 = 4;

pub const PRESET_ASSIGNED_TO_ME_NAME: &str = "Assigned to me";
pub const PRESET_REVIEW_REQUESTED_NAME: &str = "Review requested";
pub const PRESET_FAILING_CI_NAME: &str = "Failing CI";
pub const PRESET_STACKED_ON_MY_BRANCHES_NAME: &str = "Stacked on my branches";

pub const PRESET_FAILING_CI_VALUE: &str = "failure";

const PRESET_SORT_ORDER_ASSIGNED: i32 = 0;
const PRESET_SORT_ORDER_REVIEW: i32 = 1;
const PRESET_SORT_ORDER_FAILING_CI: i32 = 2;
const PRESET_SORT_ORDER_STACKED: i32 = 3;
const DEFAULT_PRESET_TIMESTAMP: i64 = 0;
const FIND_OPERATION: &str = "saved_pr_view_find";
const REPAIR_OPERATION: &str = "saved_pr_view_repair_default";
const PRESET_LIMIT_UNREPRESENTABLE: &str = "saved view list limit is unrepresentable as usize";
pub const PRESET_LOGIN_ABSENT: &str = "provider account has no stored login to seed presets from";
const HASH_PAYLOAD_PREFIX: &[u8] = b"saved_pr_view:preset:";
const PRESET_HASH_BYTES_TAKEN: usize = 8;

pub fn preset_id(account_id: &RecordId, slot: u8) -> Result<RecordId> {
    let mut hasher = Sha256::new();
    hasher.update(HASH_PAYLOAD_PREFIX);
    hasher.update(account_id.as_str().as_bytes());
    hasher.update([slot]);
    let hash = hasher.finalize();
    let hex = RecordId::render_hex_digest(PRESET_ID_PREFIX, &hash[..PRESET_HASH_BYTES_TAKEN]);
    RecordId::parse(&hex)
}

#[derive(Debug)]
pub struct DefaultPresetSeed {
    pub seeded: Vec<SavedPrViewRecord>,
    pub skipped: Vec<SavedPrViewRecord>,
}

// see NGG-324: seeding is a recorded per-account fact, never inferred from an
// empty listing, so deleting every view does not resurrect the presets.
#[derive(Debug)]
pub enum PresetSeedOutcome {
    Performed(DefaultPresetSeed),
    Deferred,
    AlreadySeeded,
}

// see NGG-339: every identity preset names the authenticated login, never the
// numeric remote_account_id, which no reviewer or assignee column ever holds.
pub fn default_presets(account: &ProviderAccountRecord) -> Result<Vec<SavedPrViewRecord>> {
    let login = account
        .login
        .clone()
        .ok_or_else(|| Error::Validation { reason: PRESET_LOGIN_ABSENT.to_string() })?;
    let assigned_id = preset_id(&account.id, PRESET_ASSIGNED_TO_ME_SLOT)?;
    let review_id = preset_id(&account.id, PRESET_REVIEW_REQUESTED_SLOT)?;
    let ci_id = preset_id(&account.id, PRESET_FAILING_CI_SLOT)?;
    let stacked_id = preset_id(&account.id, PRESET_STACKED_ON_MY_BRANCHES_SLOT)?;

    let assigned = SavedPrViewRecord {
        id: assigned_id,
        provider_account_id: Some(account.id.clone()),
        name: PRESET_ASSIGNED_TO_ME_NAME.to_string(),
        filter: PrQuery::And(vec![
            PrQuery::State(PrQueryState::Open),
            PrQuery::Assignee(login.clone()),
        ]),
        sort_order: PRESET_SORT_ORDER_ASSIGNED,
        updated_at: DEFAULT_PRESET_TIMESTAMP,
    };

    let review = SavedPrViewRecord {
        id: review_id,
        provider_account_id: Some(account.id.clone()),
        name: PRESET_REVIEW_REQUESTED_NAME.to_string(),
        filter: PrQuery::And(vec![
            PrQuery::State(PrQueryState::Open),
            PrQuery::ReviewRequested(login.clone()),
        ]),
        sort_order: PRESET_SORT_ORDER_REVIEW,
        updated_at: DEFAULT_PRESET_TIMESTAMP,
    };

    let failing_ci = SavedPrViewRecord {
        id: ci_id,
        provider_account_id: Some(account.id.clone()),
        name: PRESET_FAILING_CI_NAME.to_string(),
        filter: PrQuery::And(vec![
            PrQuery::State(PrQueryState::Open),
            PrQuery::CiStatus(PRESET_FAILING_CI_VALUE.to_string()),
        ]),
        sort_order: PRESET_SORT_ORDER_FAILING_CI,
        updated_at: DEFAULT_PRESET_TIMESTAMP,
    };

    let stacked = SavedPrViewRecord {
        id: stacked_id,
        provider_account_id: Some(account.id.clone()),
        name: PRESET_STACKED_ON_MY_BRANCHES_NAME.to_string(),
        filter: PrQuery::And(vec![
            PrQuery::State(PrQueryState::Open),
            PrQuery::StackedOnMyBranches(login),
        ]),
        sort_order: PRESET_SORT_ORDER_STACKED,
        updated_at: DEFAULT_PRESET_TIMESTAMP,
    };

    Ok(vec![assigned, review, failing_ci, stacked])
}

pub fn seed_default_presets(
    conn: &mut diesel::SqliteConnection,
    account: &ProviderAccountRecord,
) -> Result<DefaultPresetSeed> {
    let (seed, _) = seed_default_presets_within_limit(conn, account)?;
    Ok(seed)
}

pub fn seed_default_presets_once(
    conn: &mut diesel::SqliteConnection,
    account: &ProviderAccountRecord,
    seeded_at: i64,
) -> Result<PresetSeedOutcome> {
    repair_legacy_presets(conn, account)?;
    if PresetSeedRepository::is_recorded(conn, &account.id)? {
        return Ok(PresetSeedOutcome::AlreadySeeded);
    }
    let (seed, deferred) = seed_default_presets_within_limit(conn, account)?;
    if deferred {
        return Ok(PresetSeedOutcome::Deferred);
    }
    PresetSeedRepository::record(conn, &account.id, seeded_at)?;
    Ok(PresetSeedOutcome::Performed(seed))
}

fn repair_legacy_presets(
    conn: &mut diesel::SqliteConnection,
    account: &ProviderAccountRecord,
) -> Result<()> {
    if account.login.is_none() {
        return Ok(());
    }
    let current = default_presets(account)?;
    let legacy = [
        PrQuery::And(vec![
            PrQuery::State(PrQueryState::Open),
            PrQuery::Assignee(account.remote_account_id.clone()),
        ]),
        PrQuery::And(vec![
            PrQuery::State(PrQueryState::Open),
            PrQuery::ReviewRequested(account.remote_account_id.clone()),
        ]),
        PrQuery::And(vec![
            PrQuery::State(PrQueryState::Open),
            PrQuery::CiStatus(PRESET_FAILING_CI_VALUE.to_string()),
        ]),
        PrQuery::And(vec![PrQuery::State(PrQueryState::Open), PrQuery::IsStacked(true)]),
    ];
    for (replacement, old_filter) in current.into_iter().zip(legacy) {
        let old_json = old_filter.to_validated_json()?;
        let new_json = replacement.filter.to_validated_json()?;
        if old_json == new_json {
            continue;
        }
        diesel::update(
            saved_pr_view_dsl::saved_pr_view
                .find(&replacement.id)
                .filter(saved_pr_view_dsl::name.eq(&replacement.name))
                .filter(saved_pr_view_dsl::updated_at.eq(DEFAULT_PRESET_TIMESTAMP))
                .filter(saved_pr_view_dsl::validated_filter_json.eq(old_json)),
        )
        .set(saved_pr_view_dsl::validated_filter_json.eq(new_json))
        .execute(conn)
        .map_err(|error| map_backend_error(REPAIR_OPERATION, SAVED_PR_VIEW_TABLE, error))?;
    }
    Ok(())
}

fn seed_default_presets_within_limit(
    conn: &mut diesel::SqliteConnection,
    account: &ProviderAccountRecord,
) -> Result<(DefaultPresetSeed, bool)> {
    // see NGG-339: without a login the identity presets cannot match, so the
    // seed defers unrecorded and retries once a reconnect stores the login.
    if account.login.is_none() {
        return Ok((DefaultPresetSeed { seeded: Vec::new(), skipped: Vec::new() }, true));
    }
    let records = default_presets(account)?;
    let mut seeded = Vec::with_capacity(records.len());
    let mut skipped = Vec::new();
    let mut pending = Vec::new();
    for record in records {
        if let Some(stored) = SavedPrViewRepository::find_stored(conn, &record.id)? {
            seeded.push(stored);
            continue;
        }
        if preset_name_owned(conn, account, &record.name)? {
            skipped.push(record);
            continue;
        }
        pending.push(record);
    }

    let owned = SavedPrViewRepository::count_owned(conn, &account.id)?;
    let limit = usize::try_from(SAVED_PR_VIEW_LIST_LIMIT)
        .map_err(|_| Error::Validation { reason: PRESET_LIMIT_UNREPRESENTABLE.to_string() })?;
    if pending.len() > limit.saturating_sub(owned) {
        return Ok((DefaultPresetSeed { seeded, skipped }, true));
    }
    for record in pending {
        SavedPrViewRepository::upsert(conn, &record)?;
        seeded.push(record);
    }
    Ok((DefaultPresetSeed { seeded, skipped }, false))
}

fn preset_name_owned(
    conn: &mut diesel::SqliteConnection,
    account: &ProviderAccountRecord,
    name: &str,
) -> Result<bool> {
    let owner: Option<RecordId> = saved_pr_view_dsl::saved_pr_view
        .filter(saved_pr_view_dsl::name.eq(name))
        .filter(saved_pr_view_dsl::provider_account_id.eq(account.id.as_str()))
        .select(saved_pr_view_dsl::id)
        .first(conn)
        .optional()
        .map_err(|error| map_backend_error(FIND_OPERATION, SAVED_PR_VIEW_TABLE, error))?;
    Ok(owner.is_some())
}
