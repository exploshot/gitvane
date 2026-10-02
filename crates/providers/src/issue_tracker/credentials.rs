use super::{ValidatedTrackerConnection, failure};
use crate::contract::auth::ApiToken;
use shared_errors::Result;

const KEYCHAIN_SERVICE: &str = "com.gitvane.issue-tracker.youtrack.v1";

fn entry(connection: &ValidatedTrackerConnection) -> Result<keyring::Entry> {
    keyring::Entry::new(KEYCHAIN_SERVICE, &connection.credential_account())
        .map_err(|_| failure("issue tracker credential store is unavailable"))
}

pub(super) fn load(connection: &ValidatedTrackerConnection) -> Result<Option<ApiToken>> {
    match entry(connection)?.get_secret() {
        Ok(bytes) => ApiToken::from_secret(bytes).map(Some),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(_) => Err(failure("could not read issue tracker credentials")),
    }
}

pub(super) fn save(connection: &ValidatedTrackerConnection, token: &ApiToken) -> Result<()> {
    entry(connection)?
        .set_secret(token.expose_bytes())
        .map_err(|_| failure("could not save issue tracker credentials"))
}

pub(super) fn disconnect(connection: &ValidatedTrackerConnection) -> Result<()> {
    match entry(connection)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err(failure("could not remove issue tracker credentials")),
    }
}
