use crate::contract::credential_owner::{API_KEYCHAIN_SERVICE, OAUTH_KEYCHAIN_SERVICE};
use crate::{gitvane_account, issue_tracker, jira, model_keys};

pub const FORMER_OWNER_DOMAIN_TAG: &[u8] = b"com.gitvane.provider.credential-owner.v1";
pub const FORMER_DEVICE_KEY_SERVICE: &str = "com.gitvane.team-docs.device-key.v1";
pub const RENAMED_SERVICES: [(&str, &str); 6] = [
    ("com.gitvane.provider.api-token.v1", API_KEYCHAIN_SERVICE),
    ("com.gitvane.provider.oauth-credential.v1", OAUTH_KEYCHAIN_SERVICE),
    ("com.gitvane.account.device-token.v1", gitvane_account::KEYCHAIN_SERVICE),
    ("com.gitvane.issue-tracker.youtrack.v1", issue_tracker::credentials::KEYCHAIN_SERVICE),
    ("com.gitvane.issue-tracker.jira-cloud.v1", jira::KEYCHAIN_SERVICE),
    ("com.gitvane.model.credentials.v1", model_keys::MODEL_KEYCHAIN_SERVICE),
];
const SCOPE_SEPARATOR: char = ':';

pub fn former_service(service: &str) -> Option<String> {
    RENAMED_SERVICES.iter().find_map(|(former, current)| {
        let scope = service.strip_prefix(current)?;
        (scope.is_empty() || scope.starts_with(SCOPE_SEPARATOR)).then(|| format!("{former}{scope}"))
    })
}
