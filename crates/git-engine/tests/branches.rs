use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use git2::{Repository, Signature};
use git_engine::list_branches;

struct TestDirectory {
    path: PathBuf,
}

impl TestDirectory {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path =
            std::env::temp_dir().join(format!("ngg-git-engine-{timestamp}-{}", std::process::id()));
        std::fs::create_dir(&path)?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn create_commit(repo: &Repository) -> Result<git2::Commit<'_>, git2::Error> {
    let tree_id = repo.treebuilder(None)?.write()?;
    let tree = repo.find_tree(tree_id)?;
    let signature = Signature::now("Test Author", "test@example.com")?;
    let commit_id = repo.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])?;
    repo.find_commit(commit_id)
}

#[test]
fn annotated_tag_uses_its_tagged_commit() -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let repo = Repository::init(directory.path())?;
    let commit = create_commit(&repo)?;
    let expected = commit.id().to_string();
    let signature = Signature::now("Test Author", "test@example.com")?;
    repo.tag("release", commit.as_object(), &signature, "release", false)?;
    drop(commit);
    drop(repo);

    let repository_path = directory.path().to_str().expect("test path is UTF-8");
    let tags = list_branches(repository_path)?;
    let tag =
        tags.iter().find(|reference| reference.name == "release").ok_or("annotated tag missing")?;

    assert_eq!(tag.target_sha, expected);
    Ok(())
}

#[test]
fn non_commit_tag_is_skipped_while_commit_refs_remain_available(
) -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let repo = Repository::init(directory.path())?;
    let expected = create_commit(&repo)?.id().to_string();
    let blob_id = repo.blob(b"not a commit")?;
    let blob = repo.find_blob(blob_id)?;
    let signature = Signature::now("Test Author", "test@example.com")?;
    repo.tag("invalid", blob.as_object(), &signature, "invalid", false)?;
    assert_eq!(repo.tag_names(None)?.len(), 1);
    drop(blob);
    drop(repo);

    let repository_path = directory.path().to_str().expect("test path is UTF-8");
    let references = list_branches(repository_path)?;
    assert_eq!(references.len(), 1);
    assert_eq!(references[0].target_sha, expected);
    assert!(matches!(references[0].kind, shared_types::RefKind::LocalBranch));
    Ok(())
}
