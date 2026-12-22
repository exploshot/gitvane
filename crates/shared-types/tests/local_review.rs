use serde_json::{Value, json};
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
