#![allow(dead_code)]

#[path = "../src/graph.rs"]
mod graph;
#[path = "../src/tokens.rs"]
mod tokens;

use std::collections::BTreeSet;

use graph::{FileFacts, SectionFacts};
use shared_types::{
    MAX_REVIEW_GLOB_BYTES, MAX_REVIEW_GLOB_WILDCARDS, MAX_REVIEW_PATH_BYTES, ReviewChangeKind,
    ReviewOrderRuleTable,
};
use tokens::HunkTokens;

const SHARED_SYMBOL: &str = "shared_value";
const SECTION_FANOUT: usize = 226;
const REPEATED_SECTION_FANOUT: usize = 100;
const REPEATED_SYMBOL_COUNT: usize = 10;
const EXPECTED_FILE_COUNT: usize = 2;
const LEGACY_RELATION_COUNT_LIMIT: usize = 50_000;
const LINE_INDEX_CONVERSION_ERROR: &str = "review Rust line index does not fit in usize";
const RUST_PATH: &str = "src/lib.rs";
const MIN_DEEP_PATH_FILE_COUNT: usize = 3;
const DEEP_PATH_FILE_COUNT: usize = 6;
const DEEP_PATH_COMPONENT_COUNT: usize = 1_900;
const DERIVATION_GLOB_TEST_WORK_LIMIT: usize = 65_536;
const INITIAL_GLOB: &str = "a";
const DERIVATION_GLOB_MISMATCH: char = 'b';
const DERIVATION_GLOB_PATH_CHARACTER: char = 'a';
const DERIVATION_GLOB_WORK_LIMIT_REASON: &str =
    "review derivation glob matching exceeds the aggregate work limit";

#[cfg(target_pointer_width = "16")]
#[test]
fn rust_line_index_conversion_error_is_preserved() {
    let hunk = shared_types::DiffHunk {
        selection: None,
        header: String::new(),
        old_start: 0,
        old_lines: 0,
        new_start: u32::MAX,
        new_lines: 1,
        lines: vec![shared_types::DiffLine {
            origin: shared_types::DiffLineOrigin::Addition,
            old_lineno: None,
            new_lineno: Some(u32::MAX),
            content: "use crate::module::Item;".to_string(),
            raw_content: Vec::new(),
        }],
    };
    let scopes =
        tokens::rust_module_scopes("use crate::module::Item;\n").expect("scope scan succeeds");
    let result = tokens::tokenize_hunk(RUST_PATH, &hunk, &scopes, None);

    assert!(matches!(
        result,
        Err(shared_errors::Error::Validation { reason })
            if reason == LINE_INDEX_CONVERSION_ERROR
    ));
}

fn sections(definitions: bool) -> Vec<SectionFacts> {
    (0..SECTION_FANOUT)
        .map(|index| {
            let symbol = BTreeSet::from([SHARED_SYMBOL.to_string()]);
            let tokens = if definitions {
                HunkTokens { definitions: symbol, ..HunkTokens::default() }
            } else {
                HunkTokens { references: symbol, ..HunkTokens::default() }
            };
            SectionFacts {
                id: format!("section-{index:04}"),
                change_kind: ReviewChangeKind::Runtime,
                tokens,
                content_anchor: format!("anchor-{index:04}"),
            }
        })
        .collect()
}

fn repeated_symbol_sections(definitions: bool) -> Vec<SectionFacts> {
    let symbols = (0..REPEATED_SYMBOL_COUNT)
        .map(|index| format!("shared_value_{index:04}"))
        .collect::<BTreeSet<_>>();
    (0..REPEATED_SECTION_FANOUT)
        .map(|index| {
            let tokens = if definitions {
                HunkTokens { definitions: symbols.clone(), ..HunkTokens::default() }
            } else {
                HunkTokens { references: symbols.clone(), ..HunkTokens::default() }
            };
            SectionFacts {
                id: format!("section-{index:04}"),
                change_kind: ReviewChangeKind::Runtime,
                tokens,
                content_anchor: format!("anchor-{index:04}"),
            }
        })
        .collect()
}

#[test]
fn permitted_symbol_fanout_exceeds_legacy_count_without_truncation() {
    const { assert!(SECTION_FANOUT * SECTION_FANOUT > LEGACY_RELATION_COUNT_LIMIT) };
    let files = vec![
        FileFacts {
            id: "definitions".to_string(),
            path: "src/definitions.rs".to_string(),
            change_kind: ReviewChangeKind::Runtime,
            sections: sections(true),
        },
        FileFacts {
            id: "references".to_string(),
            path: "src/references.rs".to_string(),
            change_kind: ReviewChangeKind::Runtime,
            sections: sections(false),
        },
    ];
    assert_eq!(files.len(), EXPECTED_FILE_COUNT);
    let table = ReviewOrderRuleTable {
        maximum_symbol_fanout: u32::try_from(SECTION_FANOUT).expect("fanout fits"),
        ..ReviewOrderRuleTable::default()
    };
    let graph = graph::build(&files, &table).expect("build bounded relation graph");
    assert!(!graph.relations.is_empty());
    assert!(graph.relations.len() > LEGACY_RELATION_COUNT_LIMIT);
    assert!(!graph.relations_truncated);
}

#[test]
fn repeated_symbols_preserve_distinct_relations_without_candidate_count_cap() {
    const {
        assert!(
            REPEATED_SYMBOL_COUNT * REPEATED_SECTION_FANOUT * REPEATED_SECTION_FANOUT
                > LEGACY_RELATION_COUNT_LIMIT
        )
    };
    const { assert!(REPEATED_SECTION_FANOUT * REPEATED_SECTION_FANOUT < LEGACY_RELATION_COUNT_LIMIT) };
    let files = vec![
        FileFacts {
            id: "definitions".to_string(),
            path: "src/definitions.rs".to_string(),
            change_kind: ReviewChangeKind::Runtime,
            sections: repeated_symbol_sections(true),
        },
        FileFacts {
            id: "references".to_string(),
            path: "src/references.rs".to_string(),
            change_kind: ReviewChangeKind::Runtime,
            sections: repeated_symbol_sections(false),
        },
    ];
    assert_eq!(files.len(), EXPECTED_FILE_COUNT);
    let table = ReviewOrderRuleTable {
        maximum_symbol_fanout: u32::try_from(REPEATED_SECTION_FANOUT).expect("fanout fits"),
        ..ReviewOrderRuleTable::default()
    };
    let graph = graph::build(&files, &table).expect("build bounded relation graph");
    assert!(!graph.relations.is_empty());
    assert!(graph.relations.len() < LEGACY_RELATION_COUNT_LIMIT);
    assert!(!graph.relations_truncated);
}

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

    let graph = graph::build(&files, &ReviewOrderRuleTable::default())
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
