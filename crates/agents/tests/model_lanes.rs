use std::path::Path;
use std::sync::Arc;

use agents::{
    AccountPool, AgentLaunchRequest, ApiKeyLane, CodexLocalProvider, LaneDispatcher, LaneLaunch,
    LaneObservation, LocalInferenceLane, ModelAccount, ModelLaneAdapter, ModelLaneRunner,
    ModelRunFuture, ModelRunOutcome, ModelVendor, PoolPackage, SubscriptionLane,
    SystemAccountPoolClock,
};
use shared_errors::Result;
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountToolKind,
};
use shared_types::agent_runtime::{AgentRunId, AgentRunInput, BoundedText};
use shared_types::agent_tooling::{
    AgentStreamEvent, LimitKind, LimitSignal, ModelField, ModelLane, ResetTime,
};

const SUBSCRIPTION_ID: &str = "00000000-0000-0000-0000-000000000001";
const API_ID: &str = "00000000-0000-0000-0000-000000000002";
const LOCAL_ID: &str = "00000000-0000-0000-0000-000000000003";
const CODEX_ID: &str = "00000000-0000-0000-0000-000000000004";
const CODEX_0_157_VERSION: &str = "0.157.0";
const MODEL: &str = "test-model";
const INPUT: &str = "Review the patch";
const API_ENDPOINT: &str = "https://api.example.com/";
const LOCAL_ENDPOINT: &str = "http://127.0.0.1:11434";
const HANDLE: &str = "keychain:account-two";
const NO_RESET_SOURCE: &str = "stub";
const ACCOUNT_TIME: i64 = 1;
const ACCOUNT_CAP: usize = 1;
const EXPECTED_ACCOUNTS: usize = 3;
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

fn adapters() -> Vec<Box<dyn ModelLaneAdapter>> {
    vec![
        Box::new(SubscriptionLane),
        Box::new(
            ApiKeyLane::new(API_ENDPOINT.to_owned(), ModelVendor::OpenAi).expect("API endpoint"),
        ),
        Box::new(local_lane()),
    ]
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
fn subscription_lane_reports_codex_0_157_version() {
    let codex =
        profile(CODEX_ID, AccountToolKind::Codex, AccountCredentialReference::SubscriptionProfile);
    assert_eq!(SubscriptionLane.version(&codex), CODEX_0_157_VERSION);
}

#[test]
fn subscription_cli_model_urls_use_selected_guest_egress_account() {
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
    let model = ModelField::new(MODEL.to_owned()).expect("model");
    for profile in &profiles {
        std::fs::create_dir(root.path().join(profile.directory_name())).expect("profile directory");
        let LaneLaunch::Subscription(command) = SubscriptionLane
            .prepare(profile, &model, &request().expect("request"), root.path())
            .expect("launch")
        else {
            panic!("subscription launch")
        };
        assert!(command.environment.len() >= 2);
        assert!(!command.arguments.is_empty());
        assert!(
            command
                .environment
                .iter()
                .any(|(key, value)| key == "GITVANE_EGRESS_ACCOUNT_ID"
                    && value == profile.id.as_str())
        );
        match profile.tool {
            AccountToolKind::ClaudeCode => {
                assert!(command.environment.iter().any(|(key, value)| key == "ANTHROPIC_BASE_URL"
                    && value
                        == &format!("http://127.0.0.1:43175/anthropic/{}", profile.id.as_str())))
            }
            AccountToolKind::Codex => {
                let backend =
                    format!("https://127.0.0.1:43176/chatgpt/{}/backend-api", profile.id.as_str());
                assert!(
                    command.arguments.contains(&format!("openai_base_url=\"{backend}/codex\""))
                );
                assert!(command.arguments.contains(&format!("chatgpt_base_url=\"{backend}\"")));
                assert!(
                    command
                        .arguments
                        .windows(2)
                        .any(|args| args[0] == "-c" && args[1] == "features.apps=false")
                );
                assert!(command.arguments.iter().all(|value| !value.contains("/openai/")));
            }
        }
    }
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

#[tokio::test]
async fn provider_lanes_refuse_execution_without_an_injected_runner() {
    let model = ModelField::new(MODEL.to_owned()).expect("model");
    let api = ApiKeyLane::new(API_ENDPOINT.to_owned(), ModelVendor::OpenAi).expect("API lane");
    let api_profile = profile(
        API_ID,
        AccountToolKind::Codex,
        AccountCredentialReference::ApiKey { handle: HANDLE.to_owned() },
    );
    let local_profile = profile(
        LOCAL_ID,
        AccountToolKind::Codex,
        AccountCredentialReference::Endpoint { url: LOCAL_ENDPOINT.to_owned() },
    );
    let launches = [
        api.prepare(&api_profile, &model, &request().expect("request"), Path::new("/"))
            .expect("API launch"),
        local_lane()
            .prepare(&local_profile, &model, &request().expect("request"), Path::new("/"))
            .expect("local launch"),
    ];
    assert_eq!(launches.len(), 2);
    for launch in launches {
        let error = launch.run_provider(ACCOUNT_TIME, None).await.expect_err("missing runner");
        assert_eq!(error.code(), "agent_tooling_model_unavailable");
    }
}

struct RecordedModelLaneRunner;

impl ModelLaneRunner for RecordedModelLaneRunner {
    fn run<'a>(&'a self, launch: &'a LaneLaunch, _observed_at_ms: i64) -> ModelRunFuture<'a> {
        Box::pin(async move {
            let model = match launch {
                LaneLaunch::ApiKey { model, .. } | LaneLaunch::Local { model, .. } => model,
                LaneLaunch::Subscription(_) => panic!("subscription delegated to provider"),
            };
            Ok(ModelRunOutcome::Completed {
                model: model.as_str().to_owned(),
                text: INPUT.to_owned(),
                latency_ms: 1,
            })
        })
    }
}

#[tokio::test]
async fn provider_lanes_delegate_execution_to_the_injected_runner() {
    let model = ModelField::new(MODEL.to_owned()).expect("model");
    let api = ApiKeyLane::new(API_ENDPOINT.to_owned(), ModelVendor::OpenAi).expect("API lane");
    let api_profile = profile(
        API_ID,
        AccountToolKind::Codex,
        AccountCredentialReference::ApiKey { handle: HANDLE.to_owned() },
    );
    let local_profile = profile(
        LOCAL_ID,
        AccountToolKind::Codex,
        AccountCredentialReference::Endpoint { url: LOCAL_ENDPOINT.to_owned() },
    );
    let launches = [
        api.prepare(&api_profile, &model, &request().expect("request"), Path::new("/"))
            .expect("API launch"),
        local_lane()
            .prepare(&local_profile, &model, &request().expect("request"), Path::new("/"))
            .expect("local launch"),
    ];
    assert_eq!(launches.len(), 2);
    for launch in launches {
        let outcome = launch
            .run_provider(ACCOUNT_TIME, Some(&RecordedModelLaneRunner))
            .await
            .expect("provider result");
        assert_eq!(
            outcome,
            ModelRunOutcome::Completed {
                model: MODEL.to_owned(),
                text: INPUT.to_owned(),
                latency_ms: 1,
            }
        );
    }
}

#[test]
fn lane_limit_observation_preserves_absent_reset_and_local_has_no_cap() {
    let signal = LimitSignal::new(LimitKind::Rate, ResetTime::Absent, NO_RESET_SOURCE.to_owned())
        .expect("signal");
    let cli = AgentStreamEvent::Limit(signal.clone());
    let provider = ModelRunOutcome::Limited(signal.clone());
    assert_eq!(SubscriptionLane.limit(LaneObservation::Cli(&cli)), Some(signal.clone()));
    assert_eq!(
        ApiKeyLane::new(API_ENDPOINT.to_owned(), ModelVendor::OpenAi)
            .expect("lane")
            .limit(LaneObservation::Provider(&provider)),
        Some(signal.clone())
    );
    assert_eq!(local_lane().limit(LaneObservation::Provider(&provider)), None);
    assert_eq!(signal.reset(), ResetTime::Absent);
}

#[test]
fn pool_dispatch_selects_each_lane_from_the_leased_registry_account() {
    let root = tempfile::tempdir().expect("profile root");
    let profiles = vec![
        profile(
            SUBSCRIPTION_ID,
            AccountToolKind::ClaudeCode,
            AccountCredentialReference::SubscriptionProfile,
        ),
        profile(
            API_ID,
            AccountToolKind::Codex,
            AccountCredentialReference::ApiKey { handle: HANDLE.to_owned() },
        ),
        profile(
            LOCAL_ID,
            AccountToolKind::Codex,
            AccountCredentialReference::Endpoint { url: LOCAL_ENDPOINT.to_owned() },
        ),
    ];
    assert_eq!(profiles.len(), EXPECTED_ACCOUNTS);
    std::fs::create_dir(root.path().join(profiles[0].directory_name())).expect("profile directory");
    let accounts = profiles
        .iter()
        .map(|profile| ModelAccount {
            id: profile.id.clone(),
            credential_id: profile.id.clone(),
            tool: profile.tool,
            enabled: true,
            concurrency_cap: ACCOUNT_CAP,
            model_families: vec![MODEL.to_owned()],
        })
        .collect();
    let registry = AccountRegistry::new(profiles, Vec::new(), Vec::new()).expect("registry");
    let pool = Arc::new(
        AccountPool::new(&registry, accounts, Arc::new(SystemAccountPoolClock)).expect("pool"),
    );
    let dispatcher =
        LaneDispatcher::new(pool.clone(), registry, adapters(), root.path().to_path_buf())
            .expect("dispatcher");
    let expected = [
        (SUBSCRIPTION_ID, ModelLane::SubscriptionCli, "anthropic"),
        (API_ID, ModelLane::ApiKey, "openai"),
        (LOCAL_ID, ModelLane::LocalInference, "ollama"),
    ];
    assert_eq!(expected.len(), EXPECTED_LANES);
    let model = ModelField::new(MODEL.to_owned()).expect("model");
    for (raw, lane, vendor) in expected {
        let package = PoolPackage::new(
            AgentRunId::generate().expect("run id"),
            MODEL.to_owned(),
            Some(id(raw)),
            false,
        )
        .expect("package");
        let mut dispatch = dispatcher
            .dispatch(&package, &model, &request().expect("request"))
            .expect("dispatch")
            .expect("lease");
        assert_eq!(dispatch.lane, lane);
        assert_eq!(dispatch.lease.lease().expect("lease").account_id, id(raw));
        assert_eq!(dispatch.provenance.account_id, id(raw));
        assert_eq!(dispatch.provenance.vendor, vendor);
        assert_eq!(dispatch.provenance.model, MODEL);
        assert!(!dispatch.provenance.version.is_empty());
        assert!(!format!("{:?}", dispatch.provenance).contains(HANDLE));
        dispatch.lease.release().expect("release");
    }
}

#[test]
fn dispatch_refuses_model_outside_package_family_and_releases_lease() {
    let profile = profile(
        API_ID,
        AccountToolKind::Codex,
        AccountCredentialReference::ApiKey { handle: HANDLE.to_owned() },
    );
    let registry =
        AccountRegistry::new(vec![profile.clone()], Vec::new(), Vec::new()).expect("registry");
    let account = ModelAccount {
        id: profile.id.clone(),
        credential_id: profile.id.clone(),
        tool: profile.tool,
        enabled: true,
        concurrency_cap: ACCOUNT_CAP,
        model_families: vec![MODEL.to_owned()],
    };
    let pool = Arc::new(
        AccountPool::new(&registry, vec![account], Arc::new(SystemAccountPoolClock)).expect("pool"),
    );
    let dispatcher = LaneDispatcher::new(
        pool,
        registry,
        vec![Box::new(
            ApiKeyLane::new(API_ENDPOINT.to_owned(), ModelVendor::OpenAi).expect("adapter"),
        )],
        Path::new("/").to_path_buf(),
    )
    .expect("dispatcher");
    let package = PoolPackage::new(
        AgentRunId::generate().expect("run id"),
        MODEL.to_owned(),
        Some(profile.id),
        false,
    )
    .expect("package");
    let wrong_model = ModelField::new("other-model".to_owned()).expect("model");
    let input =
        AgentRunInput::new(BoundedText::new(INPUT.to_owned()).expect("instructions"), Vec::new())
            .expect("input");
    let launch_request = AgentLaunchRequest::new(
        input,
        vec![ModelField::new(MODEL.to_owned()).expect("model")],
        Vec::new(),
    )
    .expect("request");
    let error = match dispatcher.dispatch(&package, &wrong_model, &launch_request) {
        Err(error) => error,
        Ok(_) => panic!("model mismatch accepted"),
    };
    assert_eq!(error.code(), "agent_tooling_model_rejected");
    assert!(
        dispatcher
            .dispatch(&package, &ModelField::new(MODEL.to_owned()).expect("model"), &launch_request)
            .expect("second dispatch")
            .is_some()
    );
}
