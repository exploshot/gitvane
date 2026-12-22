use serde_json::{Value, json};
use shared_types::agent_tooling::{
    MAX_PROPOSAL_DRAFT_REF_BYTES, MAX_ROLE_TOOLS, ToolTextCredentialPrefix,
    redact_tool_text_credentials,
};
use shared_types::{
    AgentProposalDraftRef, AgentRunId, AgentRunInput, CliSessionId, GitVaneTool, RoleToolTemplate,
    RunToolGrant, ToolCallInput, ToolCallOutput, ToolCallRecord,
};

const RUN_ID: &str = "0123456789abcdef0123456789abcdef";
const MARKER_CONSTANT_NAMES: &[&str] = &["CREDENTIAL_MARKERS", "CREDENTIAL_FLAG_MARKERS"];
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
        json!({"name": "code_search", "arguments": {"query": "commit graph layout"}}),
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
        json!({"kind": "code_search", "data": {"excerpts": [{"repository": "repo", "blobOid": BASE_OID, "path": "src/lib.rs", "lineRange": {"start": 1, "end": 2}, "source": "local_object", "trust": "untrusted", "text": "fn main() {}", "truncated": false}], "truncated": false, "complete": true}}),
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
    let non_reference_variants = [
        "RepositoryStatus",
        "CommitDiff",
        "CodeGrep",
        "CodeTree",
        "BlobRead",
        "CodeSearch",
        "Rejected",
    ];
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
fn role_templates_require_exact_sets() {
    for (role, extras) in [
        ("author", &["commit_proposal", "team_document_edge"][..]),
        (
            "reviewer",
            &["review_suggestion_draft", "code_grep", "code_tree", "blob_read", "code_search"][..],
        ),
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
