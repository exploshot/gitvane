use std::sync::Arc;

use gitvane_core::ai_help::{
    AiHelpAskRequest, MaterialCandidate, ai_help_consent_state, ai_help_settings, ask,
    collect_material, set_ai_help_consent, set_ai_help_settings, test_ai_help_connection,
};
use shared_errors::{AiHelpRefusal, Error};
use shared_types::account_registry::AccountToolKind;
use shared_types::ai_help::{
    AI_HELP_MAX_MATERIAL_BYTES, AiHelpConsentState, AiHelpFunction, AiHelpModelAssignment,
    AiHelpService, AiHelpSettings, MaterialOmission, MaterialShortenReason,
};
use store::open_app_sql_store;
use tokio::sync::watch;

fn repository(root: &std::path::Path) -> std::path::PathBuf {
    let path = root.join("repo");
    std::fs::create_dir_all(&path).expect("create repository");
    path
}

fn never_cancelled() -> watch::Receiver<bool> {
    watch::channel(false).1
}

fn expect_refusal(error: Error, reason: AiHelpRefusal) {
    match error {
        Error::AiHelp { reason: actual } => assert_eq!(actual, reason),
        other => panic!("expected AiHelp({reason:?}), got {other:?}"),
    }
}

#[tokio::test]
async fn settings_default_to_off_and_validate_the_address_on_set() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));

    assert_eq!(ai_help_settings(Arc::clone(&store)).await.expect("get"), AiHelpSettings::default());

    let invalid = AiHelpSettings {
        service: AiHelpService::Compatible { address: "http://api.example.test/v1".to_owned() },
        models: AiHelpModelAssignment::default(),
    };
    let error = set_ai_help_settings(Arc::clone(&store), invalid).await.expect_err("refused");
    expect_refusal(error, AiHelpRefusal::AddressNotAllowed);

    let valid = AiHelpSettings {
        service: AiHelpService::Local { address: "http://localhost:11434/v1".to_owned() },
        models: AiHelpModelAssignment::Shared { model: "llama3".to_owned() },
    };
    set_ai_help_settings(Arc::clone(&store), valid.clone()).await.expect("set");
    assert_eq!(ai_help_settings(store).await.expect("get"), valid);
}

#[tokio::test]
async fn a_loopback_service_never_needs_consent() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let repo = repository(scratch.path());
    let directory = repo.to_string_lossy().into_owned();

    let state = ai_help_consent_state(
        Arc::clone(&store),
        directory,
        AiHelpService::Local { address: "http://localhost:11434/v1".to_owned() },
    )
    .await
    .expect("state");
    assert_eq!(state, AiHelpConsentState::NotRequired);
}

#[tokio::test]
async fn off_and_connected_account_never_need_consent() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let repo = repository(scratch.path());
    let directory = repo.to_string_lossy().into_owned();

    for service in
        [AiHelpService::Off, AiHelpService::ConnectedAccount { tool: AccountToolKind::ClaudeCode }]
    {
        let state = ai_help_consent_state(Arc::clone(&store), directory.clone(), service)
            .await
            .expect("state");
        assert_eq!(state, AiHelpConsentState::NotRequired);
    }
}

#[tokio::test]
async fn a_non_loopback_service_asks_once_and_remembers_the_answer() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let repo = repository(scratch.path());
    let directory = repo.to_string_lossy().into_owned();
    let service = AiHelpService::Compatible { address: "https://api.example.test/v1".to_owned() };

    assert_eq!(
        ai_help_consent_state(Arc::clone(&store), directory.clone(), service.clone())
            .await
            .expect("state"),
        AiHelpConsentState::NeedsConsent
    );

    set_ai_help_consent(Arc::clone(&store), directory.clone(), service.clone(), true)
        .await
        .expect("grant");

    assert_eq!(
        ai_help_consent_state(Arc::clone(&store), directory, service).await.expect("state"),
        AiHelpConsentState::Granted
    );
}

#[tokio::test]
async fn ai_help_off_refuses_before_any_network_call() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let error = test_ai_help_connection(store, never_cancelled()).await.expect_err("off");
    expect_refusal(error, AiHelpRefusal::Off);
}

#[tokio::test]
async fn a_connected_account_is_reported_as_not_supported_yet() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    set_ai_help_settings(
        Arc::clone(&store),
        AiHelpSettings {
            service: AiHelpService::ConnectedAccount { tool: AccountToolKind::Codex },
            models: AiHelpModelAssignment::default(),
        },
    )
    .await
    .expect("set");

    let error = test_ai_help_connection(store, never_cancelled()).await.expect_err("unsupported");
    expect_refusal(error, AiHelpRefusal::ConnectedAccountNotSupported);
}

#[tokio::test]
async fn asking_without_consent_is_refused_before_any_material_is_sent() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let repo = repository(scratch.path());
    let directory = repo.to_string_lossy().into_owned();
    set_ai_help_settings(
        Arc::clone(&store),
        AiHelpSettings {
            service: AiHelpService::Compatible {
                address: "https://api.example.test/v1".to_owned(),
            },
            models: AiHelpModelAssignment::Shared { model: "gpt".to_owned() },
        },
    )
    .await
    .expect("set");

    let request = AiHelpAskRequest {
        repository_directory: directory,
        function: AiHelpFunction::Message,
        instruction: "summarize".to_owned(),
        material: Vec::new(),
    };
    let error = ask(store, request, never_cancelled()).await.expect_err("consent required");
    expect_refusal(error, AiHelpRefusal::ConsentRequired);
}

#[test]
fn secret_ignored_and_binary_material_is_left_out_and_listed() {
    let candidates = vec![
        MaterialCandidate {
            path: "src/lib.rs".to_owned(),
            content: b"fn main() {}".to_vec(),
            ignored: false,
        },
        MaterialCandidate {
            path: ".env".to_owned(),
            content: b"TOKEN=abc".to_vec(),
            ignored: false,
        },
        MaterialCandidate {
            path: "dist/bundle.js".to_owned(),
            content: b"// built".to_vec(),
            ignored: true,
        },
        MaterialCandidate {
            path: "image.bin".to_owned(),
            content: vec![0, 159, 146, 150],
            ignored: false,
        },
    ];

    let collected = collect_material(candidates);

    assert!(collected.text.contains("src/lib.rs"));
    assert!(!collected.text.contains("TOKEN=abc"));
    assert_eq!(collected.omitted.len(), 3);
    assert!(
        collected
            .omitted
            .iter()
            .any(|entry| entry.path == ".env" && entry.reason == MaterialOmission::SecretLooking)
    );
    assert!(
        collected.omitted.iter().any(
            |entry| entry.path == "dist/bundle.js" && entry.reason == MaterialOmission::Ignored
        )
    );
    assert!(
        collected
            .omitted
            .iter()
            .any(|entry| entry.path == "image.bin" && entry.reason == MaterialOmission::Binary)
    );
}

#[test]
fn an_oversized_file_is_shortened_with_its_reason_noted() {
    let body = "// @generated\n".to_owned() + &"g".repeat(50_000);
    let candidates = vec![MaterialCandidate {
        path: "generated.rs".to_owned(),
        content: body.into_bytes(),
        ignored: false,
    }];

    let collected = collect_material(candidates);

    let entry = collected.shortened.first().expect("shortened entry");
    assert_eq!(entry.path, "generated.rs");
    assert_eq!(entry.reason, MaterialShortenReason::Generated);
    assert!(entry.kept_bytes < entry.original_bytes);
}

#[test]
fn when_the_total_budget_is_tight_generated_material_is_cut_before_normal_material() {
    let mut candidates = Vec::new();
    for index in 0..7 {
        let body = "// @generated\n".to_owned() + &"g".repeat(30_000);
        candidates.push(MaterialCandidate {
            path: format!("gen{index}.rs"),
            content: body.into_bytes(),
            ignored: false,
        });
    }
    let normal_body = "n".repeat(5_000);
    candidates.push(MaterialCandidate {
        path: "src/important.rs".to_owned(),
        content: normal_body.clone().into_bytes(),
        ignored: false,
    });

    let collected = collect_material(candidates);

    assert!(collected.total_bytes <= AI_HELP_MAX_MATERIAL_BYTES + 4_096);
    assert!(
        collected.shortened.iter().any(|entry| entry.reason == MaterialShortenReason::Generated)
    );
    assert!(collected.text.contains(&normal_body));
}
