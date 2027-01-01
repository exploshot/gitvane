use engine_lore_wire::{LoreToken, refused};
use shared_errors::{LoreRefusal, Result};

use crate::contract::auth::ApiToken;
use crate::credential_store;

const LORE_KEYCHAIN_SERVICE: &str = "dev.gitvane.lore.credentials.v1";
const NOT_TEXT: &str = "the stored sign-in is not readable";

pub fn lore_token(host: &str) -> Result<Option<LoreToken>> {
    credential_store::read(LORE_KEYCHAIN_SERVICE, host)?.as_deref().map(parsed).transpose()
}

pub fn store_lore_token(host: &str, token: &LoreToken) -> Result<()> {
    credential_store::write(LORE_KEYCHAIN_SERVICE, host, token.expose().as_bytes())
}

pub fn delete_lore_token(host: &str) -> Result<()> {
    credential_store::delete(LORE_KEYCHAIN_SERVICE, host)
}

pub fn given_lore_token(token: &ApiToken) -> Result<LoreToken> {
    parsed(token.expose_bytes())
}

fn parsed(bytes: &[u8]) -> Result<LoreToken> {
    let text =
        std::str::from_utf8(bytes).map_err(|_| refused(LoreRefusal::NotSignedIn, NOT_TEXT))?;
    LoreToken::parse(text)
}
