use gitvane_core::issue_references::{IssueReferenceKind, parse_issue_references};

struct Case {
    text: &'static str,
    expected: &'static [(IssueReferenceKind, &'static str, Option<&'static str>, &'static str)],
}

const TRACKER: IssueReferenceKind = IssueReferenceKind::Tracker;
const PROVIDER: IssueReferenceKind = IssueReferenceKind::Provider;
const MERGE_REQUEST: IssueReferenceKind = IssueReferenceKind::MergeRequest;

const CASES: &[Case] = &[
    Case { text: "fix NGG-12 now", expected: &[(TRACKER, "NGG-12", None, "NGG-12")] },
    Case { text: "fix ngg-12 now", expected: &[(TRACKER, "NGG-12", None, "ngg-12")] },
    Case { text: "close #34.", expected: &[(PROVIDER, "#34", None, "#34")] },
    Case {
        text: "see acme/widgets#56",
        expected: &[(PROVIDER, "#56", Some("acme/widgets"), "acme/widgets#56")],
    },
    Case { text: "merge !78", expected: &[(MERGE_REQUEST, "!78", None, "!78")] },
    Case {
        text: "group/sub/repo!9",
        expected: &[(MERGE_REQUEST, "!9", Some("group/sub/repo"), "group/sub/repo!9")],
    },
    Case {
        text: "NGG-1 and #2 and a/b#3",
        expected: &[
            (TRACKER, "NGG-1", None, "NGG-1"),
            (PROVIDER, "#2", None, "#2"),
            (PROVIDER, "#3", Some("a/b"), "a/b#3"),
        ],
    },
    Case { text: "no references here", expected: &[] },
    Case { text: "issue-12-fix word#5 NGG-12abc 12345678901 #12345678901", expected: &[] },
];

#[test]
fn parses_every_reference_form() {
    assert!(CASES.len() >= 9, "case table shrank to {}", CASES.len());
    let populated = CASES.iter().filter(|case| !case.expected.is_empty()).count();
    assert!(populated >= 7, "only {populated} cases expect references");
    for case in CASES {
        let parsed = parse_issue_references(case.text);
        let actual: Vec<_> = parsed
            .iter()
            .map(|reference| {
                (
                    reference.kind,
                    reference.issue_id.as_str(),
                    reference.repository.as_deref(),
                    case.text.get(reference.range.clone()).unwrap_or_default(),
                )
            })
            .collect();
        assert_eq!(actual, case.expected, "{}", case.text);
    }
}

#[test]
fn bounds_the_scanned_prefix() {
    let long = format!("{} NGG-1", "x".repeat(20_000));
    assert!(parse_issue_references(&long).is_empty());
}

#[test]
fn maps_provider_references_to_numbers_and_merge_requests() {
    let parsed = parse_issue_references("NGG-1 #34 acme/widgets#56 !78 group/sub/repo!9");
    assert_eq!(parsed.len(), 5);
    let numbers: Vec<_> = parsed
        .iter()
        .map(|reference| (reference.provider_number(), reference.is_merge_request()))
        .collect();
    assert_eq!(
        numbers,
        vec![
            (None, false),
            (Some(34), false),
            (Some(56), false),
            (Some(78), true),
            (Some(9), true)
        ]
    );
}
