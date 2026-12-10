use shared_types::multiplan::MultiplanAnswerRequest;
use shared_types::multiplan::{
    MultiplanCiStatus, MultiplanGroup, MultiplanPr, MultiplanPrSource, MultiplanPrStatus,
    MultiplanQuestionState, MultiplanRepository, MultiplanRepositoryState, MultiplanSelector,
    MultiplanSelectorMatch, MultiplanSize, MultiplanSnapshot, MultiplanStep,
};
use store::{
    SqlStore, load_multiplan, refresh_multiplan_content_hashes, save_multiplan_at_revision,
};
use workspace_runtime::multiplan_actions::create;
use workspace_runtime::multiplan_questions::{LOCAL_DECISION_ACTOR, answer_question};
use workspace_runtime::multiplan_selectors::refresh;

use crate::multiplan_imports::cached_provider_fixture;

const TITLE_TOKEN: &str = "parent";

fn selector_snapshot(store: &SqlStore) -> MultiplanSnapshot {
    let mut snapshot = create(store, "Release".to_owned(), 1).expect("create").snapshot;
    let multiplan_id = snapshot.multiplan.id.clone();
    snapshot.multiplan.repository_ids.push("repository".to_owned());
    snapshot.groups.push(MultiplanGroup {
        id: "group".to_owned(),
        multiplan_id: multiplan_id.clone(),
        label: "Group".to_owned(),
        order: 0,
    });
    snapshot.prs.push(MultiplanPr {
        id: "pr".to_owned(),
        multiplan_id,
        key: "GV-1".to_owned(),
        source: MultiplanPrSource::Local { branch_ref: "refs/heads/feature".to_owned() },
        repository_id: "repository".to_owned(),
        repository: MultiplanRepository::unresolved("repository"),
        repository_state: MultiplanRepositoryState::Available,
        group_id: "group".to_owned(),
        title: "Feature".to_owned(),
        stack_id: None,
        stack_position: None,
        status: MultiplanPrStatus::NotStarted,
        ci: MultiplanCiStatus::Green,
        live_state: None,
        content_hash: String::new(),
        steps: vec![MultiplanStep {
            id: "step".to_owned(),
            label: "Land".to_owned(),
            done: false,
            evidence: None,
            selector: Some(MultiplanSelector {
                repository: "owner/repository".to_owned(),
                matcher: MultiplanSelectorMatch::TitleToken { token: TITLE_TOKEN.to_owned() },
            }),
        }],
        verify_checks: Vec::new(),
        size: MultiplanSize::S,
        estimated_minutes: Some(5),
        updated_at_ms: 1,
    });
    snapshot.multiplan.revision += 1;
    refresh_multiplan_content_hashes(&mut snapshot).expect("hashes");
    save_multiplan_at_revision(store, snapshot.clone(), snapshot.multiplan.revision - 1)
        .expect("save");
    snapshot
}

async fn ingest_second_match(store: &SqlStore, provider: &store::ProviderRepositoryRecord) {
    let first = store
        .find_pull_request_by_provider_repository_and_number(provider.id.clone(), 1)
        .await
        .expect("first lookup")
        .expect("first");
    let mut second = first.clone();
    second.remote_pull_request_id = "remote-second".to_owned();
    second.number = 2;
    second.title = "Parent second".to_owned();
    let scope = store::PullRequestSyncScope {
        provider_account_id: provider.provider_account_id.clone(),
        provider_repository_id: provider.id.clone(),
    };
    let sync = store.begin_pull_request_refresh(scope.clone(), 3).await.expect("refresh");
    let items = [first, second]
        .into_iter()
        .map(|record| store::PullRequestObservation {
            remote_pull_request_id: record.remote_pull_request_id,
            number: record.number,
            title: record.title,
            state: record.state,
            head_oid: record.head_oid,
            base_oid: record.base_oid,
            author: record.author,
            labels: record.labels,
            review_decision: record.review_decision,
            provider_updated_at: record.provider_updated_at,
            reviewers: None,
            facts: record.facts,
            display: record.display,
        })
        .collect();
    store
        .ingest_pull_request_page(store::PullRequestPage {
            scope,
            generation: sync.generation,
            expected_revision: sync.revision,
            items,
            next_cursor: None,
            observed_at: 4,
        })
        .await
        .expect("complete refresh");
}

async fn mirror_for_second_account(store: &SqlStore, provider: &store::ProviderRepositoryRecord) {
    let account = store::RecordId::generate().expect("second account");
    store
        .upsert_provider_account(store::ProviderAccountRecord {
            id: account.clone(),
            provider_kind: store::StoredProviderKind::GitHub,
            deployment: store::StoredDeployment::Cloud,
            host: store::ProviderHost::parse("github.com").expect("host"),
            origin: "https://github.com:443".to_owned(),
            remote_account_id: "second-account".to_owned(),
            credential_reference: store::CredentialReference::parse("keychain:second-account")
                .expect("credential"),
            login: None,
        })
        .await
        .expect("second account upsert");
    let mirror = store::ProviderRepositoryRecord {
        id: store::RecordId::generate().expect("mirror repository"),
        provider_account_id: account,
        ..provider.clone()
    };
    store.upsert_provider_repository(mirror.clone()).await.expect("mirror repository upsert");
    let scope = store::PullRequestSyncScope {
        provider_account_id: mirror.provider_account_id.clone(),
        provider_repository_id: mirror.id.clone(),
    };
    let sync = store.begin_pull_request_refresh(scope.clone(), 3).await.expect("mirror refresh");
    let mut items = Vec::new();
    for number in [1, 2] {
        let record = store
            .find_pull_request_by_provider_repository_and_number(provider.id.clone(), number)
            .await
            .expect("mirror lookup")
            .expect("mirror source");
        items.push(store::PullRequestObservation {
            remote_pull_request_id: record.remote_pull_request_id,
            number: record.number,
            title: record.title,
            state: record.state,
            head_oid: record.head_oid,
            base_oid: record.base_oid,
            author: record.author,
            labels: record.labels,
            review_decision: record.review_decision,
            provider_updated_at: record.provider_updated_at,
            reviewers: None,
            facts: record.facts,
            display: record.display,
        });
    }
    store
        .ingest_pull_request_page(store::PullRequestPage {
            scope,
            generation: sync.generation,
            expected_revision: sync.revision,
            items,
            next_cursor: None,
            observed_at: 4,
        })
        .await
        .expect("mirror complete refresh");
}

fn revision(store: &SqlStore, multiplan_id: &str) -> i64 {
    load_multiplan(store, multiplan_id).expect("load").expect("multiplan").multiplan.revision
}

#[tokio::test]
async fn single_match_attaches_and_unchanged_refresh_writes_no_revision() {
    let (_directory, store, _repository, _provider) = cached_provider_fixture(None, true).await;
    let snapshot = selector_snapshot(&store);
    let id = snapshot.multiplan.id.clone();
    let refreshed = refresh(&store, &id, 5).await.expect("refresh");
    assert!(matches!(refreshed.snapshot.prs[0].source, MultiplanPrSource::Provider { .. }));
    let attached_revision = revision(&store, &id);
    assert_eq!(attached_revision, snapshot.multiplan.revision + 1);
    refresh(&store, &id, 6).await.expect("second refresh");
    assert_eq!(revision(&store, &id), attached_revision);
}

#[tokio::test]
async fn two_matches_create_one_proposal_and_no_attachment() {
    let (_directory, store, _repository, provider) = cached_provider_fixture(None, true).await;
    ingest_second_match(&store, &provider).await;
    mirror_for_second_account(&store, &provider).await;
    let snapshot = selector_snapshot(&store);
    let id = snapshot.multiplan.id.clone();
    refresh(&store, &id, 5).await.expect("refresh");
    let stored = load_multiplan(&store, &id).expect("load").expect("multiplan");
    assert!(matches!(stored.prs[0].source, MultiplanPrSource::Local { .. }));
    let proposals: Vec<_> = stored
        .questions
        .iter()
        .filter(|question| question.state == MultiplanQuestionState::Open)
        .collect();
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].options.len(), 3);
    let proposed_revision = stored.multiplan.revision;
    refresh(&store, &id, 6).await.expect("repeat refresh");
    assert_eq!(revision(&store, &id), proposed_revision);
}

#[tokio::test]
async fn answered_proposal_attaches_and_later_refresh_saves() {
    let (_directory, store, _repository, provider) = cached_provider_fixture(None, true).await;
    ingest_second_match(&store, &provider).await;
    let snapshot = selector_snapshot(&store);
    let id = snapshot.multiplan.id.clone();
    refresh(&store, &id, 5).await.expect("refresh");
    let proposed = load_multiplan(&store, &id).expect("load").expect("multiplan");
    let question = proposed
        .questions
        .iter()
        .find(|question| question.state == MultiplanQuestionState::Open)
        .expect("proposal");
    answer_question(
        &store,
        MultiplanAnswerRequest {
            multiplan_id: id.clone(),
            pr_id: question.pr_id.clone(),
            question_id: question.id.clone(),
            option_id: question.options[0].id.clone(),
            note: None,
            expected_revision: proposed.multiplan.revision,
            expected_question_hash: question.content_hash.clone(),
        },
        LOCAL_DECISION_ACTOR,
        6,
    )
    .expect("answer");
    refresh(&store, &id, 7).await.expect("refresh after answer");
    let attached = load_multiplan(&store, &id).expect("load").expect("multiplan");
    assert!(matches!(attached.prs[0].source, MultiplanPrSource::Provider { .. }));
    assert!(attached.decisions.is_empty());
    assert!(
        attached.questions.iter().all(|question| question.state != MultiplanQuestionState::Open)
    );
}

#[tokio::test]
async fn incomplete_cache_keeps_answered_proposal_and_never_attaches() {
    let (_directory, store, _repository, provider) = cached_provider_fixture(None, true).await;
    ingest_second_match(&store, &provider).await;
    let snapshot = selector_snapshot(&store);
    let id = snapshot.multiplan.id.clone();
    refresh(&store, &id, 5).await.expect("refresh");
    let proposed = load_multiplan(&store, &id).expect("load").expect("multiplan");
    let question = proposed.questions[0].clone();
    let decline = question.options.last().expect("decline option");
    answer_question(
        &store,
        MultiplanAnswerRequest {
            multiplan_id: id.clone(),
            pr_id: question.pr_id.clone(),
            question_id: question.id.clone(),
            option_id: decline.id.clone(),
            note: None,
            expected_revision: proposed.multiplan.revision,
            expected_question_hash: question.content_hash.clone(),
        },
        LOCAL_DECISION_ACTOR,
        6,
    )
    .expect("answer");
    let answered_revision = revision(&store, &id);
    store
        .begin_pull_request_refresh(
            store::PullRequestSyncScope {
                provider_account_id: provider.provider_account_id.clone(),
                provider_repository_id: provider.id.clone(),
            },
            7,
        )
        .await
        .expect("begin refresh");
    refresh(&store, &id, 8).await.expect("refresh with incomplete cache");
    let stored = load_multiplan(&store, &id).expect("load").expect("multiplan");
    assert!(matches!(stored.prs[0].source, MultiplanPrSource::Local { .. }));
    assert_eq!(stored.decisions.len(), 1);
    assert_eq!(stored.questions[0].state, MultiplanQuestionState::Answered);
    assert_eq!(stored.multiplan.revision, answered_revision);
}
