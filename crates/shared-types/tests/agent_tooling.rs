use crate::{
    AgentRole, AgentStreamEvent, CliSessionId, GitVaneTool, LimitSignal, McpServerActivation,
    ModelProvenance, RunToolGrant, RunToolGrantPreview, ToolApprovalScope, ToolCallInput,
    ToolCallOutput, ToolCallRecord,
};
use serde_json::{Value, json};

const RUN_ID: &str = "0123456789abcdef0123456789abcdef";
const ACCOUNT_ID: &str = "01234567-89ab-cdef-0123-456789abcdef";
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn enum_variants(name: &str) -> Vec<String> {
    let syntax = syn::parse_file(include_str!("../src/agent_tooling.rs")).unwrap();
    syntax
        .items
        .into_iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == name => {
                Some(item.variants.into_iter().map(|variant| variant.ident.to_string()).collect())
            }
            _ => None,
        })
        .expect("enum exists")
}

fn grant() -> Value {
    json!({
        "runId": RUN_ID,
        "fence": 1,
        "configurationDigest": DIGEST,
        "approvedTools": ["repository_status", "commit_diff"],
        "expiresAtMs": 1_700_000_000_000_i64
    })
}

fn call_record() -> Value {
    json!({
        "runId": RUN_ID,
        "fence": 1,
        "sequence": 1,
        "server": "gitvane",
        "tool": "commit_diff",
        "decision": "allowed",
        "argumentSha256": DIGEST,
        "resultSha256": null,
        "elapsedMs": 12
    })
}

fn provenance() -> Value {
    json!({
        "runId": RUN_ID,
        "fence": 1,
        "lane": "subscriptionCli",
        "accountId": ACCOUNT_ID,
        "cli": "codex",
        "cliVersion": "1.2.3",
        "modelId": "model-1",
        "mcpProtocolVersion": "2026-07-28"
    })
}

#[test]
fn closed_catalog_counts_precede_policy_set_checks() {
    let tools = enum_variants("GitVaneTool");
    let roles = enum_variants("AgentRole");
    assert_eq!(tools.len(), 5);
    assert_eq!(roles.len(), 3);
    assert_eq!(
        tools,
        [
            "RepositoryStatus",
            "CommitDiff",
            "ReviewSuggestionDraft",
            "CommitProposal",
            "ConflictProposal"
        ]
    );
    assert_eq!(roles, ["Author", "Reviewer", "Conflict"]);
    let wire_names = [
        (GitVaneTool::RepositoryStatus, "repository_status"),
        (GitVaneTool::CommitDiff, "commit_diff"),
        (GitVaneTool::ReviewSuggestionDraft, "review_suggestion_draft"),
        (GitVaneTool::CommitProposal, "commit_proposal"),
        (GitVaneTool::ConflictProposal, "conflict_proposal"),
    ];
    assert_eq!(wire_names.len(), 5);
    for (tool, name) in wire_names {
        assert_eq!(serde_json::to_value(tool).unwrap(), json!(name));
    }
    assert!(serde_json::from_value::<GitVaneTool>(json!("push")).is_err());
    assert_eq!(serde_json::to_value(AgentRole::Reviewer).unwrap(), json!("reviewer"));
    assert_eq!(ToolApprovalScope::default(), ToolApprovalScope::Global);
    assert_eq!(serde_json::to_value(ToolApprovalScope::PerRun).unwrap(), json!("per_run"));
    assert_eq!(
        serde_json::to_value(ToolApprovalScope::PerRepository).unwrap(),
        json!("per_repository")
    );
}

#[test]
fn session_ids_reject_malformed_and_oversized_values() {
    let valid = CliSessionId::new("session_123".to_owned()).unwrap();
    assert_eq!(valid.as_str(), "session_123");
    assert_eq!(serde_json::to_value(&valid).unwrap(), json!("session_123"));
    let invalid = ["", "../escape", "with space", "a\n", "a/b"];
    assert_eq!(invalid.len(), 5);
    for id in invalid {
        assert!(CliSessionId::new(id.to_owned()).is_err());
        assert!(serde_json::from_value::<CliSessionId>(json!(id)).is_err());
    }
    assert!(CliSessionId::new("x".repeat(257)).is_err());
}

#[test]
fn grant_and_audit_fields_reject_bad_ids_digests_and_limits() {
    let valid_grant: RunToolGrant = serde_json::from_value(grant()).unwrap();
    assert_eq!(serde_json::to_value(valid_grant).unwrap(), grant());
    let valid_record: ToolCallRecord = serde_json::from_value(call_record()).unwrap();
    assert_eq!(serde_json::to_value(valid_record).unwrap(), call_record());
    let invalid_grants = [
        ("runId", json!("bad")),
        ("fence", json!(0)),
        ("configurationDigest", json!("bad")),
        ("approvedTools", json!(["commit_diff", "commit_diff"])),
        (
            "approvedTools",
            json!([
                "repository_status",
                "commit_diff",
                "review_suggestion_draft",
                "commit_proposal",
                "conflict_proposal",
                "commit_diff"
            ]),
        ),
        ("expiresAtMs", json!(0)),
    ];
    assert_eq!(invalid_grants.len(), 6);
    for (field, value) in invalid_grants {
        let mut document = grant();
        document[field] = value;
        assert!(serde_json::from_value::<RunToolGrant>(document).is_err());
    }
    let invalid_records = [
        ("sequence", json!(0)),
        ("server", json!("../escape")),
        ("tool", json!("x".repeat(129))),
        ("argumentSha256", json!("not-a-digest")),
        ("resultSha256", json!("not-a-digest")),
        ("elapsedMs", json!(86_400_001)),
    ];
    assert_eq!(invalid_records.len(), 6);
    for (field, value) in invalid_records {
        let mut document = call_record();
        document[field] = value;
        assert!(serde_json::from_value::<ToolCallRecord>(document).is_err());
    }
}

#[test]
fn wire_structs_reject_unknown_fields() {
    let documents = [
        grant(),
        call_record(),
        provenance(),
        json!({"role": "reviewer", "tools": ["repository_status"]}),
        json!({"name": "commit_diff", "arguments": {}}),
        json!({"content": {}, "isError": false}),
        json!({"repositoryIdentity": "directory:1:2", "serverId": "test", "definitionDigest": DIGEST, "active": true, "updatedAtMs": 1}),
        json!({"runId": RUN_ID, "fence": 1, "roleTemplate": {"role": "reviewer", "tools": []}, "policyDecisions": [], "server": "gitvane", "configurationDigest": DIGEST}),
        json!({"kind": "rate", "reset": "absent", "source": "codex"}),
    ];
    assert_eq!(documents.len(), 9);
    let mut unknown: Vec<Value> = documents.to_vec();
    for document in &mut unknown {
        document["apiKey"] = json!("secret");
    }
    assert!(serde_json::from_value::<RunToolGrant>(unknown[0].clone()).is_err());
    assert!(serde_json::from_value::<ToolCallRecord>(unknown[1].clone()).is_err());
    assert!(serde_json::from_value::<ModelProvenance>(unknown[2].clone()).is_err());
    assert!(serde_json::from_value::<crate::RoleToolTemplate>(unknown[3].clone()).is_err());
    assert!(serde_json::from_value::<ToolCallInput>(unknown[4].clone()).is_err());
    assert!(serde_json::from_value::<ToolCallOutput>(unknown[5].clone()).is_err());
    assert!(serde_json::from_value::<McpServerActivation>(unknown[6].clone()).is_err());
    assert!(serde_json::from_value::<RunToolGrantPreview>(unknown[7].clone()).is_err());
    assert!(serde_json::from_value::<LimitSignal>(unknown[8].clone()).is_err());
    assert!(serde_json::from_value::<AgentStreamEvent>(json!({"started": {"modelId": "model-1", "cliVersion": "1.2.3", "sessionId": "session_1", "token": "secret"}})).is_err());
    assert!(serde_json::from_value::<AgentStreamEvent>(json!({"limit": {"kind": "rate", "reset": {"stated": {"atMs": 1, "extra": true}}, "source": "codex"}})).is_err());
}

#[test]
fn tool_payloads_reject_nested_secrets_and_oversized_content() {
    let input =
        ToolCallInput { name: GitVaneTool::CommitDiff, arguments: json!({"path": "src/lib.rs"}) };
    assert_eq!(
        serde_json::from_value::<ToolCallInput>(serde_json::to_value(&input).unwrap()).unwrap(),
        input
    );
    let output = ToolCallOutput { content: json!({"ok": true}), is_error: false };
    assert_eq!(
        serde_json::from_value::<ToolCallOutput>(serde_json::to_value(&output).unwrap()).unwrap(),
        output
    );
    let secret_keys = ["apiKey", "access_token", "Authorization", "nestedCredential", "password"];
    assert_eq!(secret_keys.len(), 5);
    for key in secret_keys {
        let mut secret = input.clone();
        secret.arguments = json!({"nested": {key: "sensitive"}});
        assert!(serde_json::to_value(&secret).is_err());
        assert!(
            serde_json::from_value::<ToolCallInput>(
                json!({"name": "commit_diff", "arguments": secret.arguments})
            )
            .is_err()
        );
        let secret_output = ToolCallOutput { content: json!({key: "sensitive"}), is_error: true };
        assert!(serde_json::to_value(&secret_output).is_err());
    }
    let oversized = ToolCallOutput { content: json!("x".repeat(65_537)), is_error: true };
    assert!(serde_json::to_value(&oversized).is_err());
    assert!(
        serde_json::from_value::<ToolCallOutput>(
            json!({"content": "x".repeat(65_537), "isError": true})
        )
        .is_err()
    );
}

#[test]
fn model_limits_events_activation_and_preview_round_trip() {
    let valid = [
        provenance(),
        json!({"repositoryIdentity": "directory:1:2", "serverId": "test", "definitionDigest": DIGEST, "active": true, "updatedAtMs": 1}),
        json!({"runId": RUN_ID, "fence": 1, "roleTemplate": {"role": "reviewer", "tools": ["commit_diff"]}, "policyDecisions": [{"tool": "commit_diff", "decision": "allowed"}], "server": "gitvane", "configurationDigest": DIGEST}),
        json!({"started": {"modelId": "model-1", "cliVersion": "1.2.3", "sessionId": "session_1"}}),
        json!({"limit": {"kind": "rate", "reset": {"stated": {"atMs": 1_700_000_000_000_i64}}, "source": "codex"}}),
    ];
    assert_eq!(valid.len(), 5);
    assert_eq!(
        serde_json::to_value(serde_json::from_value::<ModelProvenance>(valid[0].clone()).unwrap())
            .unwrap(),
        valid[0]
    );
    assert_eq!(
        serde_json::to_value(
            serde_json::from_value::<McpServerActivation>(valid[1].clone()).unwrap()
        )
        .unwrap(),
        valid[1]
    );
    assert_eq!(
        serde_json::to_value(
            serde_json::from_value::<RunToolGrantPreview>(valid[2].clone()).unwrap()
        )
        .unwrap(),
        valid[2]
    );
    for event in &valid[3..] {
        assert_eq!(
            serde_json::to_value(
                serde_json::from_value::<AgentStreamEvent>(event.clone()).unwrap()
            )
            .unwrap(),
            *event
        );
    }
    let mut invalid_provenance = provenance();
    invalid_provenance["modelId"] = json!("x".repeat(257));
    assert!(serde_json::from_value::<ModelProvenance>(invalid_provenance).is_err());
    assert!(
        serde_json::from_value::<AgentStreamEvent>(
            json!({"limit": {"kind": "rate", "reset": {"stated": {"atMs": 0}}, "source": "codex"}})
        )
        .is_err()
    );
}
