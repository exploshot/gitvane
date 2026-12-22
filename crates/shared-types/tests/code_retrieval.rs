use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use shared_errors::{AgentToolingRejection, Error};
use shared_types::agent_tooling::{
    BlobReadRequest, CodeGrepRequest, CodeTreeEntry, CodeTreeRequest, RetrievalExcerpt,
    RetrievalSource, RetrievalTrust, ToolResult,
};

const SHA1_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SHA256_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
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
