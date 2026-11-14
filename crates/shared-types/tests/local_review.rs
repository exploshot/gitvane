use serde_json::{Value, json};
use shared_errors::microvm::ResidueKind;
use shared_errors::{MicroVmSessionId, TeardownResidue};
use shared_types::LocalCheckStatus;
use shared_types::local_review::{LocalReviewUnreadableCause as Cause, *};
use shared_types::{DiffContext, DiffFile, DiffFileStatus, DiffTarget};

const CHECK_SESSION_ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CHECK_SUCCESS_EXIT: i32 = 0;
const CHECK_RESIDUE_FLOOR: usize = 1;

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
            reason: LocalPullRequestReadRefusal::Corrupt { cause: Cause::Manifest },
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
            reason: LocalPullRequestAdvanceRefusal::Corrupt { cause: Cause::Manifest },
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
        ("read", json!({"kind":"Corrupt","data":{"cause":"manifest"}})),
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
                assert!(
                    serde_json::from_value::<LocalPullRequestReadRefusal>(unknown_tag).is_err()
                );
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

#[test]
fn diff_outcomes_round_trip_and_preserve_authoritative_record() {
    let diff = LocalPullRequestDiff {
        record: record(LocalPullRequestState::Open),
        files: vec![DiffFile {
            context: Some(DiffContext {
                id: "exact-tree-pair".into(),
                target: DiffTarget::TreeToTree { old_sha: "base".into(), new_sha: "head".into() },
                old_path_bytes: None,
                new_path_bytes: None,
                old_line_count: 1,
                new_line_count: 1,
            }),
            context_unavailable_reason: None,
            old_path: Some("file.txt".into()),
            new_path: Some("file.txt".into()),
            status: DiffFileStatus::Modified,
            binary: false,
            old_blob: None,
            new_blob: None,
            hunks: vec![],
        }],
    };
    for value in [
        ReadLocalPullRequestDiffOutcome::Found { diff },
        ReadLocalPullRequestDiffOutcome::Refused {
            reason: LocalPullRequestDiffRefusal::Changed {
                expected_revision_oid: rev("expected"),
                observed_revision_oid: Some(rev("observed")),
            },
        },
        ReadLocalPullRequestDiffOutcome::Refused { reason: LocalPullRequestDiffRefusal::Missing },
        ReadLocalPullRequestDiffOutcome::Refused {
            reason: LocalPullRequestDiffRefusal::Corrupt { cause: Cause::Manifest },
        },
    ] {
        let json = serde_json::to_value(&value).expect("serialize diff outcome");
        let restored: ReadLocalPullRequestDiffOutcome =
            serde_json::from_value(json.clone()).expect("deserialize diff outcome");
        assert_eq!(serde_json::to_value(restored).expect("re-serialize diff outcome"), json);
    }
}

#[test]
fn diff_wire_variants_reject_unknown_tags_and_fields() {
    let found = json!({
        "kind": "Found",
        "data": {
            "diff": {
                "record": serde_json::to_value(record(LocalPullRequestState::Open))
                    .expect("serialize record"),
                "files": [],
            },
        },
    });
    let mut unknown_outcome = found.clone();
    unknown_outcome["kind"] = Value::String("Unknown".into());
    assert!(serde_json::from_value::<ReadLocalPullRequestDiffOutcome>(unknown_outcome).is_err());
    let mut extra_found = found.clone();
    extra_found["data"]["unexpected"] = Value::Bool(true);
    assert!(serde_json::from_value::<ReadLocalPullRequestDiffOutcome>(extra_found).is_err());
    let mut extra_diff = found;
    extra_diff["data"]["diff"]["unexpected"] = Value::Bool(true);
    assert!(serde_json::from_value::<ReadLocalPullRequestDiffOutcome>(extra_diff).is_err());

    let refusals = [
        json!({"kind":"Changed","data":{"expected_revision_oid":"expected","observed_revision_oid":"observed"}}),
        json!({"kind":"Missing"}),
        json!({"kind":"Corrupt","data":{"cause":"manifest"}}),
    ];
    assert!(!refusals.is_empty());
    for refusal in refusals {
        let mut unknown = refusal.clone();
        unknown["kind"] = Value::String("Unknown".into());
        assert!(serde_json::from_value::<LocalPullRequestDiffRefusal>(unknown).is_err());
        let invalid_payload = if refusal["kind"] == "Missing" {
            json!({"kind":"Missing","data":{"unexpected":true}})
        } else {
            let mut value = refusal.clone();
            value["data"]["unexpected"] = Value::Bool(true);
            value
        };
        assert!(serde_json::from_value::<LocalPullRequestDiffRefusal>(invalid_payload).is_err());
        let mut refused = json!({"kind":"Refused","data":{"reason":refusal}});
        refused["data"]["unexpected"] = Value::Bool(true);
        assert!(serde_json::from_value::<ReadLocalPullRequestDiffOutcome>(refused).is_err());
    }
}

#[test]
fn local_review_ipc_graph_is_exported() {
    fn exported<T: specta::Type>() {}
    exported::<LocalRepositoryIdentity>();
    exported::<LocalPullRequestId>();
    exported::<LocalCommitOid>();
    exported::<LocalPullRequestRevisionOid>();
    exported::<LocalPullRequestRecord>();
    exported::<LocalPullRequestState>();
    exported::<LocalPullRequestSource>();
    exported::<CreateLocalPullRequestRequest>();
    exported::<AdvanceLocalPullRequestHeadRequest>();
    exported::<OpenLocalPullRequestRequest>();
    exported::<ListLocalPullRequestsRequest>();
    exported::<ReadLocalPullRequestDiffRequest>();
    exported::<LocalPullRequestProjection>();
    exported::<LocalPullRequestCreateOutcome>();
    exported::<LocalPullRequestOpenOutcome>();
    exported::<LocalPullRequestListOutcome>();
    exported::<LocalPullRequestAdvanceOutcome>();
    exported::<LocalPullRequestCreateRefusal>();
    exported::<LocalPullRequestAdvanceRefusal>();
    exported::<LocalPullRequestReadRefusal>();
    exported::<LocalPullRequestDiff>();
    exported::<ReadLocalPullRequestDiffOutcome>();
    exported::<LocalPullRequestDiffRefusal>();
}

#[test]
fn unavailable_local_check_status_has_a_typed_wire_payload() {
    let status = LocalCheckStatus::Unavailable { reason: "manifest missing".to_owned() };
    let value = round_trip(status);
    assert_eq!(value, json!({"kind":"Unavailable","data":{"reason":"manifest missing"}}));
}

#[test]
fn teardown_failed_local_check_preserves_success_and_typed_residue_on_wire() {
    let status = LocalCheckStatus::TeardownFailed {
        exit_code: CHECK_SUCCESS_EXIT,
        session_id: MicroVmSessionId::try_from(CHECK_SESSION_ID.to_owned()).expect("session id"),
        residue: vec![TeardownResidue {
            kind: ResidueKind::VmProcess,
            identifier: CHECK_SESSION_ID.to_owned(),
        }],
    };
    let value = round_trip(status);
    let residue = value["data"]["residue"].as_array().expect("typed residue array");
    assert!(residue.len() >= CHECK_RESIDUE_FLOOR);
    assert_eq!(
        value,
        json!({
            "kind": "TeardownFailed",
            "data": {
                "exitCode": CHECK_SUCCESS_EXIT,
                "sessionId": CHECK_SESSION_ID,
                "residue": [{ "kind": "vmProcess", "identifier": CHECK_SESSION_ID }],
            },
        })
    );
}
