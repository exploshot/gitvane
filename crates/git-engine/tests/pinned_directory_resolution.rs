use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use git2::{Repository, Signature, build::CheckoutBuilder};
use shared_types::{ConflictResolution, ConflictResolutionChoice};

const CONFLICT_FILE: &str = "conflict.txt";
const BASE_CONTENT: &str = "shared\n";
const OURS_CONTENT: &str = "ours\n";
const THEIRS_CONTENT: &str = "theirs\n";
const THEIRS_BRANCH: &str = "refs/heads/theirs";
const EXPECTED_CONFLICT_COUNT: usize = 1;
const EXPECTED_STAGE_COUNT: usize = 3;
const CONFLICT_STAGES: [i32; 3] = [1, 2, 3];
const GIT_DIRECTORY: &str = ".git";
const MOVED_GIT_DIRECTORY: &str = ".git-original";
const INDEX_STAGE_MASK: u16 = 0x3000;
const INDEX_STAGE_SHIFT: u16 = 12;
const HEAD_FILE: &str = "HEAD";
const REPLACEMENT_MARKER: &str = "replacement";

struct Fixture {
    _scratch: tempfile::TempDir,
    path: PathBuf,
}

fn signature() -> Signature<'static> {
    Signature::now("Test Author", "author@example.test").expect("signature")
}

fn commit_file(repo: &Repository, reference: &str, message: &str, content: &str) {
    std::fs::write(repo.workdir().expect("workdir").join(CONFLICT_FILE), content)
        .expect("write fixture file");
    let mut index = repo.index().expect("index");
    index.add_path(Path::new(CONFLICT_FILE)).expect("stage fixture file");
    index.write().expect("write index");
    let tree = repo.find_tree(index.write_tree().expect("write tree")).expect("tree");
    let parents = match repo.head() {
        Ok(head) => vec![head.peel_to_commit().expect("head commit")],
        Err(_) => Vec::new(),
    };
    let parent_refs = parents.iter().collect::<Vec<_>>();
    let author = signature();
    repo.commit(Some(reference), &author, &author, message, &tree, &parent_refs)
        .expect("commit fixture");
}

fn conflicted_repository() -> Fixture {
    let scratch = tempfile::tempdir().expect("scratch directory");
    let path = scratch.path().canonicalize().expect("canonical scratch directory");
    let repo = Repository::init(&path).expect("init repository");

    commit_file(&repo, "HEAD", "base", BASE_CONTENT);
    let base = repo.head().expect("head").peel_to_commit().expect("base commit");
    commit_file(&repo, "HEAD", "ours", OURS_CONTENT);
    let ours = repo.head().expect("head").peel_to_commit().expect("ours commit");

    let mut checkout = CheckoutBuilder::new();
    checkout.force();
    repo.checkout_tree(base.as_object(), Some(&mut checkout)).expect("checkout base");
    repo.set_head_detached(base.id()).expect("detach at base");
    commit_file(&repo, THEIRS_BRANCH, "theirs", THEIRS_CONTENT);
    let theirs = repo.find_reference(THEIRS_BRANCH).expect("theirs ref").target().expect("target");

    repo.set_head_detached(ours.id()).expect("detach at ours");
    repo.checkout_tree(ours.as_object(), Some(&mut checkout)).expect("checkout ours");
    let annotated = repo.find_annotated_commit(theirs).expect("annotated theirs");
    repo.merge(&[&annotated], None, None).expect("merge must conflict");
    Fixture { _scratch: scratch, path }
}

fn conflict_stages(repo: &Repository) -> Vec<i32> {
    let mut index = repo.index().expect("index");
    index.read(true).expect("reload index");
    index
        .iter()
        .filter(|entry| entry.path == CONFLICT_FILE.as_bytes())
        .map(|entry| i32::from((entry.flags & INDEX_STAGE_MASK) >> INDEX_STAGE_SHIFT))
        .filter(|stage| *stage != 0)
        .collect()
}

#[test]
fn accepting_theirs_clears_a_three_stage_conflict_through_the_pinned_index() {
    let fixture = conflicted_repository();
    let repo = Repository::open(&fixture.path).expect("open repository");

    let mut stages = conflict_stages(&repo);
    stages.sort_unstable();
    let stage_population = stages.len();
    assert!(stage_population >= EXPECTED_STAGE_COUNT, "stage population {stage_population}");
    assert_eq!(stages, CONFLICT_STAGES);
    let conflicts = git_engine::get_merge_conflicts(fixture.path.to_str().expect("utf-8 path"))
        .expect("read conflicts");
    let conflict_population = conflicts.len();
    assert!(conflict_population >= EXPECTED_CONFLICT_COUNT, "population {conflict_population}");
    assert_eq!(conflict_population, EXPECTED_CONFLICT_COUNT);
    drop(repo);

    let resolutions = [ConflictResolution {
        path: CONFLICT_FILE.to_owned(),
        choice: ConflictResolutionChoice::Theirs,
    }];
    git_engine::resolve_merge_conflicts(fixture.path.to_str().expect("utf-8 path"), &resolutions)
        .expect("accepting theirs must resolve the conflict");

    let repo = Repository::open(&fixture.path).expect("reopen repository");
    let mut index = repo.index().expect("index");
    index.read(true).expect("reload index");
    assert!(!index.has_conflicts());
    assert!(conflict_stages(&repo).is_empty());
    let staged = index.get_path(Path::new(CONFLICT_FILE), 0).expect("resolved index entry");
    let blob = repo.find_blob(staged.id).expect("resolved blob");
    assert_eq!(blob.content(), THEIRS_CONTENT.as_bytes());
    assert_eq!(
        std::fs::read_to_string(fixture.path.join(CONFLICT_FILE)).expect("worktree file"),
        THEIRS_CONTENT
    );
}

#[test]
fn pinned_directory_path_traverses_into_the_pinned_directory() {
    let fixture = conflicted_repository();
    let git_directory = fixture.path.join(GIT_DIRECTORY);
    let pin = std::fs::File::open(&git_directory).expect("pin gitdir");

    let path = git_engine::pinned_directory_path(&pin).expect("pinned path");

    let through_pin = std::fs::metadata(path.join(HEAD_FILE)).expect("HEAD below pinned path");
    let direct = std::fs::metadata(git_directory.join(HEAD_FILE)).expect("direct HEAD");
    assert_eq!((through_pin.dev(), through_pin.ino()), (direct.dev(), direct.ino()));
}

#[test]
fn swapped_gitdir_fails_closed_after_pinning() {
    let fixture = conflicted_repository();
    let git_directory = fixture.path.join(GIT_DIRECTORY);
    let pin = std::fs::File::open(&git_directory).expect("pin gitdir");
    let pinned = pin.metadata().expect("pinned metadata");
    let path = git_engine::pinned_directory_path(&pin).expect("pinned path");

    std::fs::rename(&git_directory, fixture.path.join(MOVED_GIT_DIRECTORY)).expect("move gitdir");
    std::fs::create_dir(&git_directory).expect("replacement gitdir");
    std::fs::write(git_directory.join(REPLACEMENT_MARKER), b"substituted").expect("marker");

    let confirmation = git_engine::confirm_pinned_directory_path(&pin, &path);

    #[cfg(target_os = "macos")]
    assert!(matches!(
        confirmation,
        Err(shared_errors::Error::RepositoryMetadataChanged { role: "pinned directory", path: checked_path })
            if checked_path == path
    ));
    #[cfg(not(target_os = "macos"))]
    {
        confirmation.expect("descriptor path stays bound to the pinned directory");
        let followed = std::fs::metadata(&path).expect("descriptor path metadata");
        assert_eq!((followed.dev(), followed.ino()), (pinned.dev(), pinned.ino()));
        assert!(!path.join(REPLACEMENT_MARKER).exists());
    }
    let replacement = std::fs::metadata(&git_directory).expect("replacement metadata");
    assert_ne!((replacement.dev(), replacement.ino()), (pinned.dev(), pinned.ino()));
}
