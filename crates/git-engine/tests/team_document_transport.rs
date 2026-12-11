use git_engine::{
    GitEnvironmentPolicy, MissingCredentialSource, fetch_team_documents, publish_team_document,
    push_team_document, read_team_document_updates,
};
use git2::Repository;
use shared_errors::Result;
use team_docs::GraphDocument;

use crate::common::bare_remote::{BareRemoteFixture, ORIGIN};
use crate::common::scratch_repo_path;

const DOCUMENT: &str = "review-graph";
const FIRST: (&str, u64) = ("peer-a", 1);
const SECOND: (&str, u64) = ("peer-b", 2);
const FIXTURE: &str = "team_document_transport";
const SECOND_CLONE: &str = "team_document_second_clone";

fn path_of(repository: &Repository) -> String {
    repository.workdir().unwrap().to_str().unwrap().to_owned()
}

fn publish_and_push(repo_path: &str, peer: (&str, u64), document: &GraphDocument) -> Result<()> {
    publish_team_document(repo_path, DOCUMENT, peer.0, &document.all_updates()?)?;
    push_team_document(
        repo_path,
        ORIGIN,
        DOCUMENT,
        peer.0,
        &MissingCredentialSource,
        &|_| Ok(()),
        GitEnvironmentPolicy::ScrubInherited,
    )
}

fn pull(repo_path: &str, document: &GraphDocument) -> Result<usize> {
    fetch_team_documents(
        repo_path,
        ORIGIN,
        &MissingCredentialSource,
        GitEnvironmentPolicy::ScrubInherited,
    )?;
    let updates = read_team_document_updates(repo_path, DOCUMENT)?.updates;
    for update in &updates {
        document.merge(&update.bytes)?;
    }
    Ok(updates.len())
}

#[test]
fn offline_clones_converge_through_refs() -> Result<()> {
    let fixture = BareRemoteFixture::new(FIXTURE);
    let first_path = path_of(&fixture.local);
    let second_directory = scratch_repo_path(SECOND_CLONE);
    let second =
        Repository::clone(fixture.remote.path().to_str().unwrap(), &second_directory).unwrap();
    let second_path = path_of(&second);

    let first_document = GraphDocument::new(FIRST.1)?;
    first_document.add_node("pr1")?;
    let second_document = GraphDocument::new(SECOND.1)?;
    second_document.add_node("pr2")?;

    publish_and_push(&first_path, FIRST, &first_document)?;
    publish_and_push(&second_path, SECOND, &second_document)?;

    let first_seen = pull(&first_path, &first_document)?;
    let second_seen = pull(&second_path, &second_document)?;
    assert_eq!(first_seen, 3);
    assert_eq!(second_seen, 3);
    assert_eq!(first_document.nodes(), vec!["pr1".to_owned(), "pr2".to_owned()]);
    assert_eq!(first_document.nodes(), second_document.nodes());
    std::fs::remove_dir_all(second_directory).unwrap();
    Ok(())
}
