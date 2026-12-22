use crate::common;

use serde_json::Value;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use shared_types::pull_request_snapshot::{PullRequestSnapshotKey, PullRequestSnapshotManifest};

const CONNECTION_ID: &str = "github|https://api.github.com:443|1";
const REMOTE_URL: &str = "https://github.com/owner/repo.git";
const PINNED_NUMBER: u64 = 1;
const CACHED_NUMBER: u64 = 2;
const OPENED_AT: i64 = 10;
const HEAD_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PINNED_CODE: &str = "snapshot_pinned";

fn json_command(data_dir: &std::path::Path, args: &[&str]) -> (i32, Value) {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(args)
        .arg("--json")
        .env("GITVANE_DATA_DIR", data_dir)
        .output()
        .expect("gv output");
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (
        output.status.code().expect("gv exit code"),
        serde_json::from_slice(&output.stdout).expect("gv JSON reply"),
    )
}

fn profile() -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: CONNECTION_ID.to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_owned(),
            login: "tester".to_owned(),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

fn manifest(
    repository: &str,
    account: &str,
    number: u64,
    pinned: bool,
) -> PullRequestSnapshotManifest {
    PullRequestSnapshotManifest {
        key: PullRequestSnapshotKey { provider_repository_id: repository.to_owned(), number },
        provider_account_id: account.to_owned(),
        head_oid: HEAD_OID.to_owned(),
        base_oid: None,
        pinned_at: OPENED_AT,
        resources: Vec::new(),
        pinned,
        opened_at: OPENED_AT,
    }
}

fn cached_numbers(data_dir: &std::path::Path, repo: &str) -> Vec<u64> {
    let (exit, reply) = json_command(data_dir, &["pr", "cache", "ls", "--repo", repo]);
    assert_eq!(exit, 0, "{reply}");
    reply["result"]
        .as_array()
        .expect("snapshot list")
        .iter()
        .map(|status| status["manifest"]["key"]["number"].as_u64().expect("snapshot number"))
        .collect()
}

#[test]
fn pr_cache_evict_respects_pinned() {
    let fixture = common::repository();
    fixture.repo.remote("origin", REMOTE_URL).expect("origin remote");
    let data_dir = fixture.temp.path().join("app-data");
    let sql = store::open_app_sql_store(&data_dir).expect("SQL store");
    let profile = profile();
    store::put_provider_profile(&sql, &profile).expect("profile");
    let scope = gitvane_core::provider_commands::profile_scope(&profile).expect("scope");
    let reference = providers::contract::credential_owner::CredentialOwner::for_api(&scope)
        .reference()
        .expect("credential reference");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let registered = runtime
        .block_on(sql.register_pull_request_cache(store::PullRequestCacheRegistration {
            credential_reference:
                store::CredentialReference::parse(&reference).expect("credential reference"),
            login: Some("tester".to_owned()),
            ..crate::common::github_cache_registration("1", "42", "owner/repo")
        }))
        .expect("cache registration");
    let repository = registered.repository.id.as_str().to_owned();
    let account = registered.account.id.as_str().to_owned();
    for number in [PINNED_NUMBER, CACHED_NUMBER] {
        runtime
            .block_on(sql.cache_pull_request_snapshot(manifest(
                &repository,
                &account,
                number,
                false,
            )))
            .expect("cached snapshot");
    }
    runtime
        .block_on(sql.set_pull_request_snapshot_pinned(
            PullRequestSnapshotKey {
                provider_repository_id: repository.clone(),
                number: PINNED_NUMBER,
            },
            true,
        ))
        .expect("pinned snapshot");
    runtime.block_on(sql.close()).expect("close GUI owner");
    drop(sql);
    drop(runtime);
    let repo = fixture.path.to_str().expect("repository path");
    assert_eq!(cached_numbers(&data_dir, repo), vec![PINNED_NUMBER, CACHED_NUMBER]);

    let pinned_number = PINNED_NUMBER.to_string();
    let (exit, refusal) =
        json_command(&data_dir, &["pr", "cache", "evict", &pinned_number, "--repo", repo]);
    assert_ne!(exit, 0, "{refusal}");
    assert_eq!(refusal["code"], PINNED_CODE);
    assert_eq!(cached_numbers(&data_dir, repo), vec![PINNED_NUMBER, CACHED_NUMBER]);

    let (exit, enforced) = json_command(&data_dir, &["pr", "cache", "evict", "--repo", repo]);
    assert_eq!(exit, 0, "{enforced}");
    assert_eq!(enforced["result"]["numbers"], Value::Array(Vec::new()));
    assert_eq!(cached_numbers(&data_dir, repo), vec![PINNED_NUMBER, CACHED_NUMBER]);

    let cached_number = CACHED_NUMBER.to_string();
    let (exit, evicted) =
        json_command(&data_dir, &["pr", "cache", "evict", &cached_number, "--repo", repo]);
    assert_eq!(exit, 0, "{evicted}");
    assert_eq!(evicted["result"]["numbers"], serde_json::json!([CACHED_NUMBER]));
    assert_eq!(cached_numbers(&data_dir, repo), vec![PINNED_NUMBER]);
}
