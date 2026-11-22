use shared_types::{
    DependencyCooldown, DependencyPolicy, DependencyPolicyState, Ecosystem,
    MAX_POLICIES_PER_REPOSITORY, PolicyKind, PolicyScope,
};
use store::{get_dependency_policy_state, update_dependency_policy_state};

use crate::sql_support::scratch;

const REPOSITORY_A: &str = "/repo/a/.git";
const REPOSITORY_B: &str = "/repo/b/.git";

fn policy(index: usize, kind: PolicyKind) -> DependencyPolicy {
    DependencyPolicy {
        id: format!("p{index}"),
        group: format!("g{index}"),
        kind,
        ecosystem: Ecosystem::CratesIo,
        package: format!("crate-{index}"),
        manifest: None,
        version: "1.2.3".to_owned(),
        until_day: Some(20_000 + index as i64),
        reason: "pinned for the release".to_owned(),
        scope: PolicyScope::Repository,
        set_by: "tester".to_owned(),
        set_at_day: 19_990,
        next_version: None,
        advisory: (kind == PolicyKind::Waiver).then(|| "SAMPLE-1".to_owned()),
    }
}

#[test]
fn unknown_repository_reads_the_typed_default_state() {
    let directory = scratch();
    let store = store::open_app_sql_store(directory.path()).expect("open store");
    let state = get_dependency_policy_state(&store, REPOSITORY_A).expect("default");
    assert_eq!(state, DependencyPolicyState::default());
    assert!(state.policies.is_empty());
    assert!(state.cooldown.security_bypass);
}

#[test]
fn policies_and_cooldown_round_trip_across_a_reopen_per_repository() {
    let directory = scratch();
    let store = store::open_app_sql_store(directory.path()).expect("open store");
    let kinds = [PolicyKind::Defer, PolicyKind::Skip, PolicyKind::Stay, PolicyKind::Waiver];
    let cooldown = DependencyCooldown {
        global_days: 7,
        npm_days: Some(14),
        crates_io_days: None,
        security_bypass: false,
    };
    let saved: Vec<DependencyPolicy> =
        kinds.iter().enumerate().map(|(index, kind)| policy(index, *kind)).collect();
    assert_eq!(saved.len(), kinds.len());
    update_dependency_policy_state(&store, REPOSITORY_A, |state| {
        state.policies = saved.clone();
        state.cooldown = cooldown;
        Ok(())
    })
    .expect("save");
    tokio::runtime::Runtime::new().expect("runtime").block_on(store.close()).expect("close owner");

    let reopened = store::open_app_sql_store(directory.path()).expect("reopen store");
    let loaded = get_dependency_policy_state(&reopened, REPOSITORY_A).expect("persisted");
    assert_eq!(loaded.policies, saved);
    assert_eq!(loaded.cooldown, cooldown);
    assert_eq!(
        get_dependency_policy_state(&reopened, REPOSITORY_B).expect("other"),
        DependencyPolicyState::default()
    );
}

#[test]
fn limits_refuse_without_changing_the_stored_state() {
    let directory = scratch();
    let store = store::open_app_sql_store(directory.path()).expect("open store");
    update_dependency_policy_state(&store, REPOSITORY_A, |state| {
        state.policies = vec![policy(0, PolicyKind::Defer)];
        Ok(())
    })
    .expect("seed");
    let too_many = update_dependency_policy_state(&store, REPOSITORY_A, |state| {
        state.policies = (0..=MAX_POLICIES_PER_REPOSITORY)
            .map(|index| policy(index, PolicyKind::Defer))
            .collect();
        Ok(())
    });
    assert!(too_many.is_err());
    let bad_cooldown = update_dependency_policy_state(&store, REPOSITORY_A, |state| {
        state.cooldown.global_days = shared_types::COOLDOWN_MAX_DAYS + 1;
        Ok(())
    });
    assert!(bad_cooldown.is_err());
    let kept = get_dependency_policy_state(&store, REPOSITORY_A).expect("kept");
    assert_eq!(kept.policies, vec![policy(0, PolicyKind::Defer)]);
    assert_eq!(kept.cooldown, DependencyCooldown::default());
}
