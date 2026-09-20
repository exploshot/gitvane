use serde_json::{json, Value};
use shared_types::local_review::*;

fn oid(value: &str) -> LocalCommitOid {
    LocalCommitOid::new(value)
}
fn rev(value: &str) -> LocalPullRequestRevisionOid {
    LocalPullRequestRevisionOid::new(value)
}
fn record(state: LocalPullRequestState) -> LocalPullRequestRecord {
    LocalPullRequestRecord {
        repository_identity: LocalRepositoryIdentity::new("repo"),
        id: LocalPullRequestId::new("pr"),
        title: "title".into(),
        state,
        base_oid: oid("base"),
        head_oid: oid("head"),
        revision: 7,
        revision_oid: rev("revision"),
    }
}
fn round_trip<T>(value: T) -> Value
where
    T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let json = serde_json::to_value(&value).expect("serialize");
    assert_eq!(serde_json::from_value::<T>(json.clone()).expect("deserialize"), value);
    json
}

#[test]
fn requests_records_and_sources_round_trip_every_payload() {
    assert_eq!(round_trip(record(LocalPullRequestState::Open))["state"], "open");
    assert_eq!(round_trip(record(LocalPullRequestState::Closed))["state"], "closed");
    round_trip(LocalPullRequestSource::Commit { oid: oid("commit") });
    round_trip(LocalPullRequestSource::Branch { name: "topic".into() });
    round_trip(CreateLocalPullRequestRequest {
        repository_path: "/tmp/repo".into(),
        id: LocalPullRequestId::new("pr"),
        title: "title".into(),
        base: LocalPullRequestSource::Commit { oid: oid("base") },
        head: LocalPullRequestSource::Branch { name: "topic".into() },
    });
    round_trip(AdvanceLocalPullRequestHeadRequest {
        repository_path: "/tmp/repo".into(),
        id: LocalPullRequestId::new("pr"),
        expected_revision_oid: rev("expected"),
        head: LocalPullRequestSource::Commit { oid: oid("head") },
    });
    round_trip(OpenLocalPullRequestRequest {
        repository_path: "/tmp/repo".into(),
        id: LocalPullRequestId::new("pr"),
    });
    round_trip(ListLocalPullRequestsRequest { repository_path: "/tmp/repo".into() });
    round_trip(ReadLocalPullRequestDiffRequest {
        repository_path: "/tmp/repo".into(),
        id: LocalPullRequestId::new("pr"),
        expected_revision_oid: rev("expected"),
    });
}

#[test]
fn every_projection_outcome_and_refusal_variant_round_trips() {
    round_trip(LocalPullRequestProjection::Current);
    round_trip(LocalPullRequestProjection::RebuildPending {
        authoritative_revision_oid: rev("authoritative"),
    });
    for value in [
        LocalPullRequestCreateOutcome::Created {
            record: record(LocalPullRequestState::Open),
            projection: LocalPullRequestProjection::Current,
        },
        LocalPullRequestCreateOutcome::Refused {
            reason: LocalPullRequestCreateRefusal::AlreadyExists { observed_revision_oid: None },
        },
        LocalPullRequestCreateOutcome::Refused { reason: LocalPullRequestCreateRefusal::Busy },
    ] {
        round_trip(value);
    }
    for value in [
        LocalPullRequestOpenOutcome::Found { record: record(LocalPullRequestState::Closed) },
        LocalPullRequestOpenOutcome::Missing,
        LocalPullRequestOpenOutcome::Refused {
            reason: LocalPullRequestReadRefusal::Corrupt { cause: "bad".into() },
        },
    ] {
        round_trip(value);
    }
    for value in [
        LocalPullRequestListOutcome::Listed { records: vec![record(LocalPullRequestState::Open)] },
        LocalPullRequestListOutcome::Refused {
            reason: LocalPullRequestReadRefusal::NamespaceLimit { observed_at_least: 9, max: 8 },
        },
    ] {
        round_trip(value);
    }
    for value in [
        LocalPullRequestAdvanceOutcome::Advanced {
            record: record(LocalPullRequestState::Open),
            projection: LocalPullRequestProjection::Current,
        },
        LocalPullRequestAdvanceOutcome::Refused {
            reason: LocalPullRequestAdvanceRefusal::Changed {
                expected_revision_oid: rev("expected"),
                observed_revision_oid: None,
            },
        },
        LocalPullRequestAdvanceOutcome::Refused { reason: LocalPullRequestAdvanceRefusal::Busy },
        LocalPullRequestAdvanceOutcome::Refused { reason: LocalPullRequestAdvanceRefusal::Missing },
        LocalPullRequestAdvanceOutcome::Refused {
            reason: LocalPullRequestAdvanceRefusal::Corrupt { cause: "bad".into() },
        },
    ] {
        round_trip(value);
    }
}

#[test]
fn closed_structs_reject_unknown_fields() {
    let cases = [
        ("open", json!({"repository_path":"/tmp/repo","id":"pr","unexpected":true})),
        ("list", json!({"repository_path":"/tmp/repo","unexpected":true})),
        (
            "diff",
            json!({"repository_path":"/tmp/repo","id":"pr","expected_revision_oid":"v","unexpected":true}),
        ),
        (
            "create",
            json!({"repository_path":"/tmp/repo","id":"pr","title":"t","base":{"kind":"Commit","data":{"oid":"b"}},"head":{"kind":"Branch","data":{"name":"h"}},"unexpected":true}),
        ),
        (
            "advance",
            json!({"repository_path":"/tmp/repo","id":"pr","expected_revision_oid":"v","head":{"kind":"Commit","data":{"oid":"h"}},"unexpected":true}),
        ),
        (
            "record",
            json!({"repository_identity":"r","id":"p","title":"t","state":"open","base_oid":"b","head_oid":"h","revision":1,"revision_oid":"v","unexpected":true}),
        ),
    ];
    assert!(!cases.is_empty());
    for (name, value) in cases {
        let rejected = match name {
            "open" => serde_json::from_value::<OpenLocalPullRequestRequest>(value).is_err(),
            "list" => serde_json::from_value::<ListLocalPullRequestsRequest>(value).is_err(),
            "diff" => serde_json::from_value::<ReadLocalPullRequestDiffRequest>(value).is_err(),
            "create" => serde_json::from_value::<CreateLocalPullRequestRequest>(value).is_err(),
            "advance" => {
                serde_json::from_value::<AdvanceLocalPullRequestHeadRequest>(value).is_err()
            }
            _ => serde_json::from_value::<LocalPullRequestRecord>(value).is_err(),
        };
        assert!(rejected, "{name} accepted an unknown field");
    }
}

#[test]
fn tagged_variants_reject_unknown_tags_and_payload_fields() {
    let cases = [
        ("source", json!({"kind":"Commit","data":{"oid":"x"}})),
        ("projection", json!({"kind":"RebuildPending","data":{"authoritative_revision_oid":"x"}})),
        ("create", json!({"kind":"AlreadyExists","data":{"observed_revision_oid":null}})),
        (
            "advance",
            json!({"kind":"Changed","data":{"expected_revision_oid":"x","observed_revision_oid":null}}),
        ),
        ("read", json!({"kind":"Corrupt","data":{"cause":"x"}})),
    ];
    assert!(!cases.is_empty());
    for (name, value) in cases {
        let mut unknown_tag = value.clone();
        unknown_tag["kind"] = Value::String("Unknown".into());
        let mut extra = value;
        extra["data"]["unexpected"] = Value::Bool(true);
        match name {
            "source" => {
                assert!(serde_json::from_value::<LocalPullRequestSource>(unknown_tag).is_err());
                assert!(serde_json::from_value::<LocalPullRequestSource>(extra).is_err());
            }
            "projection" => {
                assert!(serde_json::from_value::<LocalPullRequestProjection>(unknown_tag).is_err());
                assert!(serde_json::from_value::<LocalPullRequestProjection>(extra).is_err());
            }
            "create" => {
                assert!(
                    serde_json::from_value::<LocalPullRequestCreateRefusal>(unknown_tag).is_err()
                );
                assert!(serde_json::from_value::<LocalPullRequestCreateRefusal>(extra).is_err());
            }
            "advance" => {
                assert!(
                    serde_json::from_value::<LocalPullRequestAdvanceRefusal>(unknown_tag).is_err()
                );
                assert!(serde_json::from_value::<LocalPullRequestAdvanceRefusal>(extra).is_err());
            }
            _ => {
                assert!(serde_json::from_value::<LocalPullRequestReadRefusal>(unknown_tag).is_err());
                assert!(serde_json::from_value::<LocalPullRequestReadRefusal>(extra).is_err());
            }
        }
    }
}

#[test]
fn outcome_unions_reject_unknown_tags_and_payload_fields() {
    let values = [
        (
            "create",
            json!({"kind":"Created","data":{"record":serde_json::to_value(record(LocalPullRequestState::Open)).unwrap(),"projection":{"kind":"Current"}}}),
        ),
        (
            "open",
            json!({"kind":"Found","data":{"record":serde_json::to_value(record(LocalPullRequestState::Open)).unwrap()}}),
        ),
        ("list", json!({"kind":"Listed","data":{"records":[]}})),
        (
            "advance",
            json!({"kind":"Advanced","data":{"record":serde_json::to_value(record(LocalPullRequestState::Open)).unwrap(),"projection":{"kind":"Current"}}}),
        ),
    ];
    assert!(!values.is_empty());
    for (name, value) in values {
        let mut unknown = value.clone();
        unknown["kind"] = Value::String("Unknown".into());
        let mut extra = value;
        extra["data"]["unexpected"] = Value::Bool(true);
        match name {
            "create" => {
                assert!(serde_json::from_value::<LocalPullRequestCreateOutcome>(unknown).is_err());
                assert!(serde_json::from_value::<LocalPullRequestCreateOutcome>(extra).is_err());
            }
            "open" => {
                assert!(serde_json::from_value::<LocalPullRequestOpenOutcome>(unknown).is_err());
                assert!(serde_json::from_value::<LocalPullRequestOpenOutcome>(extra).is_err());
            }
            "list" => {
                assert!(serde_json::from_value::<LocalPullRequestListOutcome>(unknown).is_err());
                assert!(serde_json::from_value::<LocalPullRequestListOutcome>(extra).is_err());
            }
            _ => {
                assert!(serde_json::from_value::<LocalPullRequestAdvanceOutcome>(unknown).is_err());
                assert!(serde_json::from_value::<LocalPullRequestAdvanceOutcome>(extra).is_err());
            }
        }
    }
}

#[test]
fn opaque_ids_reject_non_string_wire_values() {
    let bad_values =
        [Value::Null, Value::Bool(true), Value::Number(1.into()), json!([]), json!({})];
    assert!(!bad_values.is_empty());
    for bad in bad_values {
        let value = json!({"repository_identity":bad,"id":"p","title":"t","state":"open","base_oid":"b","head_oid":"h","revision":1,"revision_oid":"v"});
        assert!(serde_json::from_value::<LocalPullRequestRecord>(value).is_err());
    }
}
