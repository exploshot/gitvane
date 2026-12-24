use std::collections::{BTreeSet, HashSet};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition,
};
use shared_types::multiplan::{
    MultiplanAnalysis, MultiplanCiStatus, MultiplanGroup, MultiplanPr, MultiplanPrStatus,
    MultiplanSize, MultiplanSnapshot,
};
use store::{
    AgentRunRecord, ForeignOwner, LocalDirectoryPath, RecordId, RepositoryRecord,
    StoredSpaceDocument, StoredSpaceEntry, StoredSpaceEntryKind, StoredSpaceEntryState,
    StoredSpaceLink,
};
use team_docs::{
    DeviceCode, DeviceKey, DocumentIdentity, KeyVault, MAX_PAYLOAD_BYTES, MultiplanDocument,
    PROGRAMME_ROTATION_BYTES, PresenceFrame, ProgrammeOutline, ProgrammePlan, ProgrammeStatement,
    RelayedPresence, ReplicaDocument, Seat, SpaceChange, SpaceEntry, UpdateForm, WEEK_MS,
    WeeklyTotal, WeeklyTotalsDocument, encode_hex, week_start_ms,
};
use workspace_runtime::multiplan::now_ms;
use workspace_runtime::multiplan_actions::create;
use workspace_runtime::operational_settings::{answer_pointer_question, update_app_settings};
use workspace_runtime::space_presence::{
    Followed, PlanPoint, PlanPresence, PresenceDelivery, SpacePresence,
};
use workspace_runtime::space_programmes::{
    SharedProgramme, is_shared_programme, shared_programmes,
};
use workspace_runtime::space_sync::{make_room, publish};
use workspace_runtime::team_identity::trust_scope_at;

use crate::memory_key_vault::memory_vault;
use crate::record_seed::SeedStore;
use crate::space_sync::{
    Device, OWNER, READER, REMOVED, REPOSITORY, SPACE, Stop, Team, identity, space,
};

const GROUP: &str = "group";
const SECOND: u8 = 4;

fn plan(programme: &str, repository: &RecordId, branch: &str) -> MultiplanPr {
    MultiplanPr {
        id: format!("{programme}-{branch}"),
        status: MultiplanPrStatus::InProgress,
        ci: MultiplanCiStatus::Green,
        ..crate::multiplan_fixture::local_pr(programme, branch, repository.as_str(), "")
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
    let scope = trust_scope_at(&device.store, git_dir).expect("trust scope");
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

#[tokio::test]
async fn a_relayed_frame_is_neither_replayed_nor_moved_to_another_device() {
    let (_held, path) = bare_repository();
    let base = rollout();
    let id = &base.multiplan.id;
    let team = Team::new();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    hold(&owner, &path, &base, &["one"]).await;
    assert_eq!(owner.publish().await, 1);
    reader.pull().await;
    let seen = shared(&reader, READER).await;
    let pointer = present(&owner, OWNER, id).await;
    let watcher = present(&reader, READER, seen[0].id()).await;
    let plan = format!("{id}-one");
    let frames = [(); 3].map(|()| pointing(&pointer, &plan));
    let [first, second, third] = &frames;
    let hear = |device: &str, sent: Option<&PresenceDelivery>| {
        let data = sent.map(|sent| sent.frame.clone());
        let space = PresenceFrame::space(&first.frame).expect("space");
        let relayed = RelayedPresence { space, device: device.to_owned(), data };
        watcher.hear_relayed(relayed, &HashSet::new()).expect("heard");
        watcher.present().expect("members").len()
    };

    assert_eq!(hear("member", Some(first)), 1);
    assert_eq!(hear("foreign", Some(second)), 1);
    assert_eq!(hear("foreign", None), 1);
    assert_eq!(hear("member", None), 0);
    assert_eq!(hear("member", Some(second)), 0);
    assert_eq!(hear("member", Some(third)), 1);
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(11)).await;
    assert_eq!(hear("member", Some(third)), 0);
}

fn key(seed: u8) -> DeviceKey {
    DeviceKey::load_existing(vault(seed).as_ref()).expect("vault").expect("key")
}

fn noise(seed: usize) -> String {
    let part = |part: u8| [seed.to_be_bytes().as_slice(), &[part]].concat();
    (0..60).map(|index| encode_hex(team_docs::RecordId::of(&part(index)).as_bytes())).collect()
}

fn noisy_plans(plans: Range<usize>) -> Vec<ProgrammePlan> {
    plans
        .map(|index| ProgrammePlan {
            id: index.to_string(),
            key: noise(3 * index),
            title: noise(3 * index + 1),
            repository: noise(3 * index + 2),
            group: GROUP.to_owned(),
            steps: Vec::new(),
            size: MultiplanSize::S,
            estimated_minutes: None,
            url: None,
        })
        .collect()
}

fn unplanned() -> ProgrammeStatement {
    ProgrammeStatement {
        outline: ProgrammeOutline { title: "Old".to_owned(), goal: None },
        groups: Vec::new(),
        plans: Vec::new(),
        dependencies: Vec::new(),
        facts: Vec::new(),
    }
}

fn long_history(team: &Team, author: u8, programme: &DocumentIdentity) -> Vec<Vec<u8>> {
    let name = programme.name();
    let begun = MultiplanDocument::named(&name, 1).expect("document");
    let mut written = begun.all_updates().expect("updates");
    let mut statement = unplanned();
    let (mut logged, mut entries) = (Vec::new(), Vec::new());
    let mut peer = 1;
    while written.len() <= MAX_PAYLOAD_BYTES * 17 / 16 {
        peer += 1;
        let document = MultiplanDocument::replica(&name, peer).expect("replica");
        document.merge(&written).expect("merged");
        let count = 15 * entries.len();
        statement.plans = noisy_plans(count..count + 15);
        document.state(&key(author), Some(&statement)).expect("stated");
        for update in document.updates_since(&logged).expect("updates") {
            let form = UpdateForm::Difference;
            let entry = SpaceEntry::seal(&team.keys, &identity(author), programme, form, &update);
            let entry = entry.expect("sealed");
            let opened = SpaceEntry::open(&entry, &team.keys).expect("opened");
            logged.extend(opened.spans().expect("spans"));
            entries.push(entry);
        }
        written = document.all_updates().expect("updates");
        document.snapshot().expect("a document that a device can store");
    }
    entries
}

fn overgrow(device: &Device, author: &DeviceKey, programme: &DocumentIdentity) {
    let name = programme.name();
    let document = MultiplanDocument::named(&name, 1).expect("document");
    for update in store::list_team_changes(&device.store, &name).expect("stored") {
        document.merge(&update).expect("merged");
    }
    let mut statement = unplanned();
    while document.snapshot().expect("snapshot").len() <= PROGRAMME_ROTATION_BYTES {
        let count = statement.plans.len();
        statement.plans.extend(noisy_plans(count..count + 30));
        document.state(author, Some(&statement)).expect("stated");
    }
    let kept = store::claim_team_document(&device.store, &name, REPOSITORY, ForeignOwner::Keep);
    assert!(kept.expect("claim"));
    store::merge_team_snapshot(&device.store, &name, |_| document.snapshot()).expect("saved");
    let stored = StoredSpaceDocument {
        name,
        root: programme.root().to_owned(),
        scope: programme.scope().to_owned(),
    };
    store::register_linked_document(&device.store, REPOSITORY, &stored).expect("registered");
}

async fn shown(device: &Device, seed: u8) -> Vec<String> {
    let seen = shared(device, seed).await;
    assert_eq!(seen.len(), 1);
    keys(&seen[0].analysis().expect("analysis")).into_iter().map(str::to_owned).collect()
}

#[tokio::test]
async fn an_outgrown_programme_moves_to_a_new_document_that_only_an_admin_can_open() {
    let (_repository, git_dir) = bare_repository();
    let base = rollout();
    let mut team = Team::new();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    let removed = team.device(REMOVED);
    hold(&reader, &git_dir, &base, &["two"]).await;
    hold(&removed, &git_dir, &base, &["gone"]).await;
    assert_eq!(reader.publish().await, 1);
    assert_eq!(removed.publish().await, 1);

    let programme = DocumentIdentity::programme(space(), &"a".repeat(40), &base.multiplan.id);
    let programme = programme.expect("programme");
    let next = programme.next_generation(space()).expect("next");
    let forged = MultiplanDocument::named(&next.name(), 2).expect("document");
    assert!(forged.arrive(&key(REMOVED)).expect("arrived"));
    let forged = forged.all_updates().expect("updates");
    let form = UpdateForm::Difference;
    let forged = SpaceEntry::seal(&team.keys, &identity(REMOVED), &next, form, &forged);
    team.log.add(&forged.expect("sealed"));
    owner.pull().await;
    assert_eq!(shown(&owner, OWNER).await, ["gone", "two"]);

    team.change(&[SpaceChange::RemoveDevice(identity(REMOVED).device_id())]);
    reader.pull().await;
    overgrow(&owner, &key(REMOVED), &programme);
    hold(&owner, &git_dir, &base, &["one"]).await;
    owner.publish().await;
    let plan = shared(&owner, OWNER).await.remove(0).snapshot.prs.remove(0).id;
    let pointer = present(&owner, OWNER, &base.multiplan.id).await;
    let watcher = present(&reader, READER, &base.multiplan.id).await;
    let frame = pointing(&pointer, &plan).frame;
    watcher.hear(&identity(OWNER).device_id(), &frame).expect("heard");
    let members = watcher.present().expect("members");
    let cursor = members[0].shown.cursor.as_ref().map(|at| at.plan.clone());
    assert_eq!(cursor, Some(format!("{}-two", base.multiplan.id)));
    reader.pull().await;
    let logged = store::list_space_entries(&reader.store, &SPACE).expect("entries");
    let name = programme.name();
    let old = logged.iter().filter(|(_, row)| row.document.as_ref() == Some(&name));
    let old: Vec<u64> = old.map(|(seq, _)| *seq).collect();
    assert_eq!(old.len(), 2);
    team.log.overwrite(&old).await;
    assert_ne!(reader.pull().await.unsaved_entries, 0);
    owner.publish().await;
    let late = team.device(OWNER);
    late.pull().await;
    assert_eq!(shown(&late, OWNER).await, ["one", "two"]);

    assert_eq!(reader.publish().await, 1);
    owner.make_room().await.expect("room");
    assert_eq!(team.log.hashes().len(), 7);
    let late = team.device(OWNER);
    late.pull().await;
    assert_eq!(shown(&late, OWNER).await, ["one", "two"]);
    assert_eq!(reader.pull().await.unsaved_entries, 0);
    assert_eq!(reader.publish().await, 0);
}

#[tokio::test]
async fn a_full_space_frees_a_long_document_in_parts_and_a_stopped_attempt_is_continued() {
    let team = Team::new();
    let owner = team.device(OWNER);
    let id = rollout().multiplan.id;
    let programme = DocumentIdentity::programme(space(), &"a".repeat(40), &id).expect("programme");
    let entries = long_history(&team, READER, &programme);
    for entry in &entries {
        team.log.add(entry);
    }
    owner.pull().await;
    let largest = entries.iter().map(Vec::len).max().expect("entries");
    let log = team.log.clone();
    team.log.with(|relay| {
        relay.limit = Some(relay.stored() + 2 * largest);
        relay.on_put = Some(Box::new(move || log.with(|relay| relay.answers_left = Some(1))));
    });
    assert!(owner.make_room().await.is_err());
    let first = team.log.hashes().last().copied().expect("first part");

    owner.make_room().await.expect("room");
    let left = team.log.with(|relay| relay.blobs.values().filter(|b| entries.contains(b)).count());
    assert_eq!(left, 0);
    let late = team.device(REMOVED);
    late.pull().await;
    let rows = logged(&late);
    let copies = rows.iter().filter(|row| {
        row.kind == StoredSpaceEntryKind::FullExport && row.state == StoredSpaceEntryState::Merged
    });
    let copies: Vec<_> = copies.map(|row| row.hash).collect();
    assert_eq!(copies.len(), 2);
    assert!(copies.contains(&first));
}

fn logged(device: &Device) -> Vec<StoredSpaceEntry> {
    let rows = store::list_space_entries(&device.store, &SPACE).expect("entries");
    rows.into_iter().map(|(_, row)| row).collect()
}

#[tokio::test]
async fn an_old_programme_document_stays_in_the_log_until_the_new_one_is_there() {
    let (_repository, git_dir) = bare_repository();
    let base = rollout();
    let mut team = Team::new();
    team.change(&[SpaceChange::RemoveDevice(identity(REMOVED).device_id())]);
    let owner = team.device(OWNER);
    let programme = DocumentIdentity::programme(space(), &"a".repeat(40), &base.multiplan.id);
    let programme = programme.expect("programme");
    let entries = long_history(&team, OWNER, &programme);
    for entry in &entries {
        team.log.add(entry);
    }
    owner.pull().await;
    overgrow(&owner, &key(REMOVED), &programme);
    hold(&owner, &git_dir, &base, &["one"]).await;
    let (mut replica, mut log) = (owner.connect().await, team.log.clone());
    log.with(|relay| relay.full = true);
    assert!(publish(&mut replica, &mut log).await.is_err());

    log.with(|relay| relay.stop = Some(Stop::AfterReplace));
    assert!(make_room(&mut replica, &mut log).await.is_err());
    assert_eq!(log.with(|relay| relay.stop), None);
    let left = log.with(|relay| relay.blobs.values().filter(|b| entries.contains(b)).count());
    assert_eq!(left, 0);
    let late = team.device(READER);
    late.pull().await;
    assert_eq!(shown(&late, READER).await, ["one"]);
}

#[tokio::test]
async fn a_copy_that_another_device_of_the_owner_removed_is_not_relied_on() {
    let mut team = Team::new();
    let code = DeviceCode::new(&identity(SECOND), "second").expect("device code");
    let pasted_at = team.keys.head();
    team.change(&[SpaceChange::Admit { code: &code, seat: Seat::Owner, pasted_at }]);
    let (first, second) = (team.device(OWNER), team.device(SECOND));
    let id = rollout().multiplan.id;
    let programme = DocumentIdentity::programme(space(), &"a".repeat(40), &id).expect("programme");
    let entries = long_history(&team, READER, &programme);
    let (early, later) = entries.split_at(entries.len() * 3 / 4);
    for entry in early {
        team.log.add(entry);
    }
    first.make_room().await.expect("room");
    for entry in later.iter().chain(&later[..2]) {
        team.log.add(entry);
    }

    let log = team.log.clone();
    let shared = log.clone();
    let between = move || {
        shared.with(|relay| relay.stop = Some(Stop::AfterReplace));
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
        let runtime = runtime.expect("runtime");
        let swept = std::thread::spawn(move || runtime.block_on(first.make_room()).is_err());
        assert!(swept.join().expect("thread"));
        assert_eq!(shared.with(|relay| relay.stop), None);
    };
    team.log.with(|relay| {
        relay.on_put =
            Some(Box::new(move || log.with(|relay| relay.on_put = Some(Box::new(between)))));
    });
    assert!(second.make_room().await.is_err());
    assert!(team.log.with(|relay| relay.on_put.is_none()));

    let late = team.device(REMOVED);
    late.pull().await;
    let rows = logged(&late);
    assert!(rows.len() > later.len());
    assert!(rows.iter().all(|row| row.state == StoredSpaceEntryState::Merged));
}

fn run_of_last_week(repository: &str) -> AgentRunRecord {
    let started_at_ms = now_ms().expect("clock") - WEEK_MS;
    AgentRunRecord {
        run: AgentRun {
            run_id: AgentRunId::from_bytes([1; 16]),
            run_group_id: RunGroupId::new("group".to_owned()).expect("group"),
            repository_id: repository.to_owned(),
            display_name: Some("Fix the secret customer import".to_owned()),
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::Author,
            state: RunState::Queued,
            required_isolation: IsolationClass::MicroVm,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: started_at_ms,
            updated_at_ms: started_at_ms,
        },
        resume_session_id: None,
        source_worktree_path: None,
        task_ref: "secret task".to_owned(),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    }
}

fn weekly_totals(device: &Device) -> Vec<WeeklyTotal> {
    let name = DocumentIdentity::weekly_totals(space(), &"a".repeat(40)).expect("identity").name();
    let document = WeeklyTotalsDocument::named(&name, 1).expect("document");
    for update in store::list_team_changes(&device.store, &name).expect("stored") {
        document.merge(&update).expect("merge");
    }
    let owner = BTreeSet::from([key(OWNER).device_id().to_hex()]);
    document.totals(&owner).expect("totals").into_iter().map(|stated| stated.total).collect()
}

#[tokio::test]
async fn weekly_totals_leave_the_device_only_while_the_switch_is_on() {
    let (_repository, git_dir) = bare_repository();
    let team = Team::new();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    for device in [&owner, &reader] {
        register(device, &git_dir).await;
    }
    let record = run_of_last_week(&git_dir);
    let expected = WeeklyTotal {
        week_start_ms: week_start_ms(record.run.created_at_ms),
        repository: None,
        agent: None,
        runs: 1,
        finished: 0,
        completed: 0,
        duration_ms: 0,
        delivered: 0,
        merged: 0,
        edited: 0,
        edit_known: 0,
    };
    owner.store.insert_agent_run(record).await.expect("run");
    let share = |on| {
        update_app_settings(&owner.store, |settings| {
            settings.presence.share_weekly_totals = on;
            Ok(())
        })
        .expect("settings");
    };
    assert_eq!(owner.publish().await, 0);
    share(true);
    assert_eq!(owner.publish().await, 1);
    reader.pull().await;
    assert_eq!(weekly_totals(&reader), [expected]);
    share(false);
    assert_eq!(owner.publish().await, 1);
    reader.pull().await;
    assert!(weekly_totals(&reader).is_empty());
    share(true);
    assert_eq!(owner.publish().await, 1);
    let scope = trust_scope_at(&owner.store, &git_dir).expect("trust scope");
    for linked in [scope.as_str(), REPOSITORY] {
        assert!(store::unlink_space_repository(&owner.store, linked).expect("unlinked"));
    }
    assert_eq!(owner.publish().await, 1);
    reader.pull().await;
    assert!(weekly_totals(&reader).is_empty());
}
