use std::path::Path;

use agents::{
    AgentLaunchRequest, ApiKeyLane, CodexLocalProvider, LaneLaunch, LocalInferenceLane,
    ModelLaneAdapter, ModelVendor, SubscriptionLane,
};
use shared_errors::Result;
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::agent_runtime::{AgentRunInput, BoundedText};
use shared_types::agent_tooling::ModelField;

const SUBSCRIPTION_ID: &str = "00000000-0000-0000-0000-000000000001";
const API_ID: &str = "00000000-0000-0000-0000-000000000002";
const LOCAL_ID: &str = "00000000-0000-0000-0000-000000000003";
const CODEX_ID: &str = "00000000-0000-0000-0000-000000000004";
const MODEL: &str = "test-model";
const INPUT: &str = "Review the patch";
const API_ENDPOINT: &str = "https://api.example.com/";
const LOCAL_ENDPOINT: &str = "http://127.0.0.1:11434";
const HANDLE: &str = "keychain:account-two";
const ACCOUNT_TIME: i64 = 1;
const ACCOUNT_CAP: usize = 1;
const EXPECTED_LANES: usize = 3;

fn id(raw: &str) -> AccountId {
    AccountId::try_from(raw.to_owned()).expect("account id")
}

fn profile(
    raw: &str,
    tool: AccountToolKind,
    credential: AccountCredentialReference,
) -> AccountProfile {
    AccountProfile {
        id: id(raw),
        tool,
        label: raw.to_owned(),
        credential,
        enabled: true,
        concurrency_cap: ACCOUNT_CAP,
        created_at_unix_seconds: ACCOUNT_TIME,
        updated_at_unix_seconds: ACCOUNT_TIME,
    }
}

fn request() -> Result<AgentLaunchRequest> {
    let input = AgentRunInput::new(BoundedText::new(INPUT.to_owned())?, Vec::new())?;
    AgentLaunchRequest::new(input, vec![ModelField::new(MODEL.to_owned())?], Vec::new())
}

fn local_lane() -> LocalInferenceLane {
    LocalInferenceLane::new(CodexLocalProvider::Ollama)
}

#[test]
fn subscription_profiles_isolate_claude_and_codex_environments() {
    let root = tempfile::tempdir().expect("profile root");
    let profiles = [
        profile(
            SUBSCRIPTION_ID,
            AccountToolKind::ClaudeCode,
            AccountCredentialReference::SubscriptionProfile,
        ),
        profile(CODEX_ID, AccountToolKind::Codex, AccountCredentialReference::SubscriptionProfile),
    ];
    assert_eq!(profiles.len(), 2);
    let lane = SubscriptionLane;
    let model = ModelField::new(MODEL.to_owned()).expect("model");
    let mut paths = Vec::new();
    for profile in &profiles {
        let path = root.path().join(profile.directory_name());
        std::fs::create_dir(&path).expect("profile directory");
        let LaneLaunch::Subscription(command) = lane
            .prepare(profile, &model, &request().expect("request"), root.path())
            .expect("launch")
        else {
            panic!("subscription launch");
        };
        let expected_environment_count = match profile.tool {
            AccountToolKind::ClaudeCode => 3,
            AccountToolKind::Codex => 2,
        };
        assert_eq!(command.environment.len(), expected_environment_count);
        assert_eq!(command.environment[0].1, path.to_string_lossy());
        let expected_key = match profile.tool {
            AccountToolKind::ClaudeCode => "CLAUDE_CONFIG_DIR",
            AccountToolKind::Codex => "CODEX_HOME",
        };
        assert_eq!(command.environment[0].0, expected_key);
        paths.push(path);
    }
    assert_eq!(paths.len(), 2);
    assert_ne!(paths[0], paths[1]);
}

#[test]
fn subscription_refuses_missing_and_symlinked_profile_directories() {
    let root = tempfile::tempdir().expect("profile root");
    let profile = profile(
        SUBSCRIPTION_ID,
        AccountToolKind::ClaudeCode,
        AccountCredentialReference::SubscriptionProfile,
    );
    let model = ModelField::new(MODEL.to_owned()).expect("model");
    assert!(
        SubscriptionLane
            .prepare(&profile, &model, &request().expect("request"), root.path())
            .is_err()
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.path(), root.path().join(profile.directory_name()))
            .expect("symlink");
        assert!(
            SubscriptionLane
                .prepare(&profile, &model, &request().expect("request"), root.path())
                .is_err()
        );
    }
}

#[test]
fn api_key_lane_carries_only_the_registry_handle() {
    let profile = profile(
        API_ID,
        AccountToolKind::Codex,
        AccountCredentialReference::ApiKey { handle: HANDLE.to_owned() },
    );
    let lane = ApiKeyLane::new(API_ENDPOINT.to_owned(), ModelVendor::OpenAi).expect("lane");
    let model = ModelField::new(MODEL.to_owned()).expect("model");
    let LaneLaunch::ApiKey { handle, input, endpoint, .. } = lane
        .prepare(&profile, &model, &request().expect("request"), Path::new("/"))
        .expect("launch")
    else {
        panic!("API launch");
    };
    assert_eq!(handle, HANDLE);
    assert_eq!(input, INPUT);
    assert_eq!(endpoint, API_ENDPOINT);
    assert!(!format!("{profile:?}").contains("sk-secret"));
    let unavailable = ModelField::new("unavailable".to_owned()).expect("model");
    assert!(
        lane.prepare(&profile, &unavailable, &request().expect("request"), Path::new("/")).is_err()
    );
}

#[test]
fn local_lane_refuses_non_loopback_endpoints() {
    let model = ModelField::new(MODEL.to_owned()).expect("model");
    let invalid =
        ["http://example.com:11434", "http://127.0.0.1:11434/path", "https://127.0.0.1:11434"];
    assert_eq!(invalid.len(), EXPECTED_LANES);
    for endpoint in invalid {
        let profile = profile(
            LOCAL_ID,
            AccountToolKind::Codex,
            AccountCredentialReference::Endpoint { url: endpoint.to_owned() },
        );
        assert!(
            local_lane()
                .prepare(&profile, &model, &request().expect("request"), Path::new("/"))
                .is_err()
        );
    }
    let local = profile(
        LOCAL_ID,
        AccountToolKind::Codex,
        AccountCredentialReference::Endpoint { url: LOCAL_ENDPOINT.to_owned() },
    );
    assert_eq!(LocalInferenceLane::new(CodexLocalProvider::LmStudio).vendor(&local), "lmstudio");
    assert!(matches!(
        local_lane().prepare(&local, &model, &request().expect("request"), Path::new("/")),
        Ok(LaneLaunch::Local { .. })
    ));
    let unavailable = ModelField::new("unavailable".to_owned()).expect("model");
    assert!(
        local_lane()
            .prepare(&local, &unavailable, &request().expect("request"), Path::new("/"))
            .is_err()
    );
}
