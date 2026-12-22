use std::sync::Arc;
use std::time::Duration;

use shared_types::multiplan::{
    MultiplanAnalysis, MultiplanCiStatus, MultiplanGroup, MultiplanPr, MultiplanPrSource,
    MultiplanPrStatus, MultiplanRepository, MultiplanRepositoryState, MultiplanSize,
    MultiplanSnapshot,
};
use store::{LocalDirectoryPath, RecordId, RepositoryRecord, StoredSpaceLink};
use team_docs::KeyVault;
use workspace_runtime::multiplan_actions::create;
use workspace_runtime::operational_settings::answer_pointer_question;
use workspace_runtime::space_presence::{
    Followed, PlanPoint, PlanPresence, PresenceDelivery, SpacePresence,
};
use workspace_runtime::space_programmes::{
    SharedProgramme, is_shared_programme, shared_programmes,
};
use workspace_runtime::team_identity::trust_scope_at;

use crate::memory_key_vault::memory_vault;
use crate::record_seed::SeedStore;
use crate::space_sync::{Device, OWNER, READER, REMOVED, SPACE, Team, identity};

const GROUP: &str = "group";

fn plan(programme: &str, repository: &RecordId, branch: &str) -> MultiplanPr {
    MultiplanPr {
        id: format!("{programme}-{branch}"),
        multiplan_id: programme.to_owned(),
        key: branch.to_owned(),
        source: MultiplanPrSource::Local { branch_ref: format!("refs/heads/{branch}") },
        repository: MultiplanRepository::unresolved(repository.as_str()),
        repository_state: MultiplanRepositoryState::Available,
        repository_id: repository.as_str().to_owned(),
        group_id: GROUP.to_owned(),
        title: branch.to_owned(),
        stack_id: None,
        stack_position: None,
        status: MultiplanPrStatus::InProgress,
        ci: MultiplanCiStatus::Green,
        live_state: None,
        content_hash: String::new(),
        steps: Vec::new(),
        verify_checks: Vec::new(),
        size: MultiplanSize::S,
        estimated_minutes: None,
        updated_at_ms: 1,
    }
}

async fn record(device: &Device, git_dir: &str) -> RecordId {
    let repository = RecordId::generate().expect("id");
    device
        .store
        .seed_repository(RepositoryRecord {
            id: repository.clone(),
            canonical_git_dir: LocalDirectoryPath::parse(git_dir).expect("directory path"),
            display_name: "Repository".to_owned(),
            last_opened_at: 1,
            pinned_rank: None,
        })
        .await
        .expect("repository");
    repository
}

async fn register(device: &Device, git_dir: &str) -> RecordId {
    let repository = record(device, git_dir).await;
    let link = StoredSpaceLink { root: "a".repeat(40), space: SPACE };
    let scope = trust_scope_at(git_dir).expect("trust scope");
    store::link_space_repository(&device.store, &scope, &link, None).expect("link");
    repository
}

async fn hold(device: &Device, git_dir: &str, base: &MultiplanSnapshot, branches: &[&str]) {
    let repository = register(device, git_dir).await;
    let mut snapshot = base.clone();
    let id = snapshot.multiplan.id.clone();
    snapshot.multiplan.repository_ids = vec![repository.as_str().to_owned()];
    snapshot.groups = vec![MultiplanGroup {
        id: GROUP.to_owned(),
        multiplan_id: id.clone(),
        label: "Core".to_owned(),
        order: 0,
    }];
    snapshot.prs = branches.iter().map(|branch| plan(&id, &repository, branch)).collect();
    store::refresh_multiplan_content_hashes(&mut snapshot).expect("hashes");
    store::save_multiplan_at_revision(&device.store, snapshot, None).expect("saved");
}

fn vault(seed: u8) -> Arc<dyn KeyVault + Send + Sync> {
    let vault = memory_vault();
    vault.write(&[seed; 32]).expect("seed");
    vault
}

fn keys(analysis: &MultiplanAnalysis) -> Vec<&str> {
    let mut keys: Vec<&str> = analysis.graph.nodes.iter().map(|pr| pr.key.as_str()).collect();
    keys.sort_unstable();
    keys
}

async fn shared(device: &Device, seed: u8) -> Vec<SharedProgramme> {
    shared_programmes(Arc::clone(&device.store), vault(seed)).await.expect("shared")
}

fn bare_repository() -> (tempfile::TempDir, String) {
    let repository = tempfile::tempdir().expect("directory");
    let git = git2::Repository::init_bare(repository.path()).expect("repository");
    let git_dir = std::fs::canonicalize(git.path()).expect("canonical");
    let git_dir = git_dir.to_str().expect("path").to_owned();
    (repository, git_dir)
}

fn rollout() -> MultiplanSnapshot {
    let scratch = tempfile::tempdir().expect("directory");
    let scratch = store::open_app_sql_store(scratch.path()).expect("store");
    create(&scratch, "Rollout".to_owned(), 1).expect("programme").snapshot
}

#[tokio::test]
async fn a_plan_without_provider_shares_no_folder_name() {
    let (repository, git_dir) = bare_repository();
    let team = Team::new();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    hold(&owner, &git_dir, &rollout(), &["one"]).await;
    assert_eq!(owner.publish().await, 1);
    reader.pull().await;
    let seen = shared(&reader, READER).await;
    let shown = &seen[0].snapshot.prs[0].repository;
    let name = repository.path().file_name().and_then(|name| name.to_str());
    assert_eq!((shown.owner.as_str(), Some(shown.name.as_str())), ("", name));
}

#[tokio::test]
async fn an_unavailable_git_directory_never_withdraws_a_shared_programme() {
    let (repository, git_dir) = bare_repository();
    let team = Team::new();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    hold(&owner, &git_dir, &rollout(), &["one"]).await;
    assert_eq!(owner.publish().await, 1);
    repository.close().expect("removed");
    assert_eq!(owner.publish().await, 0);
    reader.pull().await;
    assert_eq!(shared(&reader, READER).await[0].snapshot.prs[0].key, "one");
}

fn revise(device: &Device, id: &str, change: impl FnOnce(&mut MultiplanSnapshot)) {
    let mut snapshot = store::load_multiplan(&device.store, id).expect("lookup").expect("held");
    let revision = snapshot.multiplan.revision;
    change(&mut snapshot);
    snapshot.multiplan.revision += 1;
    store::refresh_multiplan_content_hashes(&mut snapshot).expect("hashes");
    store::save_multiplan_at_revision(&device.store, snapshot, revision).expect("saved");
}

#[tokio::test]
async fn changes_are_sent_while_another_repository_is_unavailable() {
    let ((_first, first), (second, second_dir)) = (bare_repository(), bare_repository());
    let base = rollout();
    let id = &base.multiplan.id;
    let team = Team::new();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    hold(&owner, &first, &base, &["one"]).await;
    let added = register(&owner, &second_dir).await;
    revise(&owner, id, |snapshot| {
        snapshot.multiplan.repository_ids.push(added.as_str().to_owned());
        snapshot.prs.push(plan(id, &added, "two"));
    });
    assert_eq!(owner.publish().await, 1);
    second.close().expect("removed");
    revise(&owner, id, |snapshot| {
        let one = snapshot.prs.iter_mut().find(|pr| pr.key == "one").expect("one");
        one.title = "renamed".to_owned();
    });
    assert_eq!(owner.publish().await, 1);
    reader.pull().await;
    let seen = shared(&reader, READER).await;
    let mut titles: Vec<&str> = seen[0].snapshot.prs.iter().map(|pr| pr.title.as_str()).collect();
    titles.sort_unstable();
    assert_eq!(titles, ["renamed", "two"]);
}

#[tokio::test]
async fn two_profiles_see_the_same_programme_after_editing_it_at_once() {
    let (_repository, git_dir) = bare_repository();
    let base = rollout();
    let team = Team::new();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    hold(&owner, &git_dir, &base, &["one", "two"]).await;
    hold(&reader, &git_dir, &base, &["two", "three"]).await;
    assert!(shared(&owner, OWNER).await.is_empty());

    assert_eq!(owner.publish().await, 1);
    assert_eq!(reader.publish().await, 1);
    owner.pull().await;
    assert_eq!(owner.publish().await, 0);

    let (mine, theirs) = (shared(&owner, OWNER).await, shared(&reader, READER).await);
    for (seen, foreign) in [(&mine, "three"), (&theirs, "one")] {
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].id(), base.multiplan.id);
        let plans: Vec<&str> = seen[0].snapshot.prs.iter().map(|pr| pr.key.as_str()).collect();
        assert_eq!(plans, [foreign]);
        assert!(seen[0].plans.values().all(|report| report.author.label.is_some()));
        assert!(seen[0].plans.values().all(|report| report.facts.is_some()));
    }
    let id = &base.multiplan.id;
    let local = store::load_multiplan(&owner.store, id).expect("lookup").expect("held");
    assert_eq!(keys(&mine[0].beside(&local).expect("merged")), ["one", "three", "two"]);

    let onlooker = team.device(REMOVED);
    onlooker.pull().await;
    let seen = shared(&onlooker, REMOVED).await;
    assert_eq!(seen.len(), 1);
    assert!(is_shared_programme(seen[0].id()));
    assert_eq!(keys(&seen[0].analysis().expect("analysis")), ["one", "three", "two"]);
}

async fn present(device: &Device, seed: u8, programme: &str) -> SpacePresence {
    let room = SpacePresence::new(Arc::clone(&device.store), vault(seed));
    room.aim(Some(programme)).expect("aimed");
    room.resolve().await.expect("resolved");
    room
}

fn pointing(room: &SpacePresence, plan: &str) -> PresenceDelivery {
    let cursor = Some(PlanPoint { plan: plan.to_owned(), across: 250, down: 500 });
    room.show(PlanPresence { cursor, selection: Some(plan.to_owned()) }).expect("shown");
    let mut deliveries = room.deliveries().expect("frames");
    assert_eq!(deliveries.len(), 1);
    deliveries.remove(0)
}

#[tokio::test]
async fn a_member_is_seen_on_shared_plans_only_and_until_they_fall_silent() {
    let ((_first, first), (_second, second)) = (bare_repository(), bare_repository());
    let base = rollout();
    let id = &base.multiplan.id;
    let team = Team::new();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    hold(&owner, &first, &base, &["one"]).await;
    let unlinked = record(&owner, &second).await;
    revise(&owner, id, |snapshot| {
        snapshot.multiplan.repository_ids.push(unlinked.as_str().to_owned());
        snapshot.prs.push(plan(id, &unlinked, "private"));
    });
    assert_eq!(owner.publish().await, 1);
    reader.pull().await;
    let seen = shared(&reader, READER).await;
    let shown = seen[0].snapshot.prs[0].id.as_str();
    let pointer = present(&owner, OWNER, id).await;
    let watcher = present(&reader, READER, seen[0].id()).await;
    let (from, other) = (identity(OWNER).device_id(), identity(REMOVED).device_id());

    let first = pointing(&pointer, &format!("{id}-one"));
    assert!(first.devices.contains(&identity(READER).device_id()));
    assert!(watcher.hear(&other, &first.frame).is_err());
    watcher.hear(&from, &first.frame).expect("heard");
    let members = watcher.present().expect("members");
    let cursor = members[0].shown.cursor.as_ref().map(|at| (at.plan.as_str(), at.across, at.down));
    assert_eq!((members.len(), cursor), (1, Some((shown, 250, 500))));

    let private = pointing(&pointer, &format!("{id}-private"));
    watcher.hear(&from, &private.frame).expect("heard");
    watcher.hear(&from, &first.frame).expect("an old frame is dropped");
    let members = watcher.present().expect("members");
    assert_eq!((members.len(), &members[0].shown), (1, &PlanPresence::default()));

    tokio::time::pause();
    let private = format!("{id}-private");
    pointer.deliveries().expect("frames");
    let cursor = Some(PlanPoint { plan: private.clone(), across: 900, down: 100 });
    pointer.show(PlanPresence { cursor, selection: None }).expect("shown");
    pointer.typed(Some(&private)).expect("typed");
    assert!(tokio::time::timeout(Duration::from_secs(1), pointer.due()).await.is_err());
    pointer.typed(None).expect("typed");
    tokio::time::timeout(Duration::from_secs(1), pointer.due()).await.expect("due").expect("sent");
    let answers = [None, Some(true), Some(false)].map(|answer| {
        if let Some(show) = answer {
            answer_pointer_question(&owner.store, show).expect("answered");
        }
        let followed = pointer.follow(Some(id)).expect("followed");
        assert!(pointer.devices().expect("devices").is_empty());
        followed
    });
    assert_eq!(answers, [Followed::Unanswered, Followed::Joined, Followed::Apart]);

    tokio::time::advance(Duration::from_secs(11)).await;
    assert!(watcher.present().expect("members").is_empty());
}
