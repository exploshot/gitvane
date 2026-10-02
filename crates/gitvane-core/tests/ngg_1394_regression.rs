use std::sync::atomic::{AtomicUsize, Ordering};

use gitvane_core::review_drafts::{
    apply_review_draft_anchors, plan_review_draft_anchors, validate_review_draft_anchor_resolutions,
};
use providers::contract::time::Clock;
use shared_errors::{Error, Result};
use store::{
    CommitOid, CredentialReference, LocalDirectoryPath, ProviderAccountRecord, ProviderHost,
    ProviderRepositoryRecord, PullRequestRecord, PullRequestState, RecordId, RepositoryRecord,
    ReviewDraftRecord, ReviewDraftState, ReviewDraftVerdict, StoredDeployment, StoredProviderKind,
};

const ORIGIN: &str = "https://github.com";
const HOST: &str = "github.com";
const NOW: i64 = 1_700_000_000;

struct FailingClock {
    calls: AtomicUsize,
}

impl Clock for FailingClock {
    fn unix_seconds(&self) -> Result<i64> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(Error::Validation { reason: "clock unavailable".to_owned() })
    }
}

#[tokio::test]
async fn anchor_reconciliation_without_relocations_does_not_read_the_clock() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let repository = git2::Repository::init(directory.path()).expect("git repository");
    let signature =
        git2::Signature::now("reviewer", "reviewer@example.com").expect("git signature");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("empty tree");
    let tree = repository.find_tree(tree_id).expect("tree");
    let commit_oid = repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit")
        .to_string();

    let sql = store::open_app_sql_store(directory.path()).expect("fixture store");
    let local_repository_id = RecordId::generate().expect("local repository id");
    sql.upsert_repository(RepositoryRecord {
        id: local_repository_id.clone(),
        canonical_git_dir: LocalDirectoryPath::parse(
            directory.path().to_str().expect("fixture path"),
        )
        .expect("local repository path"),
        display_name: "repository".to_owned(),
        last_opened_at: NOW,
        pinned_rank: None,
    })
    .await
    .expect("local repository stored");

    let account_id = RecordId::generate().expect("account id");
    sql.upsert_provider_account(ProviderAccountRecord {
        id: account_id.clone(),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: ProviderHost::parse(HOST).expect("provider host"),
        origin: providers::transport::origin::InstanceOrigin::parse(ORIGIN)
            .expect("provider origin")
            .canonical(),
        remote_account_id: "reviewer".to_owned(),
        credential_reference: CredentialReference::parse("keychain:github.com/reviewer")
            .expect("credential"),
        login: Some("reviewer".to_owned()),
    })
    .await
    .expect("provider account stored");

    let provider_repository_id = RecordId::generate().expect("provider repository id");
    sql.upsert_provider_repository(ProviderRepositoryRecord {
        id: provider_repository_id.clone(),
        provider_account_id: account_id,
        remote_repository_id: "repository".to_owned(),
        display_name: "repository".to_owned(),
        full_path: "reviewer/repository".to_owned(),
    })
    .await
    .expect("provider repository stored");

    let pull_request_id = RecordId::generate().expect("pull request id");
    sql.upsert_pull_request(PullRequestRecord {
        id: pull_request_id.clone(),
        provider_repository_id,
        remote_pull_request_id: "1".to_owned(),
        number: 1,
        title: "Review".to_owned(),
        state: PullRequestState::Open,
        head_oid: CommitOid::parse(&commit_oid).expect("head oid"),
        fetched_at: NOW,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: Default::default(),
    })
    .await
    .expect("pull request stored");

    let draft_id = RecordId::generate().expect("draft id");
    sql.save_review_draft(
        ReviewDraftRecord {
            id: draft_id.clone(),
            pull_request_id,
            local_repository_id,
            worktree_id: None,
            base_oid: CommitOid::parse(&commit_oid).expect("base oid"),
            head_oid: CommitOid::parse(&commit_oid).expect("draft head oid"),
            state: ReviewDraftState::Drafting,
            verdict: ReviewDraftVerdict::Commented,
            body: String::new(),
            updated_at: NOW,
        },
        Vec::new(),
    )
    .await
    .expect("draft stored");

    let plan =
        plan_review_draft_anchors(&sql, draft_id.as_str().to_owned()).await.expect("anchor plan");
    let validated = validate_review_draft_anchor_resolutions(
        directory.path().to_str().expect("fixture path"),
        &commit_oid,
        &commit_oid,
        plan.stale_requests(),
        Vec::new(),
    )
    .expect("anchor resolutions");
    let clock = FailingClock { calls: AtomicUsize::new(0) };

    apply_review_draft_anchors(&sql, plan, validated, &clock)
        .await
        .expect("reconciliation without relocations");

    assert_eq!(clock.calls.load(Ordering::SeqCst), 0);
}
