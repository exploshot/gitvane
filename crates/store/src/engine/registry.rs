use shared_types::{RepositoryCommandOptions, RepositorySettings};

use super::keyspace::{DurabilityClass, Keyspace, KeyspacePrefix};
use crate::provider_profiles::StoredProviderProfile;

pub const COMMIT_COUNTER: Keyspace<()> =
    Keyspace::new("engine.commit_counter", &[0x00, 0x01], 1, DurabilityClass::Synced);

pub const FORMAT_VERSION: Keyspace<u32> =
    Keyspace::new("engine.format_version", &[0x00, 0x02], 1, DurabilityClass::Synced);

pub const REPOSITORY_SETTINGS: Keyspace<RepositorySettings> =
    Keyspace::new("durable.repository_settings", &[0x30, 0x01], 1, DurabilityClass::Synced);

pub const REPOSITORY_COMMAND_OPTIONS: Keyspace<RepositoryCommandOptions> =
    Keyspace::new("durable.repository_command_options", &[0x30, 0x02], 1, DurabilityClass::Synced);

pub const PROVIDER_PROFILES: Keyspace<StoredProviderProfile> =
    Keyspace::new("durable.provider_profiles", &[0x30, 0x03], 1, DurabilityClass::Synced);

#[cfg(feature = "test-support")]
pub const PROBE_SYNCED: Keyspace<String> =
    Keyspace::new("engine.probe_synced", &[0x7F, 0x01], 1, DurabilityClass::Synced);

#[cfg(feature = "test-support")]
pub const PROBE_RELAXED: Keyspace<String> =
    Keyspace::new("engine.probe_relaxed", &[0x7F, 0x02], 1, DurabilityClass::Relaxed);

pub const REGISTERED_PREFIXES: &[KeyspacePrefix] = &[
    COMMIT_COUNTER.prefix(),
    FORMAT_VERSION.prefix(),
    REPOSITORY_SETTINGS.prefix(),
    REPOSITORY_COMMAND_OPTIONS.prefix(),
    PROVIDER_PROFILES.prefix(),
    #[cfg(feature = "test-support")]
    PROBE_SYNCED.prefix(),
    #[cfg(feature = "test-support")]
    PROBE_RELAXED.prefix(),
];
