use shared_types::{ViewerTeam, ViewerTeams};
use store::{StackGroup, StackRecord};

use crate::sql_support::{
    BASE_TIMESTAMP, PROVIDER_ACCOUNT_ID_SEED, open_stack_engine, open_store, provider_account,
    scratch, seeded_id, stack, stack_edge, stack_node,
};

const NEWER_REFRESH_OFFSET: i64 = 2;
const OLDER_REFRESH_OFFSET: i64 = 1;
const DUPLICATE_STACK_UPDATE_OFFSET: i64 = 1;
const STACK_ID: &str = "stack-proj-1160";
const REPOSITORY_IDENTITY: &str = "repository-proj-1160";

fn viewer_teams(values: &[(&str, &str)]) -> ViewerTeams {
    let teams = ViewerTeams::new(
        values
            .iter()
            .map(|(organization, slug)| ViewerTeam::new(organization, slug).expect("team")),
    )
    .expect("viewer teams");
    assert_eq!(teams.len(), values.len());
    teams
}

#[tokio::test]
async fn older_provider_team_refresh_cannot_replace_newer_membership() {
    let directory = scratch();
    let store = open_store(directory.path());
    let account = seeded_id(PROVIDER_ACCOUNT_ID_SEED);
    store.upsert_provider_account(provider_account()).await.expect("account stored");
    let newer_teams = viewer_teams(&[("org", "new"), ("org", "stable")]);
    let older_teams = viewer_teams(&[("org", "old")]);
    assert!(newer_teams.len() >= 2);

    assert!(
        store
            .replace_provider_account_teams_if_newer(
                account.clone(),
                newer_teams.clone(),
                BASE_TIMESTAMP + NEWER_REFRESH_OFFSET,
            )
            .await
            .expect("newer refresh stored")
    );
    assert!(
        !store
            .replace_provider_account_teams_if_newer(
                account.clone(),
                older_teams,
                BASE_TIMESTAMP + OLDER_REFRESH_OFFSET,
            )
            .await
            .expect("older refresh rejected")
    );

    let refresh = store
        .find_provider_account_team_refresh(account)
        .await
        .expect("refresh loaded")
        .expect("refresh exists");
    assert_eq!(refresh.refreshed_at, BASE_TIMESTAMP + NEWER_REFRESH_OFFSET);
    assert_eq!(refresh.teams, newer_teams.len());
}

#[test]
fn duplicate_stack_creation_preserves_the_first_stack() {
    let directory = scratch();
    let engine = open_stack_engine(directory.path());
    let group = StackGroup::new(&engine);
    let initial: StackRecord = stack(
        STACK_ID,
        REPOSITORY_IDENTITY,
        vec![stack_node("feature", "01")],
        vec![stack_edge("feature", "main", true)],
    );
    assert!(group.create_stack(&initial, None).expect("stack created"));

    let mut duplicate = initial.clone();
    duplicate.nodes[0] = stack_node("feature", "02");
    duplicate.updated_at_unix_ms += DUPLICATE_STACK_UPDATE_OFFSET;
    assert!(!group.create_stack(&duplicate, None).expect("duplicate stack rejected"));

    let persisted = group
        .load_stack(STACK_ID, REPOSITORY_IDENTITY)
        .expect("stack loaded")
        .expect("stack exists");
    assert_eq!(persisted, initial);
}
