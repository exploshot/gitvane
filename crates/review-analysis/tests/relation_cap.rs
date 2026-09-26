#![allow(dead_code)]

#[path = "../src/graph.rs"]
mod graph;
#[path = "../src/tokens.rs"]
mod tokens;

use std::collections::BTreeSet;

use graph::{FileFacts, SectionFacts};
use shared_types::{ReviewChangeKind, ReviewOrderRuleTable, MAX_REVIEW_RELATIONS};
use tokens::HunkTokens;

const SHARED_SYMBOL: &str = "shared_value";
const SECTION_FANOUT: usize = 226;
const REPEATED_SECTION_FANOUT: usize = 100;
const REPEATED_SYMBOL_COUNT: usize = 10;
const EXPECTED_FILE_COUNT: usize = 2;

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
            }
        })
        .collect()
}

#[test]
fn permitted_symbol_fanout_is_bounded_and_reports_truncation() {
    const { assert!(SECTION_FANOUT * SECTION_FANOUT > MAX_REVIEW_RELATIONS) };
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
    assert!(graph.relations.len() <= MAX_REVIEW_RELATIONS);
    assert!(graph.relations_truncated);
}

#[test]
fn repeated_symbols_bound_candidates_even_when_relations_repeat() {
    const {
        assert!(
            REPEATED_SYMBOL_COUNT * REPEATED_SECTION_FANOUT * REPEATED_SECTION_FANOUT
                > MAX_REVIEW_RELATIONS
        )
    };
    const { assert!(REPEATED_SECTION_FANOUT * REPEATED_SECTION_FANOUT < MAX_REVIEW_RELATIONS) };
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
    assert!(graph.relations.len() < MAX_REVIEW_RELATIONS);
    assert!(graph.relations_truncated);
}
