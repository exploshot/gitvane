use crate::common;

use common::{commit_all, scratch_repo_path, write_file};
use git_engine::GitEnvironmentPolicy;
use git2::Repository;
use test_support::stage;

const ENVIRONMENT: GitEnvironmentPolicy = GitEnvironmentPolicy::ScrubInherited;
const TEMPLATE_RELATIVE: &str = "templates/commit.txt";
const TEMPLATE_BODY: &str = "Follow the house style.\n";
const GITMESSAGE_BODY: &str = "Use imperative mood.\n";
const UNTRACKED_GITMESSAGE_BODY: &str = "ignore me, I am untracked\n";

#[test]
fn reads_the_configured_template_and_a_tracked_gitmessage() {
    let directory = scratch_repo_path("commit-message-rules-configured");
    std::fs::create_dir_all(&directory).unwrap();
    let repo = Repository::init(&directory).unwrap();
    write_file(&directory, TEMPLATE_RELATIVE, TEMPLATE_BODY);
    write_file(&directory, ".gitmessage", GITMESSAGE_BODY);
    stage(&repo, TEMPLATE_RELATIVE);
    stage(&repo, ".gitmessage");
    commit_all(&repo, "seed rules", None);
    repo.config().unwrap().set_str("commit.template", TEMPLATE_RELATIVE).unwrap();

    let path = directory.to_str().unwrap();
    let rules = git_engine::commit_message_rules(path, ENVIRONMENT).unwrap();

    assert_eq!(rules.len(), 2);
    assert!(
        rules.iter().any(|rule| rule.source == "commit.template" && rule.content == TEMPLATE_BODY)
    );
    assert!(
        rules.iter().any(|rule| rule.source == ".gitmessage" && rule.content == GITMESSAGE_BODY)
    );
}

#[test]
fn ignores_an_untracked_gitmessage_and_a_template_outside_the_root() {
    let directory = scratch_repo_path("commit-message-rules-untracked");
    std::fs::create_dir_all(&directory).unwrap();
    let repo = Repository::init(&directory).unwrap();
    write_file(&directory, "tracked.txt", "content\n");
    stage(&repo, "tracked.txt");
    commit_all(&repo, "seed", None);
    write_file(&directory, ".gitmessage", UNTRACKED_GITMESSAGE_BODY);
    repo.config().unwrap().set_str("commit.template", "/etc/outside-the-repo").unwrap();

    let path = directory.to_str().unwrap();
    let rules = git_engine::commit_message_rules(path, ENVIRONMENT).unwrap();

    assert!(rules.is_empty());
}
