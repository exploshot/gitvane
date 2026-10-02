use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitvane_core::provider_adapter::headless_token;
use gitvane_core::pull_request_teams::{TeamMembershipSource, refresh_viewer_teams};
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use shared_types::{PrTeamMembershipStatus, ViewerTeams, ViewerTeamsOutcome};
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, RecordId, StoredDeployment,
    StoredProviderKind, open_app_sql_store,
};
use tempfile::TempDir;

const API_ORIGIN: &str = "https://api.github.com:443";
const WEB_ORIGIN: &str = "https://github.com:443";
const ACCOUNT_ID: &str = "1046";
const CREDENTIAL_REFERENCE: &str =
    "keychain:owner-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CREDENTIAL_READ_FAILURE: &str = "OS credential store could not read the API credential";
const TEAM_SOURCE_FAILURE: &str = "team source failed";
const NOW: i64 = gitvane_core::pull_request_teams::VIEWER_TEAMS_REFRESH_INTERVAL_SECONDS;
const FUTURE_REFRESH_TIMESTAMP: i64 = NOW + 1;
const OVERFLOW_NOW: i64 = i64::MIN;

struct FailingCredentialStore;

impl ApiCredentialStore for FailingCredentialStore {
    fn load(&self, _: &providers::contract::identity::AccountScope) -> Result<ApiToken> {
        Err(Error::CredentialFile { reason: CREDENTIAL_READ_FAILURE })
    }

    fn save(&self, _: &providers::contract::identity::AccountScope, _: &ApiToken) -> Result<()> {
        Ok(())
    }

    fn disconnect(&self, _: &providers::contract::identity::AccountScope) -> Result<()> {
        Ok(())
    }
}

struct AvailableTeams;

impl TeamMembershipSource for AvailableTeams {
    fn viewer_teams(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<ViewerTeamsOutcome>> + Send + '_>> {
        Box::pin(async { Ok(ViewerTeamsOutcome::Available(ViewerTeams::none())) })
    }
}

struct FailingTeams;

impl TeamMembershipSource for FailingTeams {
    fn viewer_teams(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<ViewerTeamsOutcome>> + Send + '_>> {
        Box::pin(async { Err(Error::Validation { reason: TEAM_SOURCE_FAILURE.to_owned() }) })
    }
}

struct UnavailableTeams(AtomicUsize);

impl TeamMembershipSource for UnavailableTeams {
    fn viewer_teams(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<ViewerTeamsOutcome>> + Send + '_>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Ok(ViewerTeamsOutcome::Unavailable(
                shared_types::PrTeamMembershipUnavailableReason::EndpointUnavailable,
            ))
        })
    }
}

fn profile() -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: format!("github|{API_ORIGIN}|{ACCOUNT_ID}"),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: ACCOUNT_ID.to_owned(),
            login: "reviewer".to_owned(),
            api_origin: API_ORIGIN.to_owned(),
            web_origin: WEB_ORIGIN.to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

async fn store_with_account() -> (TempDir, store::SqlStore, RecordId) {
    let root = TempDir::new().expect("fixture directory");
    let sql = open_app_sql_store(root.path()).expect("fixture store");
    let account = RecordId::generate().expect("account id");
    sql.upsert_provider_account(ProviderAccountRecord {
        id: account.clone(),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: ProviderHost::parse("github.com").expect("provider host"),
        origin: WEB_ORIGIN.to_owned(),
        remote_account_id: ACCOUNT_ID.to_owned(),
        credential_reference: CredentialReference::parse(CREDENTIAL_REFERENCE)
            .expect("credential reference"),
        login: Some("reviewer".to_owned()),
    })
    .await
    .expect("account stored");
    (root, sql, account)
}

#[test]
fn headless_token_preserves_credential_store_read_failures() {
    let error = headless_token(&profile(), None, &FailingCredentialStore)
        .expect_err("credential store failure must be preserved");
    assert!(matches!(error, Error::CredentialFile { reason: CREDENTIAL_READ_FAILURE }));
}

#[tokio::test]
async fn future_team_refresh_is_stale_but_does_not_replace_newer_timestamp() {
    let (_root, sql, account) = store_with_account().await;
    sql.replace_provider_account_teams(
        account.clone(),
        ViewerTeams::none(),
        FUTURE_REFRESH_TIMESTAMP,
    )
    .await
    .expect("future refresh stored");

    let failure = refresh_viewer_teams(&sql, &account, &FailingTeams, NOW)
        .await
        .expect("future refresh checked");
    assert!(matches!(failure, PrTeamMembershipStatus::RefreshFailed { .. }));

    let result = refresh_viewer_teams(&sql, &account, &AvailableTeams, NOW)
        .await
        .expect("newer refresh retained");

    assert_eq!(
        result,
        PrTeamMembershipStatus::Current { teams: 0, refreshed_at: FUTURE_REFRESH_TIMESTAMP }
    );
}

#[tokio::test]
async fn unrepresentable_team_refresh_age_is_stale() {
    let (_root, sql, account) = store_with_account().await;
    sql.replace_provider_account_teams(
        account.clone(),
        ViewerTeams::none(),
        FUTURE_REFRESH_TIMESTAMP,
    )
    .await
    .expect("refresh stored");

    let result = refresh_viewer_teams(&sql, &account, &FailingTeams, OVERFLOW_NOW)
        .await
        .expect("stale refresh fetched");

    assert!(matches!(result, PrTeamMembershipStatus::RefreshFailed { .. }));
}

#[tokio::test]
async fn unavailable_team_refresh_never_marks_an_expired_cache_current() {
    let (_root, sql, account) = store_with_account().await;
    let stale_at = NOW - gitvane_core::pull_request_teams::VIEWER_TEAMS_REFRESH_INTERVAL_SECONDS;
    sql.replace_provider_account_teams(account.clone(), ViewerTeams::none(), stale_at)
        .await
        .expect("stale refresh stored");
    let source = UnavailableTeams(AtomicUsize::new(0));

    let first = refresh_viewer_teams(&sql, &account, &source, NOW)
        .await
        .expect("unavailable refresh reported");
    assert!(matches!(first, PrTeamMembershipStatus::Unavailable { .. }));

    let stored = sql
        .find_provider_account_team_refresh(account.clone())
        .await
        .expect("refresh read")
        .expect("refresh stored");
    assert_eq!(stored.refreshed_at, stale_at);

    let second = refresh_viewer_teams(&sql, &account, &source, NOW + 1)
        .await
        .expect("unavailable refresh retried");
    assert!(matches!(second, PrTeamMembershipStatus::Unavailable { .. }));
    assert_eq!(source.0.load(Ordering::SeqCst), 2);
}
