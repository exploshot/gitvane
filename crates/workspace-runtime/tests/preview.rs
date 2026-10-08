use std::path::Path;

use git2::{Repository, Signature};
use shared_types::preview::{
    PREVIEW_SCHEMA_VERSION, PreviewCapabilities, PreviewCommand, PreviewIdentity, PreviewProposal,
    PreviewReadiness, PreviewStartAuthorization,
};
use workspace_runtime::preview::prepare_preview_workspace;

const IMAGE: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const FIRST_CONTENT: &str = "first revision\n";
const SECOND_CONTENT: &str = "active revision\n";

fn commit(repository: &Repository, root: &Path, content: &str) -> git2::Oid {
    let file = root.join("web/index.html");
    std::fs::create_dir_all(file.parent().expect("parent")).expect("web directory");
    std::fs::write(&file, content).expect("worktree content");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new("web/index.html")).expect("stage");
    let tree_id = index.write_tree().expect("tree id");
    index.write().expect("index write");
    let tree = repository.find_tree(tree_id).expect("tree");
    let signature = Signature::now("Preview Test", "preview@gitvane.invalid").expect("signature");
    let parent = repository.head().ok().and_then(|head| head.peel_to_commit().ok());
    match parent {
        Some(parent) => repository
            .commit(Some("HEAD"), &signature, &signature, "revision", &tree, &[&parent])
            .expect("commit"),
        None => repository
            .commit(Some("HEAD"), &signature, &signature, "revision", &tree, &[])
            .expect("commit"),
    }
}

fn proposal() -> PreviewProposal {
    PreviewProposal {
        schema_version: PREVIEW_SCHEMA_VERSION,
        project_root: "web".to_owned(),
        image: IMAGE.to_owned(),
        toolchain: "node20".to_owned(),
        install: PreviewCommand { executable: "npm".to_owned(), args: vec!["ci".to_owned()] },
        start: PreviewCommand { executable: "npm".to_owned(), args: vec!["run".to_owned()] },
        readiness: PreviewReadiness { port: 3000, route: "/health".to_owned() },
        capabilities: PreviewCapabilities { browser: true, screenshots: true, interaction: false },
        requirements: Vec::new(),
    }
}

#[test]
fn preview_workspace_uses_exact_detached_revision_without_switching_active_checkout() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let reviewed = commit(&repository, directory.path(), FIRST_CONTENT);
    let active = commit(&repository, directory.path(), SECOND_CONTENT);
    let authorization = PreviewStartAuthorization::reviewer_action(PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: reviewed.to_string(),
    })
    .expect("authorization");
    let workspace = prepare_preview_workspace(
        &authorization,
        directory.path().to_str().expect("path"),
        &proposal(),
    )
    .expect("workspace");
    let isolated = Repository::open(workspace.path()).expect("isolated repository");
    assert_eq!(isolated.head().expect("head").target(), Some(reviewed));
    assert!(!isolated.head().expect("head").is_branch());
    assert_eq!(
        std::fs::read_to_string(workspace.path().join("web/index.html")).expect("reviewed file"),
        FIRST_CONTENT
    );
    assert_eq!(repository.head().expect("active head").target(), Some(active));
    assert_eq!(
        std::fs::read_to_string(directory.path().join("web/index.html")).expect("active file"),
        SECOND_CONTENT
    );
    drop(isolated);
    workspace.remove().expect("cleanup");
}

#[test]
fn preview_workspace_rejects_missing_project_root_and_cleans_up() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let reviewed = commit(&repository, directory.path(), FIRST_CONTENT);
    let authorization = PreviewStartAuthorization::reviewer_action(PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: reviewed.to_string(),
    })
    .expect("authorization");
    let mut proposal = proposal();
    proposal.project_root = "missing".to_owned();
    assert!(
        prepare_preview_workspace(
            &authorization,
            directory.path().to_str().expect("path"),
            &proposal
        )
        .is_err()
    );
    assert_eq!(repository.head().expect("head").target(), Some(reviewed));
}
