use shared_types::provider::ProviderKind;
use shared_types::review_marks::{ReviewMark, ReviewMarkRequest, ReviewMarkSet};
use shared_types::{ReviewAnalysisScope, ReviewNodeId, WorkspaceReview};

const HEAD: &str = "1111111111111111111111111111111111111111";
const NODE: &str = "node-a";

#[test]
fn review_mark_contract_uses_camel_case_and_preserves_head_identity() {
    let scope = ReviewAnalysisScope {
        provider_kind: ProviderKind::GitHub,
        provider_account_id: "account".to_owned(),
        provider_repository_id: "repository".to_owned(),
        pull_request_id: "pull".to_owned(),
        base_oid: HEAD.to_owned(),
        head_oid: HEAD.to_owned(),
    };
    let node_id = ReviewNodeId::File { file_id: NODE.to_owned() };
    let request = ReviewMarkRequest {
        review: WorkspaceReview {
            connection_id: "connection".to_owned(),
            remote_id: "remote".to_owned(),
            full_path: "owner/repo".to_owned(),
            number: 1,
        },
        scope,
        node_id: node_id.clone(),
    };
    let encoded = serde_json::to_value(&request).expect("encode request");
    assert_eq!(encoded["nodeId"]["fileId"], NODE);
    assert_eq!(encoded["scope"]["headOid"], HEAD);
    assert_eq!(serde_json::from_value::<ReviewMarkRequest>(encoded).expect("decode"), request);
    let marks = ReviewMarkSet {
        current: vec![ReviewMark { head_oid: HEAD.to_owned(), node_id, content_anchor: None }],
        older_head: Vec::new(),
    };
    let encoded = serde_json::to_value(&marks).expect("encode marks");
    assert_eq!(encoded["current"].as_array().expect("current marks").len(), 1);
    assert!(encoded.get("olderHead").is_some());
    assert_eq!(serde_json::from_value::<ReviewMarkSet>(encoded).expect("decode"), marks);
}
