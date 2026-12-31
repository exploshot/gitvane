use std::path::PathBuf;
use std::sync::Arc;

use git_engine::GitEnvironmentPolicy;
use git_fixtures::{commit_files, test_signature};
use store::{SpaceHash, StoredSpaceLink};
use tempfile::TempDir;
use workspace_runtime::code_index::{
    CodeIndexService, CodeShare, CodeShareReport, share_code_index,
};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{ReadOperation, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::team_identity::trust_scope_at;

use crate::space_sync::{Device, OWNER, READER, SPACE, Team};

struct Checkout {
    device: Device,
    root: TempDir,
    path: PathBuf,
}

impl Checkout {
    fn new(device: Device) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("repository");
        let repo = git2::Repository::init(&path).unwrap();
        let files = [("a.rs", "fn alpha_search() {}\n"), ("b.rs", "fn beta_search() {}\n")];
        commit_files(&repo, &files, &test_signature());
        let scope = trust_scope_at(&device.store, path.to_str().unwrap()).unwrap();
        let link = StoredSpaceLink { root: "b".repeat(40), space: SPACE };
        store::link_space_repository(&device.store, &scope, &link, None).unwrap();
        Self { device, root, path }
    }

    fn switch_on(&self) {
        store::set_code_index_sharing(&self.device.store, &SPACE, true).unwrap();
    }

    fn index(&self) -> Arc<CodeIndexService> {
        Arc::new(CodeIndexService::new(self.root.path().join("data")))
    }

    async fn share(&self, team: &Team) -> CodeShare {
        self.share_with(self.index(), team).await
    }

    async fn share_with(&self, index: Arc<CodeIndexService>, team: &Team) -> CodeShare {
        let mut replica = self.device.connect().await;
        let path = self.path.to_str().unwrap().to_owned();
        share_code_index(index, &mut replica, &mut team.log.clone(), path).await.unwrap()
    }

    async fn build(&self) -> u32 {
        let scope = Arc::new(RepositoryScope::default());
        let identity = repository_identity_from_directory(&self.path).unwrap();
        scope.grant_repository_identity(identity, &self.path, GrantSource::UserDialog).unwrap();
        let service = Arc::new(CodeIndexService::new(self.root.path().join("data")));
        execute_read(
            scope,
            &GitScheduler::new(Default::default()).unwrap(),
            ReadServices { code_index: Some(service), ..Default::default() },
            self.path.clone(),
            ReadOperation::CodeIndexBuild {},
            None,
            GitEnvironmentPolicy::ScrubInherited,
        )
        .await
        .unwrap()
        .into_code_index_build()
        .unwrap()
        .indexed
    }
}

fn shared(team: &Team) -> Vec<SpaceHash> {
    team.log.with(|relay| relay.index.values().copied().collect())
}

fn report(fetched: u32, refused: u32, published: u32) -> CodeShare {
    CodeShare::Shared(CodeShareReport { fetched, refused, published })
}

#[tokio::test]
async fn a_member_takes_over_the_parts_another_member_published() {
    let team = Team::new();
    team.log.with(|relay| relay.shares_index = true);
    let (owner, reader) = (Checkout::new(team.device(OWNER)), Checkout::new(team.device(READER)));
    owner.switch_on();
    reader.switch_on();
    assert_eq!(owner.build().await, 2);
    assert_eq!(owner.share(&team).await, report(0, 0, 2));
    assert_eq!(shared(&team).len(), 2);

    assert_eq!(reader.share(&team).await, report(2, 0, 0));
    assert_eq!(reader.build().await, 0);
}

#[tokio::test]
async fn a_damaged_or_foreign_part_is_refused() {
    let team = Team::new();
    team.log.with(|relay| relay.shares_index = true);
    let (owner, reader) = (Checkout::new(team.device(OWNER)), Checkout::new(team.device(READER)));
    owner.switch_on();
    reader.switch_on();
    owner.build().await;
    owner.share(&team).await;
    let parts = shared(&team);
    let [first, second] = parts[..] else { panic!("{parts:?}") };
    team.log.with(|relay| {
        let moved = relay.blobs[&first].clone();
        relay.blobs.insert(second, moved);
        relay.blobs.get_mut(&first).unwrap().truncate(8);
    });

    assert_eq!(reader.share(&team).await, report(0, 2, 0));
    assert_eq!(reader.build().await, 2);
}

#[tokio::test]
async fn nothing_is_sent_while_the_switch_is_off_and_a_server_without_the_feature_is_quiet() {
    let team = Team::new();
    let owner = Checkout::new(team.device(OWNER));
    owner.build().await;
    let before = team.log.with(|relay| (relay.blobs.len(), relay.reads));
    team.log.with(|relay| relay.shares_index = true);
    assert_eq!(owner.share(&team).await, CodeShare::Off);

    owner.switch_on();
    team.log.with(|relay| relay.shares_index = false);
    assert_eq!(owner.share(&team).await, CodeShare::Unavailable);
    assert_eq!(team.log.with(|relay| relay.index_calls), 0);
    assert_eq!(team.log.with(|relay| (relay.blobs.len(), relay.reads)), before);
}

#[tokio::test]
async fn a_full_index_is_reported_once_and_nothing_is_uploaded_until_it_has_room() {
    let team = Team::new();
    team.log.with(|relay| (relay.shares_index, relay.index_full) = (true, true));
    let owner = Checkout::new(team.device(OWNER));
    owner.switch_on();
    owner.build().await;
    let stored = team.log.with(|relay| relay.blobs.len());
    let index = owner.index();
    let empty = CodeShareReport::default();

    let first = owner.share_with(Arc::clone(&index), &team).await;
    assert_eq!(first, CodeShare::BecameFull(empty));
    assert_eq!(owner.share_with(Arc::clone(&index), &team).await, CodeShare::Shared(empty));
    assert_eq!(team.log.with(|relay| relay.blobs.len()), stored);

    team.log.with(|relay| relay.index_full = false);
    assert_eq!(owner.share_with(index, &team).await, report(0, 0, 2));
}
