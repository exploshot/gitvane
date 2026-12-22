use std::path::Path;

use std::sync::Arc;

use agents::{
    AccountPool, AccountPreference, AgentLaunchRequest, ApiKeyLane, LaneDispatcher, LaneLaunch,
    ModelAccount, ModelLaneAdapter, PoolPackage, SubscriptionLane, SystemAccountPoolClock,
};
use shared_errors::{Error, ModelKeyRefusal, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountToolKind,
    OPENROUTER_SERVICE_URL,
};
use shared_types::agent_runtime::{AgentRunId, AgentRunInput, BoundedText};
use shared_types::agent_tooling::ModelField;

const SUBSCRIPTION_ID: &str = "00000000-0000-0000-0000-000000000001";
const API_ID: &str = "00000000-0000-0000-0000-000000000002";
const CODEX_ID: &str = "00000000-0000-0000-0000-000000000004";
const MODEL: &str = "test-model";
const INPUT: &str = "Review the patch";
const ACCOUNT_MODEL: &str = "vendor/coder";
const HANDLE: &str = "keychain:account-two";
const ACCOUNT_TIME: i64 = 1;
const ACCOUNT_CAP: usize = 1;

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
        automatic_use: false,
        run_limit: None,
        created_at_unix_seconds: ACCOUNT_TIME,
        updated_at_unix_seconds: ACCOUNT_TIME,
    }
}

fn request() -> Result<AgentLaunchRequest> {
    let input = AgentRunInput::new(BoundedText::new(INPUT.to_owned())?, Vec::new())?;
    AgentLaunchRequest::new(input, vec![ModelField::new(MODEL.to_owned())?], Vec::new())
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
fn key_lanes_start_the_cli_with_a_placeholder_and_the_account_model() {
    let key = || AccountCredentialReference::ApiKey { handle: HANDLE.to_owned() };
    let openrouter = AccountCredentialReference::OpenAiCompatible {
        handle: HANDLE.to_owned(),
        url: OPENROUTER_SERVICE_URL.to_owned(),
        model: ACCOUNT_MODEL.to_owned(),
    };
    let cases = [
        (AccountToolKind::ClaudeCode, key(), false, "api.anthropic.com", MODEL),
        (AccountToolKind::Codex, key(), true, "api.openai.com", MODEL),
        (AccountToolKind::Codex, openrouter, false, "openrouter.ai", ACCOUNT_MODEL),
    ];
    assert_eq!(cases.len(), 3);
    let selected = ModelField::new(MODEL.to_owned()).expect("model");
    for (tool, credential, openai_keys, host, launched) in cases {
        let profile = profile(API_ID, tool, credential);
        let LaneLaunch::ApiKey { command, model_host } = ApiKeyLane::new(openai_keys)
            .prepare(&profile, &selected, &request().expect("request"), Path::new("/"))
            .expect("launch")
        else {
            panic!("key launch");
        };
        assert_eq!(model_host, host);
        assert_eq!(command.stdin, INPUT.as_bytes());
        assert!(command.arguments.iter().any(|argument| argument == launched), "{host}");
        let (key_name, route) = match tool {
            AccountToolKind::ClaudeCode => ("ANTHROPIC_API_KEY", None),
            AccountToolKind::Codex => ("OPENAI_API_KEY", Some(format!("/openai/{API_ID}/v1"))),
        };
        assert!(
            command
                .environment
                .iter()
                .any(|(name, value)| name == key_name && value == "gitvane-managed-key")
        );
        assert!(
            route.is_none_or(|route| command.arguments.iter().any(|text| text.contains(&route)))
        );
        assert!(!format!("{:?}{:?}", command.arguments, command.environment).contains(HANDLE));
    }
    let gated = profile(API_ID, AccountToolKind::Codex, key());
    assert!(
        ApiKeyLane::new(false)
            .prepare(&gated, &selected, &request().expect("request"), Path::new("/"))
            .is_err()
    );
}

#[test]
fn a_key_account_starts_a_run_only_when_the_run_names_it() {
    let family = "claude";
    let credential = AccountCredentialReference::ApiKey { handle: HANDLE.to_owned() };
    let account = profile(API_ID, AccountToolKind::ClaudeCode, credential);
    let outdated = ModelAccount {
        id: account.id.clone(),
        credential_id: account.id.clone(),
        tool: account.tool,
        enabled: true,
        concurrency_cap: ACCOUNT_CAP,
        model_families: vec![family.to_owned()],
        preference: AccountPreference::Included,
    };
    let registry = AccountRegistry::new(vec![account], Vec::new(), Vec::new()).expect("registry");
    let clock = Arc::new(SystemAccountPoolClock);
    let pool = Arc::new(AccountPool::new(&registry, vec![outdated], clock).expect("pool"));
    let lanes: Vec<Box<dyn ModelLaneAdapter>> = vec![Box::new(ApiKeyLane::new(false))];
    let dispatcher = LaneDispatcher::new(pool, registry, lanes, "/".into()).expect("dispatcher");
    let selected = ModelField::new(MODEL.to_owned()).expect("model");
    let dispatch = |pin| {
        let run = AgentRunId::from_bytes([1; 16]);
        let package = PoolPackage::new(run, family.to_owned(), pin, false).expect("package");
        dispatcher.dispatch(&package, &selected, &request().expect("request"))
    };
    assert!(matches!(
        dispatch(None),
        Err(Error::ModelKeyRefused { reason: ModelKeyRefusal::NotChosen })
    ));
    assert!(dispatch(Some(id(API_ID))).expect("chosen account").is_some());
}
