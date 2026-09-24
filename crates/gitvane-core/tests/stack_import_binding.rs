use git_engine::StackImportPlan;
use gitvane_core::stack_import_binding::{
    bind_import_hints, validate_import_preview_hints, StackImportProviderObservation,
};
use providers::contract::dto::{BranchAnchor, ChangeRequest, ChangeRequestState};
use providers::contract::identity::RemoteRepositoryId;
use providers::contract::time::Timestamp;
use shared_types::provider::ProviderKind;
use shared_types::{
    ForeignStackTool, Stack, StackEdge, StackForeignSnapshot, StackId, StackImportBindingHint,
    StackImportPreview, StackImportRecord, StackNode, StackProvenance, STACK_SCHEMA_VERSION,
};

const BRANCH: &str = "feature/import";
const TRUNK: &str = "main";
const HEAD: &str = "1234567890abcdef1234567890abcdef12345678";
const REMOTE_ID: &str = "42";
const ACCOUNT_ID: &str = "account-1";
const REQUEST_NUMBER: u64 = 17;
const TIMESTAMP: i64 = 1_700_000_000;

fn snapshot() -> StackForeignSnapshot {
    StackForeignSnapshot {
        tool: ForeignStackTool::GhStack,
        location: "fixture".to_string(),
        detected_format: "gh-stack-json".to_string(),
        detected_version: "1".to_string(),
        digest: "fixture-digest".to_string(),
    }
}

fn hint() -> StackImportBindingHint {
    StackImportBindingHint {
        branch_name: BRANCH.to_string(),
        change_request_number: REQUEST_NUMBER,
    }
}

fn plan() -> StackImportPlan {
    let record = StackImportRecord { snapshot: snapshot(), imported_at_unix_ms: TIMESTAMP };
    StackImportPlan {
        record: record.clone(),
        imported_stacks: vec![Stack {
            id: StackId::new("imported-fixture".to_string()),
            repository_identity: "fixture-repository".to_string(),
            trunk_branch: TRUNK.to_string(),
            schema_version: STACK_SCHEMA_VERSION,
            provenance: StackProvenance::Imported { record },
            nodes: vec![StackNode {
                branch_name: BRANCH.to_string(),
                tip_oid: HEAD.to_string(),
                provider_binding: None,
            }],
            edges: vec![StackEdge {
                child_branch: BRANCH.to_string(),
                parent_branch: TRUNK.to_string(),
                fork_oid: HEAD.to_string(),
                primary: true,
            }],
            native_chain_overrides: Vec::new(),
            frozen_branches: Vec::new(),
        }],
        rewritten_existing_stacks: Vec::new(),
        emptied_existing_stack_ids: Vec::new(),
    }
}

fn request() -> ChangeRequest {
    let time = Timestamp::from_epoch_seconds(TIMESTAMP).unwrap();
    ChangeRequest {
        id: "request-17".to_string(),
        number: REQUEST_NUMBER,
        title: "fixture".to_string(),
        body: String::new(),
        state: ChangeRequestState::Open,
        draft: false,
        author: "fixture".to_string(),
        source: BranchAnchor {
            repository_id: Some(RemoteRepositoryId::new(REMOTE_ID).unwrap()),
            full_path: None,
            ref_name: BRANCH.to_string(),
            commit_oid: Some(HEAD.to_string()),
        },
        target: BranchAnchor {
            repository_id: Some(RemoteRepositoryId::new(REMOTE_ID).unwrap()),
            full_path: None,
            ref_name: TRUNK.to_string(),
            commit_oid: None,
        },
        from_fork: false,
        head_oid: HEAD.to_string(),
        base_oid: None,
        web_url: "https://github.com/example/repo/pull/17".to_string(),
        created_at: time.clone(),
        updated_at: time,
    }
}

fn observation(request: ChangeRequest) -> StackImportProviderObservation {
    StackImportProviderObservation {
        provider: ProviderKind::GitHub,
        account_id: ACCOUNT_ID.to_string(),
        remote_repository_id: REMOTE_ID.to_string(),
        request,
    }
}

#[test]
fn verified_provider_request_binds_imported_node() {
    let mut plan = plan();
    let unresolved = bind_import_hints(&mut plan, &[hint()], &[observation(request())]);
    assert_eq!(plan.imported_stacks.len(), 1);
    assert_eq!(plan.imported_stacks[0].nodes.len(), 1);
    assert_eq!(unresolved.len(), 0);
    let binding = plan.imported_stacks[0].nodes[0].provider_binding.as_ref().unwrap();
    assert_eq!(binding.account_id, ACCOUNT_ID);
    assert_eq!(binding.remote_repository_id, REMOTE_ID);
    assert_eq!(binding.change_request_number, REQUEST_NUMBER);
    assert_eq!(binding.last_seen_head_oid, HEAD);
    assert_eq!(binding.target_branch, TRUNK);
}

#[test]
fn mismatched_or_ambiguous_requests_remain_unverified() {
    let mut wrong_number = request();
    wrong_number.number += 1;
    let mut wrong_branch = request();
    wrong_branch.source.ref_name = "someone-else".to_string();
    let mut wrong_head = request();
    wrong_head.head_oid = "abcdef1234567890abcdef1234567890abcdef12".to_string();
    let mut wrong_source_head = request();
    wrong_source_head.source.commit_oid =
        Some("abcdef1234567890abcdef1234567890abcdef12".to_string());
    let mut wrong_target = request();
    wrong_target.target.ref_name = "another-base".to_string();
    let mut wrong_source = request();
    wrong_source.source.repository_id = Some(RemoteRepositoryId::new("99").unwrap());
    let mut wrong_repository = request();
    wrong_repository.target.repository_id = Some(RemoteRepositoryId::new("99").unwrap());
    let cases = vec![
        vec![],
        vec![observation(wrong_number)],
        vec![observation(wrong_branch)],
        vec![observation(wrong_head)],
        vec![observation(wrong_source_head)],
        vec![observation(wrong_target)],
        vec![observation(wrong_source)],
        vec![observation(wrong_repository)],
        vec![observation(request()), observation(request())],
    ];
    assert!(cases.len() > 1);
    for observations in cases {
        let mut plan = plan();
        let unresolved = bind_import_hints(&mut plan, &[hint()], &observations);
        assert_eq!(plan.imported_stacks.len(), 1);
        assert_eq!(plan.imported_stacks[0].nodes.len(), 1);
        assert_eq!(unresolved, vec![hint()]);
        assert!(plan.imported_stacks[0].nodes[0].provider_binding.is_none());
    }
}

#[test]
fn preview_hints_must_name_an_imported_node() {
    let plan = plan();
    let preview = StackImportPreview {
        snapshot: snapshot(),
        stacks: plan.imported_stacks,
        unimportable: Vec::new(),
        membership_choices: Vec::new(),
        binding_hints: vec![hint()],
        frozen_branches: Vec::new(),
    };
    assert_eq!(preview.stacks.len(), 1);
    assert_eq!(preview.binding_hints.len(), 1);
    assert!(validate_import_preview_hints(ForeignStackTool::GhStack, &preview).is_ok());
    let mut invalid = preview.clone();
    invalid.binding_hints[0].branch_name = "missing".to_string();
    assert!(validate_import_preview_hints(ForeignStackTool::GhStack, &invalid).is_err());
    assert!(validate_import_preview_hints(ForeignStackTool::Graphite, &preview).is_err());
}
