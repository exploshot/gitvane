use crate::common;

use std::path::{Path, PathBuf};

use common::scratch_repo_path;
use git_engine::list_branches_with_checkpoint;
use git2::{Repository, Signature};

struct TestDirectory {
    path: PathBuf,
}

impl TestDirectory {
    fn new(name: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let path = scratch_repo_path(name);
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
    let directory = TestDirectory::new("annotated-tag-uses-its-tagged-commit")?;
    let repo = Repository::init(directory.path())?;
    let commit = create_commit(&repo)?;
    let expected = commit.id().to_string();
    let signature = Signature::now("Test Author", "test@example.com")?;
    repo.tag("release", commit.as_object(), &signature, "release", false)?;
    drop(commit);
    drop(repo);

    let repository_path = directory.path().to_str().expect("test path is UTF-8");
    let tags = list_branches_with_checkpoint(repository_path, &|| Ok(()))?;
    let tag =
        tags.iter().find(|reference| reference.name == "release").ok_or("annotated tag missing")?;

    assert_eq!(tag.target_sha, expected);
    Ok(())
}

#[test]
fn non_commit_tag_is_skipped_while_commit_refs_remain_available()
-> Result<(), Box<dyn std::error::Error>> {
    let directory =
        TestDirectory::new("non-commit-tag-is-skipped-while-commit-refs-remain-available")?;
    let repo = Repository::init(directory.path())?;
    let expected = create_commit(&repo)?.id().to_string();
    repo.remote("team/fork", directory.path().to_str().ok_or("test path is not UTF-8")?)?;
    repo.reference("refs/remotes/team/fork/issue/973-fix", expected.parse()?, true, "test")?;
    let blob_id = repo.blob(b"not a commit")?;
    let blob = repo.find_blob(blob_id)?;
    let signature = Signature::now("Test Author", "test@example.com")?;
    repo.tag("invalid", blob.as_object(), &signature, "invalid", false)?;
    assert_eq!(repo.tag_names(None)?.len(), 1);
    drop(blob);
    drop(repo);

    let repository_path = directory.path().to_str().expect("test path is UTF-8");
    let references = list_branches_with_checkpoint(repository_path, &|| Ok(()))?;
    assert_eq!(references.len(), 2);
    let local = references
        .iter()
        .find(|branch| matches!(branch.kind, shared_types::RefKind::LocalBranch))
        .ok_or("local branch is missing")?;
    assert_eq!(local.target_sha, expected);
    assert_eq!(local.remote_name, None);
    let remote = references
        .iter()
        .find(|branch| matches!(branch.kind, shared_types::RefKind::RemoteBranch))
        .ok_or("remote branch is missing")?;
    assert_eq!(remote.name, "team/fork/issue/973-fix");
    assert_eq!(remote.remote_name.as_deref(), Some("team/fork"));
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_branch_listing_opens_no_ref_outside_branches_and_tags()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new("branch-listing-opens-no-other-ref")?;
    let repo = Repository::init(directory.path())?;
    create_commit(&repo)?;
    drop(repo);
    let namespace = directory.path().join(".git/refs/ngg/undo");
    std::fs::create_dir_all(&namespace)?;
    let fifo = directory.path().join("probe");
    let raw = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(fifo.as_os_str()))?;
    assert_eq!(unsafe { libc::mkfifo(raw.as_ptr(), 0o600) }, 0);
    std::os::unix::fs::symlink(&fifo, namespace.join("probe"))?;
    let opens = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = std::sync::Arc::clone(&opens);
    std::thread::spawn(move || {
        while std::fs::OpenOptions::new().write(true).open(&fifo).is_ok() {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    });
    let path = directory.path().to_str().ok_or("path")?.to_owned();
    let (done, listing) = std::sync::mpsc::channel();
    std::thread::spawn(move || done.send(git_engine::list_branch_refs(&path)));

    let listed = listing.recv_timeout(std::time::Duration::from_secs(30))??;

    assert!(!listed.is_empty());
    assert_eq!(opens.load(std::sync::atomic::Ordering::SeqCst), 0);
    Ok(())
}
