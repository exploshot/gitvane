use diesel::prelude::*;
use shared_errors::Result;
use shared_types::RepositorySettings;

use crate::sql::error::map_backend_error;
use crate::sql::tables::REPOSITORY_SETTINGS_TABLE;
use crate::sql::worker::{SqlStore, payload_bytes_of};

const READ_OPERATION: &str = "get_repository_settings";
const WRITE_OPERATION: &str = "put_repository_settings";

pub fn get_repository_settings(
    store: &SqlStore,
    repository_identity: &str,
) -> Result<RepositorySettings> {
    let identity = repository_identity.to_owned();
    store.read_blocking(move |connection| {
        use crate::sql::schema::repository_settings::dsl as settings;

        let enabled: Option<(bool, bool)> = settings::repository_settings
            .find(&identity)
            .select((settings::structural_merge_enabled, settings::os_sandbox_agents_enabled))
            .first(connection)
            .optional()
            .map_err(|error| map_backend_error(READ_OPERATION, REPOSITORY_SETTINGS_TABLE, error))?;
        Ok(match enabled {
            Some((structural_merge_enabled, os_sandbox_agents_enabled)) => {
                RepositorySettings { structural_merge_enabled, os_sandbox_agents_enabled }
            }
            None => RepositorySettings::default(),
        })
    })
}

pub fn put_repository_settings(
    store: &SqlStore,
    repository_identity: &str,
    settings_value: RepositorySettings,
) -> Result<RepositorySettings> {
    let identity = repository_identity.to_owned();
    store.write_blocking(
        payload_bytes_of(&(&identity, &repository_identity, &settings_value))?,
        move |connection| {
            use crate::sql::schema::repository_settings::dsl as settings;

            diesel::insert_into(settings::repository_settings)
                .values((
                    settings::repository_identity.eq(&identity),
                    settings::structural_merge_enabled.eq(settings_value.structural_merge_enabled),
                    settings::os_sandbox_agents_enabled
                        .eq(settings_value.os_sandbox_agents_enabled),
                ))
                .on_conflict(settings::repository_identity)
                .do_update()
                .set((
                    settings::structural_merge_enabled.eq(settings_value.structural_merge_enabled),
                    settings::os_sandbox_agents_enabled
                        .eq(settings_value.os_sandbox_agents_enabled),
                ))
                .execute(connection)
                .map_err(|error| {
                    map_backend_error(WRITE_OPERATION, REPOSITORY_SETTINGS_TABLE, error)
                })?;
            Ok(settings_value)
        },
    )
}
