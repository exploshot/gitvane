use super::ValidatedTrackerConnection;
use crate::contract::auth::ApiToken;
use crate::credential_store;
use shared_errors::Result;

const KEYCHAIN_SERVICE: &str = "com.gitvane.issue-tracker.youtrack.v1";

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
