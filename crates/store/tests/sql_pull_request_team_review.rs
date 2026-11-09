// see NGG-359

use shared_types::{PrQuery, ViewerTeam, ViewerTeams};
use store::{
    CommitOid, ProviderAccountRecord, ProviderRepositoryRecord, PullRequestObservation,
    PullRequestPage, PullRequestReviewer, PullRequestReviewerKind, PullRequestReviewerState,
    PullRequestState, PullRequestSyncScope, StoredDeployment,
};

use crate::sql_support::{
    BASE_TIMESTAMP, PROVIDER_ACCOUNT_ID_SEED, PROVIDER_ACCOUNT_LOGIN, PROVIDER_REPOSITORY_ID_SEED,
    open_in, provider_account, provider_repository, scratch, seeded_id, seeded_oid,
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
const PREFIX_ORGANIZATION: &str = "explo";
const PREFIX_REQUESTED: i32 = 6;
const ENTERPRISE_ACCOUNT_ID_SEED: &str = "5a";
const ENTERPRISE_REPOSITORY_ID_SEED: &str = "6b";
const ENTERPRISE_HOST: &str = "ghes.example.com";
const ENTERPRISE_REMOTE_ACCOUNT_ID: &str = "8128";
const ENTERPRISE_REMOTE_REPOSITORY_ID: &str = "77002";
const CLOUD_REQUESTED: i32 = 7;
const ENTERPRISE_REQUESTED: i32 = 8;
const REFRESHED_AT: i64 = BASE_TIMESTAMP;

fn scope() -> PullRequestSyncScope {
    PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: seeded_id(PROVIDER_REPOSITORY_ID_SEED),
    }
}

fn enterprise_scope() -> PullRequestSyncScope {
    PullRequestSyncScope {
        provider_account_id: seeded_id(ENTERPRISE_ACCOUNT_ID_SEED),
        provider_repository_id: seeded_id(ENTERPRISE_REPOSITORY_ID_SEED),
    }
}

fn enterprise_account() -> ProviderAccountRecord {
    ProviderAccountRecord {
        id: seeded_id(ENTERPRISE_ACCOUNT_ID_SEED),
        deployment: StoredDeployment::SelfHosted,
        host: store::ProviderHost::parse(ENTERPRISE_HOST).expect("enterprise host"),
        origin: format!("https://{}:443", ENTERPRISE_HOST),
        remote_account_id: ENTERPRISE_REMOTE_ACCOUNT_ID.to_string(),
        ..provider_account()
    }
}

fn enterprise_repository() -> ProviderRepositoryRecord {
    ProviderRepositoryRecord {
        id: seeded_id(ENTERPRISE_REPOSITORY_ID_SEED),
        provider_account_id: seeded_id(ENTERPRISE_ACCOUNT_ID_SEED),
        remote_repository_id: ENTERPRISE_REMOTE_REPOSITORY_ID.to_string(),
        ..provider_repository()
    }
}

fn ingest(
    connection: &mut diesel::SqliteConnection,
    scope: &PullRequestSyncScope,
    items: Vec<PullRequestObservation>,
) {
    let expected = items.len();
    assert!(expected > 0);
    let state = store::begin_pull_request_refresh(connection, scope, BASE_TIMESTAMP)
        .expect("refresh begun");
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: state.generation,
        expected_revision: 0,
        items,
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + 1,
    };
    let outcome = store::ingest_pull_request_page(connection, &page).expect("page ingested");
    assert_eq!(outcome.inserted, expected);
}

fn replace_teams(
    connection: &mut diesel::SqliteConnection,
    account: &PullRequestSyncScope,
    teams: &[(&str, &str)],
) {
    let viewer_teams = ViewerTeams::new(
        teams.iter().map(|(organization, slug)| ViewerTeam::new(organization, slug).expect("team")),
    )
    .expect("teams");
    assert_eq!(viewer_teams.len(), teams.len());
    store::replace_provider_account_teams(
        connection,
        &account.provider_account_id,
        &viewer_teams,
        REFRESHED_AT,
    )
    .expect("teams replaced");
    let refresh =
        store::find_provider_account_team_refresh(connection, &account.provider_account_id)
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

fn matching_numbers(connection: &mut diesel::SqliteConnection, login: &str) -> Vec<i32> {
    let mut numbers: Vec<i32> = store::list_pull_requests_matching_filter(
        connection,
        &PrQuery::ReviewRequested(login.to_string()),
        &store::StackBranchIndex::new(),
    )
    .expect("review requested filter")
    .pull_requests
    .into_iter()
    .map(|record| record.number)
    .collect();
    numbers.sort_unstable();
    numbers
}

#[test]
fn a_team_request_matches_a_member_of_the_owning_organization_and_nobody_else() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    store::upsert_provider_account(&mut connection, &provider_account()).expect("account written");
    store::upsert_provider_repository(&mut connection, &provider_repository())
        .expect("repository written");
    assert!(provider_repository().full_path.starts_with(&format!("{REPOSITORY_ORGANIZATION}/")));

    let head = seeded_oid(HEAD_SEED);
    ingest(
        &mut connection,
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
    );

    assert!(matching_numbers(&mut connection, PROVIDER_ACCOUNT_LOGIN).is_empty());

    replace_teams(
        &mut connection,
        &scope(),
        &[(REPOSITORY_ORGANIZATION, MEMBER_TEAM), (FOREIGN_ORGANIZATION, FOREIGN_TEAM)],
    );

    let matched = matching_numbers(&mut connection, PROVIDER_ACCOUNT_LOGIN);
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
    assert_eq!(matching_numbers(&mut connection, &mixed_case), matched);
    assert!(
        matching_numbers(&mut connection, OTHER_LOGIN).is_empty(),
        "membership belongs to the signed-in account, not to any login"
    );

    replace_teams(&mut connection, &scope(), &[]);
    assert!(matching_numbers(&mut connection, PROVIDER_ACCOUNT_LOGIN).is_empty());
}

#[test]
fn an_organization_that_prefixes_the_repository_owner_does_not_match() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    store::upsert_provider_account(&mut connection, &provider_account()).expect("account written");
    store::upsert_provider_repository(&mut connection, &provider_repository())
        .expect("repository written");
    assert!(REPOSITORY_ORGANIZATION.starts_with(PREFIX_ORGANIZATION));
    assert_ne!(REPOSITORY_ORGANIZATION, PREFIX_ORGANIZATION);

    let head = seeded_oid(HEAD_SEED);
    ingest(
        &mut connection,
        &scope(),
        vec![team_request(
            PREFIX_REQUESTED,
            &head,
            MEMBER_TEAM,
            PullRequestReviewerState::Requested,
        )],
    );

    replace_teams(&mut connection, &scope(), &[(PREFIX_ORGANIZATION, MEMBER_TEAM)]);
    assert!(
        matching_numbers(&mut connection, PROVIDER_ACCOUNT_LOGIN).is_empty(),
        "a prefix of the owner is a different organization"
    );

    replace_teams(&mut connection, &scope(), &[(REPOSITORY_ORGANIZATION, MEMBER_TEAM)]);
    assert_eq!(matching_numbers(&mut connection, PROVIDER_ACCOUNT_LOGIN), vec![PREFIX_REQUESTED]);
}

#[test]
fn the_same_login_on_a_cloud_and_an_enterprise_account_keeps_teams_apart() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    store::upsert_provider_account(&mut connection, &provider_account()).expect("account written");
    store::upsert_provider_account(&mut connection, &enterprise_account())
        .expect("enterprise account written");
    store::upsert_provider_repository(&mut connection, &provider_repository())
        .expect("repository written");
    store::upsert_provider_repository(&mut connection, &enterprise_repository())
        .expect("enterprise repository written");
    assert_eq!(enterprise_account().login, provider_account().login);
    assert_ne!(enterprise_account().host, provider_account().host);
    assert_eq!(enterprise_repository().full_path, provider_repository().full_path);

    let head = seeded_oid(HEAD_SEED);
    ingest(
        &mut connection,
        &scope(),
        vec![team_request(
            CLOUD_REQUESTED,
            &head,
            MEMBER_TEAM,
            PullRequestReviewerState::Requested,
        )],
    );
    ingest(
        &mut connection,
        &enterprise_scope(),
        vec![team_request(
            ENTERPRISE_REQUESTED,
            &head,
            MEMBER_TEAM,
            PullRequestReviewerState::Requested,
        )],
    );

    replace_teams(&mut connection, &scope(), &[(REPOSITORY_ORGANIZATION, MEMBER_TEAM)]);
    replace_teams(&mut connection, &enterprise_scope(), &[]);
    assert_eq!(matching_numbers(&mut connection, PROVIDER_ACCOUNT_LOGIN), vec![CLOUD_REQUESTED]);

    replace_teams(&mut connection, &scope(), &[]);
    replace_teams(&mut connection, &enterprise_scope(), &[(REPOSITORY_ORGANIZATION, MEMBER_TEAM)]);
    assert_eq!(
        matching_numbers(&mut connection, PROVIDER_ACCOUNT_LOGIN),
        vec![ENTERPRISE_REQUESTED]
    );
}
