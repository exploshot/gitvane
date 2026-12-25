use crate::record_seed::SeedStore;

use shared_types::{PrQuery, ViewerTeam, ViewerTeams};
use store::{
    CommitOid, PullRequestObservation, PullRequestPage, PullRequestReviewer,
    PullRequestReviewerKind, PullRequestReviewerState, PullRequestState, PullRequestSyncScope,
    SqlStore,
};

use crate::sql_support::{
    BASE_TIMESTAMP, PROVIDER_ACCOUNT_ID_SEED, PROVIDER_ACCOUNT_LOGIN, PROVIDER_REPOSITORY_ID_SEED,
    open_store, provider_account, provider_repository, scratch, seeded_id, seeded_oid,
};

const OTHER_LOGIN: &str = "hubot";
const REPOSITORY_ORGANIZATION: &str = "exploshot";
const FOREIGN_ORGANIZATION: &str = "elsewhere";
const MEMBER_TEAM: &str = "core";
const NON_MEMBER_TEAM: &str = "docs";
const FOREIGN_TEAM: &str = "infra";
const HEAD_SEED: &str = "aa";
const MEMBER_REQUESTED: i32 = 1;
const NON_MEMBER_REQUESTED: i32 = 2;
const MEMBER_APPROVED: i32 = 3;
const FOREIGN_ORGANIZATION_REQUESTED: i32 = 4;
const MEMBER_PENDING: i32 = 5;
const REFRESHED_AT: i64 = BASE_TIMESTAMP;

fn scope() -> PullRequestSyncScope {
    PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: seeded_id(PROVIDER_REPOSITORY_ID_SEED),
    }
}

async fn ingest(
    store: &SqlStore,
    scope: &PullRequestSyncScope,
    items: Vec<PullRequestObservation>,
) {
    let expected = items.len();
    assert!(expected > 0);
    let state = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP)
        .await
        .expect("refresh begun");
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: state.generation,
        expected_revision: 0,
        items,
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + 1,
    };
    let outcome = store.ingest_pull_request_page(page).await.expect("page ingested");
    assert_eq!(outcome.inserted, expected);
}

async fn replace_teams(store: &SqlStore, account: &PullRequestSyncScope, teams: &[(&str, &str)]) {
    let viewer_teams = ViewerTeams::new(
        teams.iter().map(|(organization, slug)| ViewerTeam::new(organization, slug).expect("team")),
    )
    .expect("teams");
    assert_eq!(viewer_teams.len(), teams.len());
    store
        .replace_provider_account_teams(
            account.provider_account_id.clone(),
            viewer_teams,
            REFRESHED_AT,
        )
        .await
        .expect("teams replaced");
    let refresh = store
        .find_provider_account_team_refresh(account.provider_account_id.clone())
        .await
        .expect("refresh read")
        .expect("refresh recorded");
    assert_eq!(refresh.teams, teams.len());
}

fn team_request(
    number: i32,
    head: &CommitOid,
    slug: &str,
    state: PullRequestReviewerState,
) -> PullRequestObservation {
    PullRequestObservation {
        remote_pull_request_id: format!("pr-{number}"),
        number,
        title: format!("pull request {number}"),
        state: PullRequestState::Open,
        head_oid: head.clone(),
        base_oid: None,
        author: Some(OTHER_LOGIN.to_string()),
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        reviewers: Some(vec![PullRequestReviewer {
            login: slug.to_string(),
            kind: PullRequestReviewerKind::Team,
            state,
        }]),
        facts: Default::default(),

        display: Default::default(),
    }
}

async fn matching_numbers(store: &SqlStore, login: &str) -> Vec<i32> {
    let mut numbers: Vec<i32> = store
        .list_pull_requests_matching_filter(PrQuery::ReviewRequested(login.to_string()))
        .await
        .expect("review requested filter")
        .pull_requests
        .into_iter()
        .map(|record| record.number)
        .collect();
    numbers.sort_unstable();
    numbers
}

#[tokio::test]
async fn a_team_request_matches_a_member_of_the_owning_organization_and_nobody_else() {
    let directory = scratch();
    let store = open_store(directory.path());
    store.upsert_provider_account(provider_account()).await.expect("account written");
    store.seed_provider_repository(provider_repository()).await.expect("repository written");
    assert!(provider_repository().full_path.starts_with(&format!("{REPOSITORY_ORGANIZATION}/")));

    let head = seeded_oid(HEAD_SEED);
    ingest(
        &store,
        &scope(),
        vec![
            team_request(MEMBER_REQUESTED, &head, MEMBER_TEAM, PullRequestReviewerState::Requested),
            team_request(
                NON_MEMBER_REQUESTED,
                &head,
                NON_MEMBER_TEAM,
                PullRequestReviewerState::Requested,
            ),
            team_request(MEMBER_APPROVED, &head, MEMBER_TEAM, PullRequestReviewerState::Approved),
            team_request(
                FOREIGN_ORGANIZATION_REQUESTED,
                &head,
                FOREIGN_TEAM,
                PullRequestReviewerState::Requested,
            ),
            team_request(MEMBER_PENDING, &head, MEMBER_TEAM, PullRequestReviewerState::Pending),
        ],
    )
    .await;

    assert!(matching_numbers(&store, PROVIDER_ACCOUNT_LOGIN).await.is_empty());

    replace_teams(
        &store,
        &scope(),
        &[(REPOSITORY_ORGANIZATION, MEMBER_TEAM), (FOREIGN_ORGANIZATION, FOREIGN_TEAM)],
    )
    .await;

    let matched = matching_numbers(&store, PROVIDER_ACCOUNT_LOGIN).await;
    assert_eq!(matched.len(), 2);
    assert_eq!(matched, vec![MEMBER_REQUESTED, MEMBER_PENDING]);
    assert!(
        !matched.contains(&NON_MEMBER_REQUESTED),
        "a team the account is not in must not match"
    );
    assert!(!matched.contains(&MEMBER_APPROVED), "an answered team review is not outstanding");
    assert!(
        !matched.contains(&FOREIGN_ORGANIZATION_REQUESTED),
        "the same slug in another organization must not match"
    );

    let mixed_case = PROVIDER_ACCOUNT_LOGIN.to_ascii_uppercase();
    assert_eq!(matching_numbers(&store, &mixed_case).await, matched);
    assert!(
        matching_numbers(&store, OTHER_LOGIN).await.is_empty(),
        "membership belongs to the signed-in account, not to any login"
    );

    replace_teams(&store, &scope(), &[]).await;
    assert!(matching_numbers(&store, PROVIDER_ACCOUNT_LOGIN).await.is_empty());
}

#[tokio::test]
async fn a_saved_team_view_follows_the_teams_of_the_signed_in_account() {
    let directory = scratch();
    let store = open_store(directory.path());
    store.upsert_provider_account(provider_account()).await.expect("account written");
    store.seed_provider_repository(provider_repository()).await.expect("repository written");
    let head = seeded_oid(HEAD_SEED);
    let requested = PullRequestReviewerState::Requested;
    ingest(
        &store,
        &scope(),
        vec![
            team_request(MEMBER_REQUESTED, &head, MEMBER_TEAM, requested),
            team_request(NON_MEMBER_REQUESTED, &head, NON_MEMBER_TEAM, requested),
        ],
    )
    .await;
    for (team, expected) in
        [(MEMBER_TEAM, MEMBER_REQUESTED), (NON_MEMBER_TEAM, NON_MEMBER_REQUESTED)]
    {
        replace_teams(&store, &scope(), &[(REPOSITORY_ORGANIZATION, team)]).await;
        let numbers: Vec<i32> = store
            .list_pull_requests_matching_filter(PrQuery::TeamReviewRequested("@me".to_owned()))
            .await
            .expect("team review filter")
            .pull_requests
            .into_iter()
            .map(|record| record.number)
            .collect();
        assert_eq!(numbers, vec![expected]);
    }
}
