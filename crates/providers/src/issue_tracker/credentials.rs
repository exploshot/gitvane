use super::ValidatedTrackerConnection;
use crate::contract::auth::ApiToken;
use crate::credential_store;
use shared_errors::Result;

pub(crate) const KEYCHAIN_SERVICE: &str = "dev.gitvane.issue-tracker.youtrack.v1";

pub(super) fn mutation_revision(connection: &ValidatedTrackerConnection) -> Result<Option<u64>> {
    credential_store::mutation_revision(KEYCHAIN_SERVICE, &connection.credential_account())
}

pub(super) fn load(connection: &ValidatedTrackerConnection) -> Result<Option<ApiToken>> {
    match credential_store::read_fresh(KEYCHAIN_SERVICE, &connection.credential_account())? {
        Some(bytes) => ApiToken::from_secret(bytes).map(Some),
        None => Ok(None),
    }
}

pub(super) fn save(connection: &ValidatedTrackerConnection, token: &ApiToken) -> Result<()> {
    credential_store::write(
        KEYCHAIN_SERVICE,
        &connection.credential_account(),
        token.expose_bytes(),
    )
}

pub(super) fn disconnect(connection: &ValidatedTrackerConnection) -> Result<()> {
    credential_store::delete(KEYCHAIN_SERVICE, &connection.credential_account())
}

pub(super) fn save_guarded(
    connection: &ValidatedTrackerConnection,
    token: &ApiToken,
    guard: credential_store::CredentialMutationGuard,
) -> Result<()> {
    credential_store::write_guarded(
        KEYCHAIN_SERVICE,
        &connection.credential_account(),
        token.expose_bytes(),
        guard,
    )
}

pub(super) fn disconnect_guarded(
    connection: &ValidatedTrackerConnection,
    guard: credential_store::CredentialMutationGuard,
) -> Result<()> {
    credential_store::delete_guarded(KEYCHAIN_SERVICE, &connection.credential_account(), guard)
}
