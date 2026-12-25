use crate::common;

use common::{commit_all, scratch_repo_path, write_file};
use git_engine::GitEnvironmentPolicy;
use git2::Repository;
use shared_types::MaterialOmission;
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
fn an_unusable_rule_is_named_with_its_reason_and_an_untracked_one_is_ignored() {
    let directory = scratch_repo_path("commit-message-rules-unusable");
    std::fs::create_dir_all(&directory).unwrap();
    let repo = Repository::init(&directory).unwrap();
    write_file(&directory, "tracked.txt", "content\n");
    stage(&repo, "tracked.txt");
    commit_all(&repo, "seed", None);
    write_file(&directory, ".gitmessage", UNTRACKED_GITMESSAGE_BODY);
    let path = directory.to_str().unwrap();
    let reasons = || -> Vec<(String, Option<MaterialOmission>)> {
        let rules = git_engine::commit_message_rules(path, ENVIRONMENT).unwrap();
        rules.into_iter().map(|rule| (rule.source, rule.omission)).collect()
    };
    let template = |omission| ("commit.template".to_owned(), Some(omission));

    let mut config = repo.config().unwrap();
    config.set_str("commit.template", "/etc/outside-the-repo").unwrap();
    assert_eq!(reasons(), [template(MaterialOmission::OutsideRepository)]);
    config.set_str("commit.template", "absent.txt").unwrap();
    assert_eq!(reasons(), [template(MaterialOmission::Missing)]);

    write_file(&directory, ".gitmessage", &"x".repeat(8 * 1024 + 1));
    stage(&repo, ".gitmessage");
    assert_eq!(
        reasons(),
        [
            template(MaterialOmission::Missing),
            (".gitmessage".to_owned(), Some(MaterialOmission::TooLarge)),
        ]
    );

    std::fs::write(directory.join("latin1.txt"), [0xe4]).unwrap();
    config.set_str("commit.template", "latin1.txt").unwrap();
    let (_, omission) = reasons().remove(0);
    let Some(MaterialOmission::Unreadable { detail }) = omission else {
        panic!("expected Unreadable, got {omission:?}");
    };
    assert!(detail.contains("UTF-8"), "{detail}");
}
