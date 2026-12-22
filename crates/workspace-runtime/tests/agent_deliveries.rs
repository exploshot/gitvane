use git_fixtures::commit_blobs;
use git2::{Oid, Repository};
use store::{
    CommitOid, CredentialReference, LocalDirectoryPath, ProviderAccountRecord, ProviderHost,
    ProviderRepositoryRecord, PullRequestFacts, PullRequestRecord, PullRequestState, RecordId,
    RepositoryProviderLinkOutcome, RepositoryRecord, SqlStore, StoredAgentRunDelivery,
    StoredDeliveredCommits, StoredDeployment, StoredProviderKind,
};
use workspace_runtime::agent_deliveries::settle_linked_deliveries;
use workspace_runtime::multiplan::now_ms;

fn commit(repository: &Repository, parent: Option<Oid>, content: &str) -> Oid {
    commit_blobs(repository, None, parent, &[("file.txt", content)], content)
}

fn delivery(repository: &str, run: &str, base: Oid, head: Oid) -> StoredAgentRunDelivery {
    StoredAgentRunDelivery {
        run_id: run.to_owned(),
        repository_id: repository.to_owned(),
        local_pull_request_id: format!("local-{run}"),
        delivered_at_ms: now_ms().expect("clock"),
        commits: Some(StoredDeliveredCommits {
            base_oid: base.to_string(),
            head_oid: head.to_string(),
        }),
        local_merge: None,
        pull_request: None,
    }
}

fn pull_request(repository: &RecordId, number: i32, base: Oid, head: Oid) -> PullRequestRecord {
    let now = now_ms().expect("clock") / 1_000;
    PullRequestRecord {
        id: RecordId::generate().expect("id"),
        provider_repository_id: repository.clone(),
        remote_pull_request_id: number.to_string(),
        number,
        title: format!("PR {number}"),
        state: PullRequestState::Open,
        head_oid: CommitOid::parse(&head.to_string()).expect("head"),
        fetched_at: now,
        base_oid: Some(CommitOid::parse(&base.to_string()).expect("base")),
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: Some(now),
        facts: PullRequestFacts::default(),
        display: Default::default(),
    }
}

async fn linked(store: &SqlStore, git_dir: &str) -> RecordId {
    let account = RecordId::generate().expect("id");
    store
        .upsert_provider_account(ProviderAccountRecord {
            id: account.clone(),
            provider_kind: StoredProviderKind::GitHub,
            deployment: StoredDeployment::Cloud,
            host: ProviderHost::parse("github.com").expect("host"),
            origin: "https://github.com:443".to_owned(),
            remote_account_id: "account-1".to_owned(),
            credential_reference: CredentialReference::parse("keychain:credential-1")
                .expect("credential"),
            login: None,
        })
        .await
        .expect("account");
    let remote = ProviderRepositoryRecord {
        id: RecordId::generate().expect("id"),
        provider_account_id: account,
        remote_repository_id: "42".to_owned(),
        display_name: "repository".to_owned(),
        full_path: "acme/repository".to_owned(),
    };
    let local = RepositoryRecord {
        id: RecordId::generate().expect("id"),
        canonical_git_dir: LocalDirectoryPath::parse(git_dir).expect("directory"),
        display_name: "repository".to_owned(),
        last_opened_at: 1,
        pinned_rank: None,
    };
    match store.persist_repository_provider_link(local, remote, 1).await.expect("link") {
        RepositoryProviderLinkOutcome::Linked(link) => link.provider_repository_id,
        other => panic!("not linked: {other:?}"),
    }
}

#[tokio::test]
async fn a_squash_merged_run_keeps_its_pull_request_and_tells_later_edits_apart() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path().join("repository")).expect("repository");
    let git_dir = std::fs::canonicalize(repository.path()).expect("canonical");
    let git_dir = git_dir.to_str().expect("path");
    let store = store::open_app_sql_store(&directory.path().join("state")).expect("store");
    let provider = linked(&store, git_dir).await;
    let base = commit(&repository, None, "base");
    let edited_run = commit(&repository, Some(base), "first run");
    let by_hand = commit(&repository, Some(edited_run), "by hand");
    let kept_run = commit(&repository, Some(base), "second run");
    for (run, head) in [("a1", edited_run), ("b2", kept_run)] {
        store.record_agent_run_delivery(delivery(git_dir, run, base, head)).await.expect("run");
    }
    let mut requests =
        [pull_request(&provider, 7, base, by_hand), pull_request(&provider, 8, base, kept_run)];
    for request in &requests {
        store.upsert_pull_request(request.clone()).await.expect("open request");
    }
    settle_linked_deliveries(&store, provider.clone()).await.expect("link");
    let open = store.list_agent_run_deliveries(git_dir.to_owned()).await.expect("linked");
    assert_eq!(open.len(), 2);
    assert!(open.iter().all(|delivery| delivery.merge().is_none()));

    for request in &mut requests {
        request.state = PullRequestState::Merged;
        request.facts.closed_at = request.provider_updated_at;
        store.upsert_pull_request(request.clone()).await.expect("merged request");
    }
    settle_linked_deliveries(&store, provider).await.expect("settle");
    let settled = store.list_agent_run_deliveries(git_dir.to_owned()).await.expect("settled");
    let ends: Vec<_> = settled
        .iter()
        .map(|delivery| {
            let number = delivery.pull_request.as_ref().map(|request| request.number);
            (delivery.run_id.as_str(), number, delivery.merge().and_then(|merge| merge.edited))
        })
        .collect();
    assert_eq!(ends, [("a1", Some(7), Some(true)), ("b2", Some(8), Some(false))]);
}
