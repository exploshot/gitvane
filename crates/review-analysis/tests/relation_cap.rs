#![allow(dead_code)]

#[path = "../src/graph.rs"]
mod graph;
#[path = "../src/tokens.rs"]
mod tokens;

use graph::FileFacts;
use shared_types::{
    MAX_REVIEW_GLOB_BYTES, MAX_REVIEW_GLOB_WILDCARDS, MAX_REVIEW_PATH_BYTES, ReviewChangeKind,
    ReviewOrderRuleTable,
};

const MIN_DEEP_PATH_FILE_COUNT: usize = 3;
const DEEP_PATH_FILE_COUNT: usize = 6;
const DEEP_PATH_COMPONENT_COUNT: usize = 1_900;
const DERIVATION_GLOB_TEST_WORK_LIMIT: usize = 65_536;
const INITIAL_GLOB: &str = "a";
const DERIVATION_GLOB_MISMATCH: char = 'b';
const DERIVATION_GLOB_PATH_CHARACTER: char = 'a';
const DERIVATION_GLOB_WORK_LIMIT_REASON: &str =
    "review derivation glob matching exceeds the aggregate work limit";

#[test]
fn oversized_test_subject_prefix_index_is_truncated_before_allocation() {
    let directory = "a/".repeat(DEEP_PATH_COMPONENT_COUNT);
    let paths = (0..DEEP_PATH_FILE_COUNT)
        .map(|index| format!("{directory}source_{index}.rs"))
        .collect::<Vec<_>>();
    assert!(paths.len() >= MIN_DEEP_PATH_FILE_COUNT);
    assert_eq!(paths.len(), DEEP_PATH_FILE_COUNT);
    assert!(paths.iter().all(|path| path.len() <= shared_types::MAX_REVIEW_PATH_BYTES));
    let files = paths
        .into_iter()
        .enumerate()
        .map(|(index, path)| FileFacts {
            id: format!("deep-path-{index}"),
            path,
            change_kind: ReviewChangeKind::Runtime,
            sections: Vec::new(),
        })
        .collect::<Vec<_>>();

    let graph = graph::build(&files.iter().collect::<Vec<_>>(), &ReviewOrderRuleTable::default())
        .expect("build graph with bounded test subject index");

    assert!(graph.relations_truncated);
}

#[test]
fn derivation_glob_matching_rejects_excessive_aggregate_work() {
    let wildcard_count = MAX_REVIEW_GLOB_WILDCARDS;
    let source_glob = format!(
        "{}{}{}",
        "*".repeat(wildcard_count),
        DERIVATION_GLOB_PATH_CHARACTER
            .to_string()
            .repeat(MAX_REVIEW_GLOB_BYTES - wildcard_count - 1),
        DERIVATION_GLOB_MISMATCH
    );
    assert_eq!(source_glob.len(), MAX_REVIEW_GLOB_BYTES);
    let path = DERIVATION_GLOB_PATH_CHARACTER.to_string().repeat(MAX_REVIEW_PATH_BYTES);
    let mut remaining_work = DERIVATION_GLOB_TEST_WORK_LIMIT;
    let matched = graph::glob_matches(INITIAL_GLOB, INITIAL_GLOB, &mut remaining_work)
        .expect("the small initial match is within the budget");
    assert!(matched);

    let result = graph::glob_matches(&source_glob, &path, &mut remaining_work);

    assert!(matches!(
        result,
        Err(shared_errors::Error::Validation { reason })
            if reason == DERIVATION_GLOB_WORK_LIMIT_REASON
    ));
}
