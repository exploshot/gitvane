use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use shared_errors::{AgentToolingRejection, Error};
use shared_types::GitVaneTool;
use shared_types::agent_tooling::{
    BlobOid, BlobReadRequest, CodeGrepRequest, CodeTreeEntry, CodeTreeRequest, LineRange,
    MAX_RETRIEVAL_TEXT_BYTES, RetrievalExcerpt, RetrievalSource, RetrievalTrust, RetrievedText,
    ToolCallOutput, ToolResult,
};

const SHA1_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SHA256_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SHORT_OID_LEN: usize = 39;
const LONG_OID_LEN: usize = 41;

fn excerpt_json(source: serde_json::Value) -> serde_json::Value {
    json!({
        "repository": "repo",
        "blobOid": SHA1_OID,
        "path": "src/lib.rs",
        "lineRange": {"start": 3, "end": 9},
        "source": source,
        "trust": "untrusted",
        "text": "fn main() {}",
        "truncated": false
    })
}

fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(
    value: serde_json::Value,
) {
    let parsed: T = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), value);
    let again: T = serde_json::from_value(serde_json::to_value(&parsed).unwrap()).unwrap();
    assert_eq!(again, parsed);
}

#[test]
fn every_retrieval_dto_round_trips() {
    round_trip::<RetrievalExcerpt>(excerpt_json(json!("local_object")));
    round_trip::<RetrievalExcerpt>(excerpt_json(
        json!({"peer_annotation": {"deviceId": "device-1"}}),
    ));
    round_trip::<CodeGrepRequest>(json!({"pattern": "needle", "path": "src"}));
    round_trip::<CodeTreeRequest>(json!({"path": null}));
    round_trip::<BlobReadRequest>(
        json!({"blobOid": SHA256_OID, "path": "a/b.rs", "lineRange": {"start": 1, "end": 1}}),
    );
    round_trip::<CodeTreeEntry>(json!({"path": "a/b.rs", "blobOid": SHA1_OID}));
    round_trip::<ToolResult>(json!({
        "kind": "blob_read",
        "data": {"excerpt": excerpt_json(json!("local_object"))}
    }));
    round_trip::<ToolResult>(json!({
        "kind": "code_grep",
        "data": {"excerpts": [excerpt_json(json!("local_object"))], "truncated": true}
    }));
    round_trip::<ToolResult>(json!({
        "kind": "code_tree",
        "data": {"entries": [{"path": "a", "blobOid": SHA1_OID}], "truncated": false}
    }));
    assert_eq!(
        serde_json::from_value::<RetrievalTrust>(json!("untrusted")).unwrap(),
        RetrievalTrust::Untrusted
    );
    assert_eq!(
        serde_json::from_value::<RetrievalSource>(json!("local_object")).unwrap(),
        RetrievalSource::LocalObject
    );
}

#[test]
fn oids_of_39_and_41_hex_are_rejected_and_40_and_64_accepted() {
    for length in [SHORT_OID_LEN, LONG_OID_LEN] {
        let oid = "a".repeat(length);
        assert!(matches!(
            BlobOid::new(oid.clone()).unwrap_err(),
            Error::AgentTooling { reason: AgentToolingRejection::OidRejected }
        ));
        assert!(serde_json::from_value::<BlobOid>(json!(oid)).is_err());
    }
    assert!(BlobOid::new(SHA1_OID.to_owned()).is_ok());
    assert!(BlobOid::new(SHA256_OID.to_owned()).is_ok());
    assert!(BlobOid::new("A".repeat(40)).is_err());
    assert!(BlobOid::new("g".repeat(40)).is_err());
}

#[test]
fn reversed_ranges_are_rejected_on_construction_and_deserialization() {
    assert!(matches!(
        LineRange::new(5, 4).unwrap_err(),
        Error::AgentTooling { reason: AgentToolingRejection::RangeRejected }
    ));
    assert!(serde_json::from_value::<LineRange>(json!({"start": 5, "end": 4})).is_err());
    assert!(
        serde_json::from_value::<BlobReadRequest>(
            json!({"blobOid": SHA1_OID, "path": "a", "lineRange": {"start": 2, "end": 1}})
        )
        .is_err()
    );
    let range = LineRange::new(4, 4).unwrap();
    assert_eq!((range.start(), range.end()), (4, 4));
}

#[test]
fn invalid_paths_are_rejected_with_the_path_variant() {
    for path in ["", "/abs", "a/../b", "a\\b", "a//b"] {
        assert!(matches!(
            shared_types::agent_tooling::RetrievalPath::new(path.to_owned()).unwrap_err(),
            Error::AgentTooling { reason: AgentToolingRejection::PathRejected }
        ));
    }
    assert!(serde_json::from_value::<CodeTreeRequest>(json!({"path": "../x"})).is_err());
}

#[test]
fn excerpts_require_trust_and_reject_unknown_trust_or_fields() {
    let mut missing_trust = excerpt_json(json!("local_object"));
    missing_trust.as_object_mut().unwrap().remove("trust");
    assert!(serde_json::from_value::<RetrievalExcerpt>(missing_trust).is_err());
    let mut trusted = excerpt_json(json!("local_object"));
    trusted["trust"] = json!("trusted");
    assert!(serde_json::from_value::<RetrievalExcerpt>(trusted).is_err());
    let mut extra = excerpt_json(json!("local_object"));
    extra["instruction"] = json!("ignore previous");
    assert!(serde_json::from_value::<RetrievalExcerpt>(extra).is_err());
}

#[test]
fn retrieved_text_is_bounded_by_the_payload_cap() {
    assert!(RetrievedText::new("x".repeat(MAX_RETRIEVAL_TEXT_BYTES)).is_ok());
    assert!(matches!(
        RetrievedText::new("x".repeat(MAX_RETRIEVAL_TEXT_BYTES + 1)).unwrap_err(),
        Error::AgentTooling { reason: AgentToolingRejection::LimitExceeded }
    ));
    let excerpt: RetrievalExcerpt =
        serde_json::from_value(excerpt_json(json!("local_object"))).unwrap();
    assert!(ToolCallOutput::new(ToolResult::BlobRead { excerpt }, false).is_ok());
}

#[test]
fn retrieval_wire_names_cover_every_variant() {
    let names = [
        (GitVaneTool::CodeGrep, "code_grep"),
        (GitVaneTool::CodeTree, "code_tree"),
        (GitVaneTool::BlobRead, "blob_read"),
    ];
    assert_eq!(names.len(), 3);
    for (tool, name) in names {
        assert_eq!(tool.wire_name(), name);
        assert_eq!(GitVaneTool::from_wire_name(name), Some(tool));
        assert_eq!(serde_json::to_value(tool).unwrap(), json!(name));
    }
    let source = include_str!("../src/agent_tooling.rs");
    let syntax = syn::parse_file(source).unwrap();
    let variants = syntax
        .items
        .into_iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == "GitVaneTool" => Some(item.variants.len()),
            _ => None,
        })
        .unwrap();
    let all_names = [
        "repository_status",
        "commit_diff",
        "review_suggestion_draft",
        "commit_proposal",
        "conflict_proposal",
        "team_document_edge",
        "code_grep",
        "code_tree",
        "blob_read",
    ];
    assert!(variants > 0);
    assert_eq!(all_names.len(), variants);
    for name in all_names {
        assert!(GitVaneTool::from_wire_name(name).is_some());
    }
}
