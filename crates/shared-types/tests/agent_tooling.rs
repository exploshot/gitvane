use serde_json::{Value, json};
use shared_types::agent_tooling::{
    MAX_PROPOSAL_DRAFT_REF_BYTES, MAX_ROLE_TOOLS, MAX_TOOL_PATCH_BYTES, MAX_TOOL_PAYLOAD_BYTES,
    ToolPatch, ToolResult, ToolTextCredentialPrefix, redact_tool_text_credentials,
};
use shared_types::repository_configuration::{McpDecision, McpPolicy, McpPolicyEntry};
use shared_types::{
    AgentProposalDraftRef, AgentRole, AgentRunId, AgentRunInput, AgentStreamEvent, CliSessionId,
    GitVaneTool, LimitSignal, McpServerActivation, ModelProvenance, RoleToolTemplate, RunToolGrant,
    RunToolGrantPreview, ToolApprovalScope, ToolCallInput, ToolCallOutput, ToolCallRecord,
    ToolDecision, ToolGrantPreviewDecision,
};

const RUN_ID: &str = "0123456789abcdef0123456789abcdef";
const MARKER_CONSTANT_NAMES: &[&str] = &["CREDENTIAL_MARKERS", "CREDENTIAL_FLAG_MARKERS"];
const CREDENTIAL_NAMES: &[&str] = &["api-key", "private-key", "session", "bearer"];
const FLAG_FORMS: &[&str] = &["separate", "assignment"];
const BENIGN_NAMES: &[&str] = &["keyboard", "author", "tokenizer"];
const BENIGN_SHORT_NAMES: &[char] = &['q', 'Z'];
const QUOTE_STYLES: &[char] = &['\'', '"', '`'];
const SHORT_FLAG_CASES: &[char] = &['t', 'T'];
const ACCOUNT_ID: &str = "01234567-89ab-cdef-0123-456789abcdef";
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const VALID_FENCE: u64 = 1;
const VALID_EXPIRES_AT_MS: i64 = 1_700_000_000_000;

fn production_credential_markers() -> Vec<String> {
    let syntax = syn::parse_file(include_str!("../src/agent_tooling.rs")).unwrap();
    let constants: Vec<_> = syntax
        .items
        .into_iter()
        .filter_map(|item| match item {
            syn::Item::Const(item)
                if MARKER_CONSTANT_NAMES.contains(&item.ident.to_string().as_str()) =>
            {
                Some(item)
            }
            _ => None,
        })
        .collect();
    assert_eq!(constants.len(), MARKER_CONSTANT_NAMES.len());
    let markers: Vec<_> = constants
        .into_iter()
        .flat_map(|item| {
            let syn::Expr::Reference(reference) = *item.expr else {
                panic!("credential marker reference");
            };
            let syn::Expr::Array(array) = *reference.expr else {
                panic!("credential marker array");
            };
            array.elems.into_iter().map(|element| {
                let syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(value), .. }) = element else {
                    panic!("credential marker string");
                };
                value.value()
            })
        })
        .collect();
    assert!(markers.iter().all(|marker| !marker.is_empty()));
    assert!(markers.len() > MARKER_CONSTANT_NAMES.len());
    markers
}

fn assert_credential_prefix_splits(text: &str) -> usize {
    use shared_types::agent_tooling::{ToolTextCredentialPrefix, tool_text_credential_cut};

    assert!(tool_text_credential_cut(text).is_some(), "credential fixture: {text}");
    assert!(!text.is_empty());
    let mut checked_splits = 0;
    for split in 1..=text.len() {
        let mut prefix = ToolTextCredentialPrefix::default();
        prefix.observe(&text.as_bytes()[..split]);
        assert!(prefix.sensitive(&text.as_bytes()[split..]), "split {split}: {text}");
        prefix.observe(&text.as_bytes()[split..]);
        assert!(prefix.sensitive(b""), "observed split {split}: {text}");
        checked_splits += 1;
    }
    assert!(checked_splits > 0);
    let mut prefix = ToolTextCredentialPrefix::default();
    let mut observed_bytes = 0;
    for byte in text.bytes() {
        prefix.observe(&[byte]);
        observed_bytes += 1;
    }
    assert!(observed_bytes > 0);
    assert!(prefix.sensitive(b""), "bytewise fixture: {text}");
    checked_splits
}

#[test]
fn credential_prefix_decodes_every_production_marker_at_every_escape_split() {
    for marker in production_credential_markers() {
        let escaped: String = marker
            .to_ascii_lowercase()
            .chars()
            .map(|character| format!(r"\u{:04x}", u32::from(character)))
            .collect();
        assert_credential_prefix_splits(&format!("--{escaped}=opaque123"));
    }
}

#[test]
fn credential_prefix_preserves_literal_and_malformed_escape_detection() {
    let cases = [
        r"\token=opaque123",
        r"\\token=opaque123",
        r"\u0074oken=opaque123",
        r"\uD800\u0074oken=opaque123",
        r"\uD83D\uDE00\u0074oken=opaque123",
        r"\qtoken=opaque123",
        r"\u00token=opaque123",
        r"--\u0074 opaque123",
    ];
    let mut checked = 0;
    let mut checked_splits = 0;
    for text in cases {
        checked_splits += assert_credential_prefix_splits(text);
        checked += 1;
    }
    assert_eq!(checked, cases.len());
    assert!(checked > 0);
    assert!(checked_splits > 0);
}

#[test]
fn credential_prefix_retains_decoded_markers_across_long_ignored_separators() {
    use shared_types::agent_tooling::{MAX_TOOL_TEXT_BYTES, ToolTextCredentialPrefix};

    let separators = "_".repeat(MAX_TOOL_TEXT_BYTES);
    let text = format!(r"\u0074{separators}\u006fken=opaque123");
    let mut prefix = ToolTextCredentialPrefix::default();
    prefix.observe(text.as_bytes());
    assert!(prefix.sensitive(b""));
    prefix.observe(&vec![b'x'; MAX_TOOL_TEXT_BYTES]);
    assert!(prefix.sensitive(b"opaque123"));
    prefix.observe(b"\nordinary output");
    assert!(!prefix.sensitive(b""));
}

#[test]
fn credential_prefix_resets_only_on_actual_newlines() {
    use shared_types::agent_tooling::ToolTextCredentialPrefix;

    let cases = [r"\u0074\noken=opaque123", r"\u0074\u000aoken=opaque123"];
    let mut checked = 0;
    let mut checked_splits = 0;
    for text in cases {
        checked_splits += assert_credential_prefix_splits(text);
        checked += 1;
    }
    assert_eq!(checked, cases.len());
    assert!(checked > 0);
    assert!(checked_splits > 0);
    let mut prefix = ToolTextCredentialPrefix::default();
    prefix.observe(br"\u0074");
    prefix.observe(b"\noken=opaque123");
    assert!(!prefix.sensitive(b""));
    prefix.observe(b"\n");
    prefix.observe(br"\u00");
    prefix.observe(b"\n74oken=opaque123");
    assert!(!prefix.sensitive(b""));
    prefix.observe(b"\ntoken=opaque123");
    assert!(prefix.sensitive(b""));
    prefix.observe(b"\nordinary output");
    assert!(!prefix.sensitive(b""));
}

#[test]
fn credential_prefix_preserves_benign_prefixes() {
    use shared_types::agent_tooling::ToolTextCredentialPrefix;

    let cases = ["build failed", "/worktree/src/main.rs", "alpha", "plain text 12345"];
    let mut checked = 0;
    let mut checked_prefixes = 0;
    for text in cases {
        let mut prefix = ToolTextCredentialPrefix::default();
        let mut checked_bytes = 0;
        for byte in text.bytes() {
            prefix.observe(&[byte]);
            assert!(!prefix.sensitive(b""), "benign prefix of {text}");
            checked_bytes += 1;
        }
        assert!(checked_bytes > 0, "empty benign fixture");
        checked_prefixes += checked_bytes;
        checked += 1;
    }
    assert_eq!(checked, cases.len());
    assert!(checked_prefixes > 0);
}

fn reviewer_template() -> Value {
    json!({"role": "reviewer", "tools": ["repository_status", "commit_diff", "review_suggestion_draft", "code_grep", "code_tree", "blob_read"]})
}

fn preview() -> Value {
    json!({"runId": RUN_ID, "fence": 1, "roleTemplate": reviewer_template(), "policyDecisions": [{"tool": "commit_diff", "decision": "allowed"}], "server": "gitvane", "configurationDigest": DIGEST})
}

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

#[test]
fn gitvane_tool_wire_names_are_canonical_and_strict() {
    let tools = [
        (GitVaneTool::RepositoryStatus, "repository_status"),
        (GitVaneTool::CommitDiff, "commit_diff"),
        (GitVaneTool::ReviewSuggestionDraft, "review_suggestion_draft"),
        (GitVaneTool::CommitProposal, "commit_proposal"),
        (GitVaneTool::ConflictProposal, "conflict_proposal"),
        (GitVaneTool::TeamDocumentEdge, "team_document_edge"),
        (GitVaneTool::CodeGrep, "code_grep"),
        (GitVaneTool::CodeTree, "code_tree"),
        (GitVaneTool::BlobRead, "blob_read"),
    ];
    let variants = enum_variants("GitVaneTool");
    assert!(!variants.is_empty());
    assert_eq!(variants.len(), tools.len());
    for (tool, name) in tools {
        assert_eq!(tool.wire_name(), name);
        assert_eq!(GitVaneTool::from_wire_name(name), Some(tool));
    }
    assert_eq!(GitVaneTool::from_wire_name("repository_status_extra"), None);
}

#[test]
fn tool_call_inputs_identify_every_tool() {
    let cases = [
        (json!({"name": "repository_status", "arguments": {}}), GitVaneTool::RepositoryStatus),
        (
            json!({"name": "commit_diff", "arguments": {"path": "src/lib.rs"}}),
            GitVaneTool::CommitDiff,
        ),
        (
            json!({"name": "review_suggestion_draft", "arguments": {"path": "src/lib.rs", "expectedBaseOid": BASE_OID, "body": "suggestion"}}),
            GitVaneTool::ReviewSuggestionDraft,
        ),
        (
            json!({"name": "commit_proposal", "arguments": {"expectedBaseOid": BASE_OID, "message": "message"}}),
            GitVaneTool::CommitProposal,
        ),
        (
            json!({"name": "conflict_proposal", "arguments": {"path": "src/lib.rs", "expectedBaseOid": BASE_OID, "resolution": "resolved"}}),
            GitVaneTool::ConflictProposal,
        ),
        (
            json!({"name": "team_document_edge", "arguments": {"document": "plan", "from": "a", "to": "b", "edit": "link"}}),
            GitVaneTool::TeamDocumentEdge,
        ),
        (
            json!({"name": "code_grep", "arguments": {"pattern": "needle", "path": null}}),
            GitVaneTool::CodeGrep,
        ),
        (json!({"name": "code_tree", "arguments": {"path": "src"}}), GitVaneTool::CodeTree),
        (
            json!({"name": "blob_read", "arguments": {"blobOid": BASE_OID, "path": "src/lib.rs", "lineRange": {"start": 1, "end": 2}}}),
            GitVaneTool::BlobRead,
        ),
    ];
    let variants = enum_variants("ToolCallInput");
    assert!(!variants.is_empty());
    assert_eq!(variants.len(), cases.len());
    for (wire, expected) in cases {
        let input: ToolCallInput = serde_json::from_value(wire).unwrap();
        assert_eq!(input.tool(), expected);
    }
}

#[test]
fn mcp_policy_accepts_every_canonical_tool_name_and_rejects_unknown_names() {
    let tools = [
        GitVaneTool::RepositoryStatus,
        GitVaneTool::CommitDiff,
        GitVaneTool::ReviewSuggestionDraft,
        GitVaneTool::CommitProposal,
        GitVaneTool::ConflictProposal,
        GitVaneTool::TeamDocumentEdge,
        GitVaneTool::CodeGrep,
        GitVaneTool::CodeTree,
        GitVaneTool::BlobRead,
    ];
    let variants = enum_variants("GitVaneTool");
    assert!(!variants.is_empty());
    assert_eq!(variants.len(), tools.len());
    let policy = McpPolicy {
        default_decision: McpDecision::Deny,
        entries: tools
            .iter()
            .map(|tool| McpPolicyEntry {
                server: "gitvane".to_owned(),
                tool: tool.wire_name().to_owned(),
                decision: McpDecision::Allow,
            })
            .collect(),
    };
    for tool in tools {
        assert!(policy.permits("gitvane", tool.wire_name()));
    }
    assert!(!policy.permits("gitvane", "unknown_tool"));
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
    let expected_tools = [
        "RepositoryStatus",
        "CommitDiff",
        "ReviewSuggestionDraft",
        "CommitProposal",
        "ConflictProposal",
        "TeamDocumentEdge",
        "CodeGrep",
        "CodeTree",
        "BlobRead",
    ];
    let expected_roles = ["Author", "Reviewer", "Conflict"];
    assert_eq!(tools.len(), expected_tools.len());
    assert_eq!(roles.len(), expected_roles.len());
    assert_eq!(tools, expected_tools);
    assert_eq!(roles, expected_roles);
    let wire_names = [
        (GitVaneTool::RepositoryStatus, "repository_status"),
        (GitVaneTool::CommitDiff, "commit_diff"),
        (GitVaneTool::ReviewSuggestionDraft, "review_suggestion_draft"),
        (GitVaneTool::CommitProposal, "commit_proposal"),
        (GitVaneTool::ConflictProposal, "conflict_proposal"),
        (GitVaneTool::TeamDocumentEdge, "team_document_edge"),
        (GitVaneTool::CodeGrep, "code_grep"),
        (GitVaneTool::CodeTree, "code_tree"),
        (GitVaneTool::BlobRead, "blob_read"),
    ];
    assert_eq!(wire_names.len(), tools.len());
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
    assert!(
        RunToolGrant::new(
            AgentRunId::try_from(RUN_ID.to_owned()).unwrap(),
            VALID_FENCE,
            DIGEST.to_owned(),
            vec![GitVaneTool::CommitDiff; MAX_ROLE_TOOLS + 1],
            VALID_EXPIRES_AT_MS,
        )
        .is_err()
    );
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
        reviewer_template(),
        json!({"name": "commit_diff", "arguments": {"path": "src/lib.rs"}}),
        json!({"content": {"kind": "repository_status", "data": {"clean": true}}, "isError": false}),
        json!({"repositoryIdentity": "directory:1:2", "serverId": "test", "definitionDigest": DIGEST, "active": true, "updatedAtMs": 1}),
        preview(),
        json!({"kind": "rate", "reset": "absent", "source": "codex"}),
    ];
    let mut unknown: Vec<Value> = documents.to_vec();
    for document in &mut unknown {
        document["apiKey"] = json!("secret");
    }
    assert!(serde_json::from_value::<RunToolGrant>(unknown[0].clone()).is_err());
    assert!(serde_json::from_value::<ToolCallRecord>(unknown[1].clone()).is_err());
    assert!(serde_json::from_value::<ModelProvenance>(unknown[2].clone()).is_err());
    assert!(serde_json::from_value::<RoleToolTemplate>(unknown[3].clone()).is_err());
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
    let inputs = [
        json!({"name": "repository_status", "arguments": {}}),
        json!({"name": "commit_diff", "arguments": {"path": "src/lib.rs"}}),
        json!({"name": "review_suggestion_draft", "arguments": {"path": "src/lib.rs", "expectedBaseOid": BASE_OID, "body": "suggestion"}}),
        json!({"name": "commit_proposal", "arguments": {"expectedBaseOid": BASE_OID, "message": "message"}}),
        json!({"name": "conflict_proposal", "arguments": {"path": "src/lib.rs", "expectedBaseOid": BASE_OID, "resolution": "resolved"}}),
        json!({"name": "team_document_edge", "arguments": {"document": "plan", "from": "a", "to": "b", "edit": "link"}}),
        json!({"name": "code_grep", "arguments": {"pattern": "needle", "path": null}}),
        json!({"name": "code_tree", "arguments": {"path": "src"}}),
        json!({"name": "blob_read", "arguments": {"blobOid": BASE_OID, "path": "src/lib.rs", "lineRange": {"start": 1, "end": 2}}}),
    ];
    assert_eq!(inputs.len(), enum_variants("ToolCallInput").len());
    for mut input in inputs {
        let parsed: ToolCallInput = serde_json::from_value(input.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), input);
        input["arguments"]["value"] = json!("secret");
        assert!(serde_json::from_value::<ToolCallInput>(input).is_err());
    }
    let outputs = [
        json!({"kind": "repository_status", "data": {"clean": true}}),
        json!({"kind": "commit_diff", "data": {"patch": "diff"}}),
        json!({"kind": "review_suggestion_draft", "data": {"draftId": "draft", "preview": {"path": "src/lib.rs", "expectedBaseOid": BASE_OID, "body": "suggestion"}}}),
        json!({"kind": "commit_proposal", "data": {"proposalId": "proposal", "preview": {"expectedBaseOid": BASE_OID, "message": "message"}}}),
        json!({"kind": "conflict_proposal", "data": {"proposalId": "proposal", "preview": {"path": "src/lib.rs", "expectedBaseOid": BASE_OID, "resolution": "resolved"}}}),
        json!({"kind": "team_document_edge", "data": {"proposalId": "proposal", "preview": {"document": "doc", "from": "a", "to": "b", "edit": "link"}}}),
        json!({"kind": "code_grep", "data": {"excerpts": [{"repository": "repo", "blobOid": BASE_OID, "path": "src/lib.rs", "lineRange": {"start": 1, "end": 2}, "source": "local_object", "trust": "untrusted", "text": "fn main() {}", "truncated": false}], "truncated": false}}),
        json!({"kind": "code_tree", "data": {"entries": [{"path": "src", "blobOid": BASE_OID}], "truncated": false}}),
        json!({"kind": "blob_read", "data": {"excerpt": {"repository": "repo", "blobOid": BASE_OID, "path": "src/lib.rs", "lineRange": {"start": 1, "end": 2}, "source": "local_object", "trust": "untrusted", "text": "fn main() {}", "truncated": false}}}),
        json!({"kind": "rejected", "data": {"reason": "denied"}}),
    ];
    assert_eq!(outputs.len(), enum_variants("ToolResult").len());
    for content in outputs {
        let output = json!({"content": content, "isError": false});
        let parsed: ToolCallOutput = serde_json::from_value(output.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), output);
        for key in ["value", "token", "nested"] {
            let mut secret = output.clone();
            secret["content"]["data"][key] = json!("secret");
            assert!(serde_json::from_value::<ToolCallOutput>(secret).is_err());
        }
    }
    let oversized = json!({"content": {"kind": "commit_diff", "data": {"patch": "x".repeat(shared_types::agent_tooling::MAX_TOOL_PATCH_BYTES + 1)}}, "isError": false});
    assert!(serde_json::from_str::<ToolCallOutput>(&oversized.to_string()).is_err());
    let oversized_input = json!({"name": "review_suggestion_draft", "arguments": {"path": "src/lib.rs", "expectedBaseOid": BASE_OID, "body": "x".repeat(shared_types::agent_tooling::MAX_TOOL_TEXT_BYTES + 1)}});
    assert!(serde_json::from_str::<ToolCallInput>(&oversized_input.to_string()).is_err());
}

#[test]
fn cookie_headers_are_rejected_in_tool_wire_text() {
    fn assert_rejected(header: &str) {
        let input = json!({"name": "commit_proposal", "arguments": {"expectedBaseOid": BASE_OID, "message": header}});
        assert!(serde_json::from_value::<ToolCallInput>(input).is_err());
        let output =
            json!({"content": {"kind": "rejected", "data": {"reason": header}}, "isError": true});
        assert!(serde_json::from_value::<ToolCallOutput>(output).is_err());
    }
    assert_rejected("Cookie: session=abc");
    assert_rejected("Set-Cookie: session=abc");
}

#[test]
fn discarded_credential_prefix_preserves_detection_across_padding_and_chunks() {
    let padding = "x".repeat(shared_types::agent_tooling::MAX_TOOL_IDENTIFIER_BYTES);
    let cases = [
        ("--token=opaque", true),
        ("abc-tx", true),
        ("thread_id=opaque", true),
        ("--private-key-file=opaque", true),
        ("t h r e a d _ i d=opaque", true),
        ("ordinary diagnostic", false),
    ];
    let mut splits_checked = 0;
    for (text, expected) in cases {
        let source = format!("{padding}{text}{padding}");
        for split in 1..=source.len() {
            let mut prefix = ToolTextCredentialPrefix::default();
            prefix.observe(&source.as_bytes()[..split]);
            assert_eq!(prefix.sensitive(&source.as_bytes()[split..]), expected, "{text}: {split}");
            prefix.observe(&source.as_bytes()[split..]);
            assert_eq!(prefix.sensitive(b""), expected, "discarded {text}: {split}");
            prefix.observe(b"\n");
            assert!(!prefix.sensitive(b"ordinary diagnostic\n--token=opaque"));
            splits_checked += 1;
        }
    }
    assert!(splits_checked > padding.len());
}

#[test]
fn credential_flag_spellings_are_classified_on_run_and_tool_wires() {
    const AUDITED_CREDENTIAL_NAMES: usize = 11;
    const QUOTE_STYLES: &[char] = &['\'', '"', '`'];
    const VALUE_FORMS: usize = 3;
    const BENIGN_PREFIXES: usize = 4;
    let cases = [
        ("run --authorization=secret-value", false),
        ("run --AUTHORIZATION secret-value", false),
        ("run --apikey secret-value", false),
        ("run --api_key=secret-value", false),
        ("run --access_token secret-value", false),
        ("run --client_secret=secret-value", false),
        ("run --private_key secret-value", false),
        ("run --passphrase=secret-value", false),
        ("run --pat secret-value", false),
        ("run --jwt=secret-value", false),
        ("run --cert secret-value", false),
        ("run --pem=secret-value", false),
        ("run --api.key secret-value", false),
        ("run --client/secret=secret-value", false),
        ("run '--api-key' secret-value", false),
        ("run '--api-key=secret-value'", false),
        ("run '--api-key'=secret-value", false),
        ("run \"--api-key\" secret-value", false),
        ("run \"--api-key=secret-value\"", false),
        ("run \"--api-key\"=secret-value", false),
        ("run `--api-key` secret-value", false),
        ("run `--api-key=secret-value`", false),
        ("run `--api-key`=secret-value", false),
        ("run --author Alice", true),
        ("run --author=Alice", true),
        ("run '--author' Alice", true),
        ("run \"--author=Alice\"", true),
        ("run `--author` Alice", true),
        ("run --authority-mode=host", true),
        ("run --keyboard=layout", true),
        ("run --tokenizer=model", true),
        ("run --path=src/lib.rs", true),
        ("run path=src/lib.rs", true),
        ("run --pattern=main", true),
        ("run --jwtcodec=plain", true),
        ("base-tail\nhead-tail", true),
        ("stderr-before-exit", true),
        ("- plan-from-a-failed-run", true),
        (r#"[{"content":"head-tail\nbase-tail\n"}]"#, true),
        ("run -t opaque123", false),
        ("run \"-t\" opaque123", false),
        ("run;--token opaque123", false),
        ("run,--token opaque123", false),
        ("abc-t=opaque123", false),
        (r#"warning \u002d\u002dtoken opaque123"#, false),
        (r#"warning {"command":"--token opaque123", malformed"#, false),
        (r#"warning {"command":"\u002dt opaque123", malformed"#, false),
        ("head-tail", true),
        ("base-tail", true),
        ("worktree-temp/fixture.txt", true),
        ("/tmp/-temporary/fixture.txt", true),
        ("C:\\fixture\\-temporary.txt", true),
        ("foo,--token opaque123", false),
        ("abc-t: opaque123", false),
    ];
    assert!(
        cases.len()
            >= AUDITED_CREDENTIAL_NAMES + QUOTE_STYLES.len() * VALUE_FORMS + BENIGN_PREFIXES
    );
    let mut checked = 0;
    for (text, accepted) in cases {
        let run = json!({"instructions": text, "contextRefs": []});
        assert_eq!(serde_json::from_value::<AgentRunInput>(run).is_ok(), accepted, "{text}");
        let tool = json!({"name": "commit_proposal", "arguments": {"expectedBaseOid": BASE_OID, "message": text}});
        assert_eq!(serde_json::from_value::<ToolCallInput>(tool).is_ok(), accepted, "{text}");
        checked += 1;
        let output =
            json!({"content": {"kind": "rejected", "data": {"reason": text}}, "isError": true});
        assert_eq!(serde_json::from_value::<ToolCallOutput>(output).is_ok(), accepted, "{text}");
        let redacted = shared_types::agent_tooling::redact_tool_text_credentials(text);
        if accepted {
            assert_eq!(redacted, text);
        } else {
            assert_ne!(redacted, text);
            assert!(shared_types::agent_runtime::BoundedText::new(redacted).is_ok());
        }
    }
    assert_eq!(checked, cases.len());
    assert!(checked >= AUDITED_CREDENTIAL_NAMES);
}

#[test]
fn quoted_and_compound_credential_flags_are_rejected_on_tool_wires() {
    let cases = [
        "run \"--access-token\" secret-value",
        "run '--client-secret=x'",
        "run `--api-key` secret-value",
        "run \"--access-token\"=secret-value",
        "run --oauth-access-token secret-value",
        "run --client-secret-file=secret-value",
    ];
    assert!(cases.len() >= CREDENTIAL_NAMES.len());
    for text in cases {
        let input = json!({"name": "commit_proposal", "arguments": {"expectedBaseOid": BASE_OID, "message": text}});
        assert!(serde_json::from_value::<ToolCallInput>(input).is_err());
        let output =
            json!({"content": {"kind": "rejected", "data": {"reason": text}}, "isError": true});
        assert!(serde_json::from_value::<ToolCallOutput>(output).is_err());
    }
}

#[test]
fn segmented_credential_flags_and_benign_prefixes_on_tool_wires() {
    let rejected = [
        "run --api-key-file=secret-value",
        "run --private-key-file secret-value",
        "run --API-Key=secret-value",
        "run --Token secret-value",
        "run -- --access_token_file=secret-value",
        "run -- --private_key_file secret-value",
        "run --session-id secret-value",
        "run --bearer-mode=secret-value",
    ];
    assert!(rejected.len() >= CREDENTIAL_NAMES.len() * FLAG_FORMS.len());
    for text in rejected {
        let input = json!({"name": "commit_proposal", "arguments": {"expectedBaseOid": BASE_OID, "message": text}});
        assert!(serde_json::from_value::<ToolCallInput>(input).is_err());
        let output =
            json!({"content": {"kind": "rejected", "data": {"reason": text}}, "isError": true});
        assert!(serde_json::from_value::<ToolCallOutput>(output).is_err());
    }

    let benign = [
        "run --keyboard=layout",
        "run --author Alice",
        "run '--author=Alice'",
        "run --tokenizer=model",
        "run -- --keyboard layout",
    ];
    assert!(benign.len() >= BENIGN_NAMES.len());
    for text in benign {
        let input = json!({"name": "commit_proposal", "arguments": {"expectedBaseOid": BASE_OID, "message": text}});
        assert!(serde_json::from_value::<ToolCallInput>(input).is_ok());
        let output =
            json!({"content": {"kind": "rejected", "data": {"reason": text}}, "isError": true});
        assert!(serde_json::from_value::<ToolCallOutput>(output).is_ok());
    }
}

#[test]
fn attached_short_credential_values_are_rejected_on_tool_wires() {
    let rejected = ["run -tx", "run -Tx", "run \"-tx\"", "run '-Tx'", "run `-tx`", "run -t'x'"];
    assert!(rejected.len() >= QUOTE_STYLES.len() * SHORT_FLAG_CASES.len());
    for text in rejected {
        let input = json!({"name": "commit_proposal", "arguments": {"expectedBaseOid": BASE_OID, "message": text}});
        assert!(serde_json::from_value::<ToolCallInput>(input).is_err());
        let output =
            json!({"content": {"kind": "rejected", "data": {"reason": text}}, "isError": true});
        assert!(serde_json::from_value::<ToolCallOutput>(output).is_err());
    }

    let benign = ["run -qx", "run -Zx", "run '-qx'"];
    assert!(benign.len() >= BENIGN_SHORT_NAMES.len());
    for text in benign {
        let input = json!({"name": "commit_proposal", "arguments": {"expectedBaseOid": BASE_OID, "message": text}});
        assert!(serde_json::from_value::<ToolCallInput>(input).is_ok());
        let output =
            json!({"content": {"kind": "rejected", "data": {"reason": text}}, "isError": true});
        assert!(serde_json::from_value::<ToolCallOutput>(output).is_ok());
    }
}

#[test]
fn hyphenated_text_preserves_run_and_tool_wire_content() {
    let cases = [
        "contained-task",
        "base-tail",
        "run --author-name Alice",
        "run --tokenizer=model",
        "é-task",
        "value_-tail",
        r#"{"patch":"-base-tail\n+next-tail\n"}"#,
    ];
    let mut checked = 0;
    for text in cases {
        let run = json!({"instructions": text, "contextRefs": []});
        let parsed: AgentRunInput = serde_json::from_value(run).expect(text);
        assert_eq!(parsed.instructions().as_str(), text);
        let input = json!({"name": "commit_proposal", "arguments": {"expectedBaseOid": BASE_OID, "message": text}});
        assert!(serde_json::from_value::<ToolCallInput>(input).is_ok(), "{text}");
        let output =
            json!({"content": {"kind": "rejected", "data": {"reason": text}}, "isError": true});
        assert!(serde_json::from_value::<ToolCallOutput>(output).is_ok(), "{text}");
        assert_eq!(redact_tool_text_credentials(text), text);
        checked += 1;
    }
    assert!(checked > 0);
}

#[test]
fn delimited_credential_flags_remain_rejected_on_run_and_tool_wires() {
    let cases = [
        "run;--token=secret-value",
        "run|--api-key=secret-value",
        "run&&-tsecret-value",
        "run('--client-secret=secret-value')",
        "run `--private-key=secret-value`",
        r"run\u0020--access-token=secret-value",
        r"run \x74oken=secret-value",
        "run --client-secret-file=secret-value",
    ];
    let mut checked = 0;
    for text in cases {
        let run = json!({"instructions": text, "contextRefs": []});
        assert!(serde_json::from_value::<AgentRunInput>(run).is_err(), "{text}");
        let input = json!({"name": "commit_proposal", "arguments": {"expectedBaseOid": BASE_OID, "message": text}});
        assert!(serde_json::from_value::<ToolCallInput>(input).is_err(), "{text}");
        let output =
            json!({"content": {"kind": "rejected", "data": {"reason": text}}, "isError": true});
        assert!(serde_json::from_value::<ToolCallOutput>(output).is_err(), "{text}");
        assert!(!redact_tool_text_credentials(text).contains("secret-value"));
        checked += 1;
    }
    assert!(checked > 0);
    assert_eq!(
        redact_tool_text_credentials(r"error: C:\repo\src\lib.rs failed; token=abc"),
        r"error: C:\repo\src\lib.rs failed; [redacted]"
    );
}

#[test]
fn escaped_patch_wire_payload_is_bounded() {
    const JSON_NEWLINE_BYTES: usize = 2;
    const PATCH_HEAD: &str = "x";
    let patch_text = |newlines: usize| format!("{PATCH_HEAD}{}", "\n".repeat(newlines));
    let mut wire = json!({"content": {"kind": "commit_diff", "data": {"patch": PATCH_HEAD}}, "isError": false});
    let fixed_bytes = wire.to_string().len();
    let fitting_newlines = (MAX_TOOL_PAYLOAD_BYTES - fixed_bytes) / JSON_NEWLINE_BYTES;
    assert!(fitting_newlines > 0);
    assert!(patch_text(fitting_newlines + 1).len() <= MAX_TOOL_PATCH_BYTES);
    wire["content"]["data"]["patch"] = json!(patch_text(fitting_newlines));
    assert!(wire.to_string().len() <= MAX_TOOL_PAYLOAD_BYTES);
    assert!(serde_json::from_str::<ToolCallOutput>(&wire.to_string()).is_ok());
    wire["content"]["data"]["patch"] = json!(patch_text(fitting_newlines + 1));
    assert!(wire.to_string().len() > MAX_TOOL_PAYLOAD_BYTES);
    assert!(serde_json::from_str::<ToolCallOutput>(&wire.to_string()).is_err());
    assert!(serde_json::from_value::<ToolCallOutput>(wire).is_err());
    let patch = ToolPatch::new(patch_text(fitting_newlines + 1)).unwrap();
    assert!(ToolCallOutput::new(ToolResult::CommitDiff { patch }, false).is_err());
}

#[test]
fn proposal_and_draft_result_ids_reject_non_reference_text() {
    let valid_id = "a_Z-09";
    let valid = AgentProposalDraftRef::new(valid_id.to_owned()).unwrap();
    assert_eq!(serde_json::to_value(&valid).unwrap(), json!(valid_id));
    assert_eq!(serde_json::from_value::<AgentProposalDraftRef>(json!(valid_id)).unwrap(), valid);
    let invalid_ids = [
        "../draft".to_owned(),
        "draft.value".to_owned(),
        "draft/value".to_owned(),
        "".to_owned(),
        "x".repeat(MAX_PROPOSAL_DRAFT_REF_BYTES + 1),
    ];
    let variants = [
        (
            "review_suggestion_draft",
            "draftId",
            json!({"path": "src/lib.rs", "expectedBaseOid": BASE_OID, "body": "suggestion"}),
        ),
        (
            "commit_proposal",
            "proposalId",
            json!({"expectedBaseOid": BASE_OID, "message": "message"}),
        ),
        (
            "conflict_proposal",
            "proposalId",
            json!({"path": "src/lib.rs", "expectedBaseOid": BASE_OID, "resolution": "resolved"}),
        ),
        (
            "team_document_edge",
            "proposalId",
            json!({"document": "doc", "from": "a", "to": "b", "edit": "link"}),
        ),
    ];
    let non_reference_variants =
        ["RepositoryStatus", "CommitDiff", "CodeGrep", "CodeTree", "BlobRead", "Rejected"];
    assert_eq!(variants.len() + non_reference_variants.len(), enum_variants("ToolResult").len());
    let mut rejected = 0;
    for (kind, field, preview) in variants {
        let mut wire =
            json!({"content": {"kind": kind, "data": {"preview": preview}}, "isError": false});
        wire["content"]["data"][field] = json!(valid_id);
        let parsed: ToolCallOutput = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), wire);
        for invalid_id in &invalid_ids {
            wire["content"]["data"][field] = json!(invalid_id);
            assert!(serde_json::from_value::<ToolCallOutput>(wire.clone()).is_err());
            assert!(AgentProposalDraftRef::new(invalid_id.clone()).is_err());
            rejected += 1;
        }
    }
    assert!(rejected > 0);
}

#[test]
fn payload_wire_types_do_not_deserialize_unbounded_json_trees() {
    let syntax = syn::parse_file(include_str!("../src/agent_tooling.rs")).unwrap();
    let input = syntax
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == "ToolCallInput" => Some(item),
            _ => None,
        })
        .expect("tool input exists");
    let expected_inputs = [
        ("RepositoryStatus", "RepositoryStatusRequest"),
        ("CommitDiff", "CommitDiffRequest"),
        ("ReviewSuggestionDraft", "ReviewSuggestionDraftRequest"),
        ("CommitProposal", "CommitProposalRequest"),
        ("ConflictProposal", "ConflictProposalRequest"),
        ("TeamDocumentEdge", "TeamDocumentEdgeRequest"),
        ("CodeGrep", "CodeGrepRequest"),
        ("CodeTree", "CodeTreeRequest"),
        ("BlobRead", "BlobReadRequest"),
    ];
    assert_eq!(input.variants.len(), expected_inputs.len());
    for (variant, (name, payload)) in input.variants.iter().zip(expected_inputs) {
        assert_eq!(variant.ident, name);
        let syn::Fields::Unnamed(fields) = &variant.fields else {
            panic!("{name} requires one typed payload");
        };
        assert_eq!(fields.unnamed.len(), 1);
        assert!(
            matches!(&fields.unnamed[0].ty, syn::Type::Path(path) if path.path.is_ident(payload))
        );
    }
    let output = syntax.items.iter().find_map(|item| match item {
        syn::Item::Struct(item) if item.ident == "ToolCallOutput" => Some(item),
        _ => None,
    });
    let content = output
        .expect("tool output exists")
        .fields
        .iter()
        .find(|field| field.ident.as_ref().is_some_and(|ident| ident == "content"))
        .expect("content field exists");
    assert!(matches!(&content.ty, syn::Type::Path(path) if path.path.is_ident("ToolResult")));
}

#[test]
fn metadata_and_tool_lists_reject_oversized_wire_values() {
    let oversized_identifier =
        "x".repeat(shared_types::agent_tooling::MAX_TOOL_IDENTIFIER_BYTES + 1);
    let oversized_identity =
        "x".repeat(shared_types::agent_tooling::MAX_REPOSITORY_IDENTITY_BYTES + 1);
    let oversized_model = "x".repeat(shared_types::agent_tooling::MAX_MODEL_FIELD_BYTES + 1);
    let oversized_session = "x".repeat(shared_types::agent_tooling::MAX_CLI_SESSION_ID_BYTES + 1);
    let oversized_digest = "a".repeat(shared_types::agent_tooling::TOOL_DIGEST_HEX_BYTES + 1);
    let mut record = call_record();
    record["server"] = json!(oversized_identifier);
    assert!(serde_json::from_str::<ToolCallRecord>(&record.to_string()).is_err());
    let mut activation = json!({"repositoryIdentity": "directory:1:2", "serverId": "test", "definitionDigest": DIGEST, "active": true, "updatedAtMs": 1});
    activation["repositoryIdentity"] = json!(oversized_identity);
    assert!(serde_json::from_str::<McpServerActivation>(&activation.to_string()).is_err());
    let mut model = provenance();
    model["modelId"] = json!(oversized_model);
    assert!(serde_json::from_str::<ModelProvenance>(&model.to_string()).is_err());
    let event = json!({"started": {"modelId": "model-1", "cliVersion": "1.2.3", "sessionId": oversized_session}});
    assert!(serde_json::from_str::<AgentStreamEvent>(&event.to_string()).is_err());
    record = call_record();
    record["resultSha256"] = json!(oversized_digest);
    assert!(serde_json::from_str::<ToolCallRecord>(&record.to_string()).is_err());
    let mut tools = grant();
    tools["approvedTools"] = json!([
        "repository_status",
        "commit_diff",
        "review_suggestion_draft",
        "commit_proposal",
        "conflict_proposal",
        "code_grep",
        "code_tree"
    ]);
    assert_eq!(tools["approvedTools"].as_array().unwrap().len(), MAX_ROLE_TOOLS + 1);
    assert!(serde_json::from_str::<RunToolGrant>(&tools.to_string()).is_err());
}

#[test]
fn model_limits_events_activation_and_preview_round_trip() {
    let valid = [
        provenance(),
        json!({"repositoryIdentity": "directory:1:2", "serverId": "test", "definitionDigest": DIGEST, "active": true, "updatedAtMs": 1}),
        preview(),
        json!({"started": {"modelId": "model-1", "cliVersion": "1.2.3", "sessionId": "session_1"}}),
        json!({"limit": {"kind": "rate", "reset": {"stated": {"atMs": 1_700_000_000_000_i64}}, "source": "codex"}}),
    ];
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

#[test]
fn role_templates_require_exact_sets() {
    for (role, extras) in [
        ("author", &["commit_proposal", "team_document_edge"][..]),
        ("reviewer", &["review_suggestion_draft", "code_grep", "code_tree", "blob_read"][..]),
        ("conflict", &["conflict_proposal"][..]),
    ] {
        let third = extras[0];
        let mut tools = vec!["repository_status", "commit_diff"];
        tools.extend_from_slice(extras);
        let valid = json!({"role": role, "tools": tools});
        assert!(serde_json::from_value::<RoleToolTemplate>(valid.clone()).is_ok());
        let mut missing = valid.clone();
        missing["tools"] = json!(["repository_status", "commit_diff"]);
        assert!(serde_json::from_value::<RoleToolTemplate>(missing).is_err());
        let mut duplicate = valid.clone();
        duplicate["tools"] = json!(["repository_status", "commit_diff", third, third]);
        assert!(serde_json::from_value::<RoleToolTemplate>(duplicate).is_err());
    }
    assert!(serde_json::from_value::<RoleToolTemplate>(json!({"role": "reviewer", "tools": ["repository_status", "commit_diff", "commit_proposal"]})).is_err());
}

#[test]
fn denied_decision_rejects_unknown_nested_fields() {
    let mut invalid = call_record();
    invalid["decision"] = json!({"denied": {"source": "role", "value": "secret"}});
    assert!(serde_json::from_value::<ToolCallRecord>(invalid).is_err());
    let mut valid = call_record();
    valid["decision"] = json!({"denied": {"source": "role"}});
    assert!(serde_json::from_value::<ToolCallRecord>(valid).is_ok());
}

#[test]
fn policy_decision_sets_reject_duplicates_and_oversized_sequences() {
    let decision =
        ToolGrantPreviewDecision { tool: GitVaneTool::CommitDiff, decision: ToolDecision::Allowed };
    assert!(
        RunToolGrantPreview::new(
            AgentRunId::try_from(RUN_ID.to_owned()).unwrap(),
            VALID_FENCE,
            RoleToolTemplate::new(AgentRole::Reviewer),
            vec![decision; MAX_ROLE_TOOLS + 1],
            "gitvane".to_owned(),
            DIGEST.to_owned(),
        )
        .is_err()
    );
    let mut duplicate = preview();
    duplicate["policyDecisions"] = json!([
        {"tool": "commit_diff", "decision": "allowed"},
        {"tool": "commit_diff", "decision": {"denied": {"source": "role"}}}
    ]);
    assert!(serde_json::from_value::<RunToolGrantPreview>(duplicate).is_err());
    let mut oversized = preview();
    oversized["policyDecisions"] = json!([
        {"tool": "repository_status", "decision": "allowed"},
        {"tool": "commit_diff", "decision": "allowed"},
        {"tool": "review_suggestion_draft", "decision": "allowed"},
        {"tool": "commit_proposal", "decision": "allowed"},
        {"tool": "conflict_proposal", "decision": "allowed"},
        {"tool": "commit_diff", "decision": "allowed"}
    ]);
    assert!(serde_json::from_value::<RunToolGrantPreview>(oversized).is_err());
}

#[test]
fn integration_harness_registers_agent_tooling_tests() {
    assert!(include_str!("shared-types/main.rs").contains("mod agent_tooling;"));
    assert!(!include_str!("../src/lib.rs").contains("mod agent_tooling_tests;"));
}

#[test]
fn credential_prefix_marks_every_backslash_prefix_sensitive() {
    use shared_types::agent_tooling::ToolTextCredentialPrefix;

    let cases = [r"\u0061lpha", r"\uD800xplain", r"\u00", r#"{"msg":"\\u0074oken="#];
    let mut checked = 0;
    for text in cases {
        let mut prefix = ToolTextCredentialPrefix::default();
        prefix.observe(text.as_bytes());
        assert!(prefix.sensitive(b"S3CR3TVALUE\"}"), "{text}");
        prefix.observe(b"\n");
        assert!(!prefix.sensitive(b"S3CR3TVALUE"), "reset after {text}");
        checked += 1;
    }
    assert_eq!(checked, cases.len());
}
