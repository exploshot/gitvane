use std::collections::BTreeSet;
use std::fs;

use git2::{IndexAddOption, Repository, Signature};
use review_analysis::analyze_pull_request_with_rules_and_phase_durations_and_progress;
use shared_errors::ReviewOrderRuleSource;
use shared_types::{
    ReviewAnalysisInventory, ReviewAnalysisScope, ReviewFileLineCoverage,
    ReviewInventoryCompleteness, ReviewInventoryFile, ReviewOrderRuleTable, provider::ProviderKind,
};

const FILE_COUNT: usize = 3_145;
const FILES_PER_STACK: usize = 10;
const MIN_FILES: usize = 3_000;
const MIN_STACKS: usize = 300;

fn commit(repository: &Repository, message: &str) -> String {
    let mut index = repository.index().expect("open fixture index");
    index.add_all(["*"].iter(), IndexAddOption::DEFAULT, None).expect("stage fixture files");
    index.write().expect("write fixture index");
    let tree_id = index.write_tree().expect("write fixture tree");
    let tree = repository.find_tree(tree_id).expect("find fixture tree");
    let signature = Signature::now("Fixture", "fixture@example.com").expect("fixture signature");
    let parent = repository
        .head()
        .ok()
        .and_then(|head| head.target())
        .map(|id| repository.find_commit(id).expect("find fixture parent"));
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            message,
            &tree,
            &parent.iter().collect::<Vec<_>>(),
        )
        .expect("commit fixture")
        .to_string()
}

#[test]
fn analyzes_all_files_across_more_than_three_hundred_stacks_with_one_cohesion_scan() {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    let base_oid = commit(&repository, "base");
    let mut files = Vec::with_capacity(FILE_COUNT);
    for index in 0..FILE_COUNT {
        let path = format!("docs/group-{:04}/file-{index:04}.txt", index / FILES_PER_STACK);
        let target = directory.path().join(&path);
        fs::create_dir_all(target.parent().expect("fixture path has parent"))
            .expect("create fixture directory");
        fs::write(&target, format!("value {index}\n")).expect("write fixture file");
        files.push(ReviewInventoryFile {
            id: format!("file-{index:04}"),
            path,
            previous_path: None,
            line_coverage: ReviewFileLineCoverage::Complete,
        });
    }
    let head_oid = commit(&repository, "head");
    let inventory = ReviewAnalysisInventory {
        scope: ReviewAnalysisScope {
            provider_kind: ProviderKind::GitHub,
            provider_account_id: "account-1".to_string(),
            provider_repository_id: "repository-1".to_string(),
            pull_request_id: "pull-request-1".to_string(),
            base_oid,
            head_oid,
        },
        completeness: ReviewInventoryCompleteness::Complete,
        files,
    };
    let rules = ReviewOrderRuleTable {
        maximum_stack_files: u32::try_from(FILES_PER_STACK).expect("fixture stack size fits"),
        ..Default::default()
    };
    let repo_path = directory.path().to_str().expect("fixture path is UTF-8");
    let mut file_steps = 0;
    let mut stack_steps = 0;
    let (analysis, durations) = analyze_pull_request_with_rules_and_phase_durations_and_progress(
        repo_path,
        &inventory,
        &rules,
        &ReviewOrderRuleSource::Global,
        &mut |files_done, files_total, stacks_done, stacks_total| {
            assert_eq!(files_total, FILE_COUNT);
            if let Some(stacks_done) = stacks_done {
                assert_eq!(files_done, FILE_COUNT);
                assert_eq!(stacks_done, stack_steps + 1);
                assert!(stacks_total.is_some_and(|total| total > MIN_STACKS));
                stack_steps += 1;
            } else {
                assert_eq!(files_done, file_steps + 1);
                file_steps += 1;
            }
            Ok(())
        },
    )
    .expect("analyze large inventory");

    assert!(inventory.files.len() > MIN_FILES);
    assert!(analysis.files.len() > MIN_FILES);
    assert!(analysis.stacks.len() > MIN_STACKS);
    assert_eq!(analysis.files.len(), inventory.files.len());
    assert_eq!(file_steps, analysis.files.len());
    assert_eq!(stack_steps, analysis.stacks.len());
    assert_eq!(analysis.stacks.len(), FILE_COUNT.div_ceil(FILES_PER_STACK));
    let assigned =
        analysis.stacks.iter().flat_map(|stack| stack.file_ids.iter()).collect::<Vec<_>>();
    let unique = assigned.iter().copied().collect::<BTreeSet<_>>();
    assert!(assigned.len() > MIN_FILES);
    assert_eq!(unique.len(), analysis.files.len());
    assert!(analysis.relations.len() > MIN_STACKS);
    assert_eq!(durations.stack_cohesion_relation_visits, analysis.relations.len());
}
