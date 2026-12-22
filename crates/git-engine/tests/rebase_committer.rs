use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

use git2::{Oid, Repository, ResetType, Signature, Time};
use tempfile::TempDir;

const ORIGINAL_NAME: &str = "Original Author";
const ORIGINAL_EMAIL: &str = "original@example.test";
const CURRENT_NAME: &str = "Configured Committer";
const CURRENT_EMAIL: &str = "configured@example.test";
const ORIGINAL_TIMESTAMP: i64 = 1_000_000_000;
const EXPECTED_REPLAY_STEPS: usize = 1;

struct Fixture {
    directory: TempDir,
    repository: Repository,
    upstream: Oid,
    original: Oid,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("fixture directory");
        let repository = Repository::init(directory.path()).expect("fixture repository");
        let mut config = repository.config().expect("repository config");
        config.set_str("user.name", CURRENT_NAME).expect("configured user name");
        config.set_str("user.email", CURRENT_EMAIL).expect("configured user email");
        drop(config);

        let base = commit(&repository, "base.txt", "base\n", "base", None);
        let upstream = commit(&repository, "upstream.txt", "upstream\n", "upstream", Some(base));
        repository
            .branch("upstream", &repository.find_commit(upstream).expect("upstream commit"), false)
            .expect("upstream branch");
        let base_object = repository.find_object(base, None).expect("base object");
        repository.reset(&base_object, ResetType::Hard, None).expect("reset to base");
        drop(base_object);
        let original = commit(&repository, "topic.txt", "topic\n", "topic", Some(base));
        Self { directory, repository, upstream, original }
    }

    fn path(&self) -> &Path {
        self.directory.path()
    }

    fn path_str(&self) -> &str {
        self.path().to_str().expect("fixture path must be UTF-8")
    }
}

fn commit(
    repository: &Repository,
    file: &str,
    contents: &str,
    message: &str,
    parent: Option<Oid>,
) -> Oid {
    fs::write(repository.workdir().expect("workdir").join(file), contents).expect("write file");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(file)).expect("stage file");
    index.write().expect("write index");
    let tree_oid = index.write_tree().expect("write tree");
    let tree = repository.find_tree(tree_oid).expect("tree");
    let original = Signature::new(ORIGINAL_NAME, ORIGINAL_EMAIL, &Time::new(ORIGINAL_TIMESTAMP, 0))
        .expect("original signature");
    let parent = parent.map(|oid| repository.find_commit(oid).expect("parent commit"));
    repository
        .commit(
            Some("HEAD"),
            &original,
            &original,
            message,
            &tree,
            &parent.iter().collect::<Vec<_>>(),
        )
        .expect("fixture commit")
}

fn current_timestamp() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).expect("system time").as_secs() as i64
}

#[test]
fn replay_committer_matches_git_rebase_with_local_user_config() {
    let gitvane = Fixture::new();
    let git = Fixture::new();
    let original = gitvane.repository.find_commit(gitvane.original).expect("original commit");
    let plan = git_engine::build_rebase_plan(
        gitvane.path_str(),
        &gitvane.upstream.to_string(),
        &gitvane.original.to_string(),
    )
    .expect("rebase plan");
    assert_eq!(plan.steps.len(), EXPECTED_REPLAY_STEPS, "expected one replay step");

    let before = current_timestamp();
    let execution = git_engine::execute_rebase_plan(
        gitvane.path_str(),
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("GitVane rebase");
    let output = Command::new("git")
        .arg("-C")
        .arg(git.path())
        .args(["rebase", "upstream"])
        .output()
        .expect("stock git rebase");
    assert!(
        output.status.success(),
        "stock git rebase failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let after = current_timestamp();

    let gitvane_replayed = gitvane
        .repository
        .find_commit(Oid::from_str(&execution.sequencer_head_oid).expect("replayed oid"))
        .expect("GitVane replayed commit");
    let git_replayed = git
        .repository
        .head()
        .expect("stock git head")
        .peel_to_commit()
        .expect("stock git replayed commit");
    let gitvane_author = gitvane_replayed.author();
    let original_author = original.author();
    let git_author = git_replayed.author();
    assert_eq!(gitvane_author.name(), original_author.name());
    assert_eq!(gitvane_author.email(), original_author.email());
    assert_eq!(gitvane_author.when(), original_author.when());
    assert_eq!(gitvane_author.name(), git_author.name());
    assert_eq!(gitvane_author.email(), git_author.email());
    assert_eq!(gitvane_author.when(), git_author.when());

    let gitvane_committer = gitvane_replayed.committer();
    let git_committer = git_replayed.committer();
    let configured = gitvane.repository.committer_from_env().expect("configured committer");
    assert_eq!(gitvane_committer.name(), configured.name());
    assert_eq!(gitvane_committer.email(), configured.email());
    assert_eq!(gitvane_committer.name(), git_committer.name());
    assert_eq!(gitvane_committer.email(), git_committer.email());
    assert_ne!(gitvane_committer.name(), original.committer().name());
    if std::env::var_os("GIT_COMMITTER_DATE").is_some() {
        assert_eq!(gitvane_committer.when().seconds(), git_committer.when().seconds());
    } else {
        assert!(gitvane_committer.when().seconds() >= before);
        assert!(gitvane_committer.when().seconds() <= after);
        assert!(git_committer.when().seconds() >= before);
        assert!(git_committer.when().seconds() <= after);
    }
}
