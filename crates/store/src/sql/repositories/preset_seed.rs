use diesel::prelude::*;
use shared_errors::Result;

use crate::sql::error::map_backend_error;
use crate::sql::tables::SAVED_PR_VIEW_PRESET_SEED_TABLE;
use crate::sql::types::RecordId;

const FIND_OPERATION: &str = "saved_pr_view_preset_seed_find";
const RECORD_OPERATION: &str = "saved_pr_view_preset_seed_record";

pub(crate) struct PresetSeedRepository;

impl PresetSeedRepository {
    pub(crate) fn is_recorded(conn: &mut SqliteConnection, account_id: &RecordId) -> Result<bool> {
        use crate::sql::schema::saved_pr_view_preset_seed::dsl as seed_dsl;

        let found: Option<RecordId> = seed_dsl::saved_pr_view_preset_seed
            .filter(seed_dsl::provider_account_id.eq(account_id.as_str()))
            .select(seed_dsl::provider_account_id)
            .first(conn)
            .optional()
            .map_err(|error| {
                map_backend_error(FIND_OPERATION, SAVED_PR_VIEW_PRESET_SEED_TABLE, error)
            })?;

        Ok(found.is_some())
    }

    pub(crate) fn record(
        conn: &mut SqliteConnection,
        account_id: &RecordId,
        seeded_at: i64,
    ) -> Result<()> {
        use crate::sql::schema::saved_pr_view_preset_seed::dsl as seed_dsl;

        diesel::insert_into(seed_dsl::saved_pr_view_preset_seed)
            .values((
                seed_dsl::provider_account_id.eq(account_id.as_str()),
                seed_dsl::seeded_at.eq(seeded_at),
            ))
            .execute(conn)
            .map_err(|error| {
                map_backend_error(RECORD_OPERATION, SAVED_PR_VIEW_PRESET_SEED_TABLE, error)
            })?;

        Ok(())
    }
}
