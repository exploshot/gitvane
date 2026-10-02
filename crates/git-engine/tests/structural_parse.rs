use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use git_engine::structural_parse::{
    BlobSide, MAX_STRUCTURAL_BLOB_BYTES, MAX_STRUCTURAL_DEPTH, MAX_STRUCTURAL_NODES,
    StructuralDeclineReason, StructuralLanguage, StructuralParseOutcome, parse_structural_triplet,
    parse_structural_triplet_with_cancel,
};
use serde::Deserialize;

const CORPUS_PATH: &str = "tests/fixtures/stack_restack_source";
const EXPECTED_CORPUS_CASES: usize = 12;
const MIN_CORPUS_POPULATION: usize = 1;
const WALK_CANCELLATION_ELEMENTS: usize = 4_000;
const WALK_CANCELLATION_CHECKS: usize = 2_000;

#[derive(Deserialize)]
struct Case {
    source_file: String,
}

fn parsed(path: &str, source: &[u8]) -> StructuralParseOutcome {
    parse_structural_triplet(path, source, source, source).expect("parser operation")
}

#[test]
fn checked_in_corpus_parses_supported_languages_and_declines_opaque_vue() {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join(CORPUS_PATH);
    let entries = fs::read_dir(corpus).expect("corpus directory");
    let cases: Vec<_> = entries
        .map(|entry| entry.expect("corpus entry").path())
        .filter(|path| path.join("case.json").is_file())
        .collect();
    assert!(cases.len() >= MIN_CORPUS_POPULATION);
    assert_eq!(cases.len(), EXPECTED_CORPUS_CASES);
    let mut rust = 0;
    let mut typescript = 0;
    let mut json = 0;
    let mut vue_declined = 0;
    for directory in cases {
        let descriptor: Case = serde_json::from_slice(
            &fs::read(directory.join("case.json")).expect("case descriptor"),
        )
        .expect("valid case descriptor");
        let extension = Path::new(&descriptor.source_file)
            .extension()
            .and_then(|extension| extension.to_str())
            .expect("source extension");
        let base = fs::read(directory.join(format!("base.{extension}"))).expect("base fixture");
        let ours = fs::read(directory.join(format!("ours.{extension}"))).expect("ours fixture");
        let theirs =
            fs::read(directory.join(format!("theirs.{extension}"))).expect("theirs fixture");
        let outcome = parse_structural_triplet(&descriptor.source_file, &base, &ours, &theirs)
            .expect("parser operation");
        match (extension, outcome) {
            ("rs", StructuralParseOutcome::Parsed(triplet)) => {
                assert_eq!(triplet.language, StructuralLanguage::Rust);
                assert_eq!(triplet.base.source, base);
                assert_eq!(triplet.ours.source, ours);
                assert_eq!(triplet.theirs.source, theirs);
                rust += 1;
            }
            ("ts", StructuralParseOutcome::Parsed(triplet)) => {
                assert_eq!(triplet.language, StructuralLanguage::TypeScript);
                typescript += 1;
            }
            ("json", StructuralParseOutcome::Parsed(triplet)) => {
                assert_eq!(triplet.language, StructuralLanguage::Json);
                json += 1;
            }
            ("vue", StructuralParseOutcome::Declined(decline)) => {
                assert_eq!(decline.reason, StructuralDeclineReason::VueBoundary);
                vue_declined += 1;
            }
            _ => panic!("unexpected parser result for {}", directory.display()),
        }
    }
    assert_eq!((rust, typescript, json, vue_declined), (5, 3, 2, 2));
}

#[test]
fn supported_tsx_and_vue_script_preserve_source_spans() {
    let tsx = b"export const title = <h1>Welcome</h1>;\n";
    let StructuralParseOutcome::Parsed(tsx_triplet) = parsed("view.tsx", tsx) else {
        panic!("valid TSX declined");
    };
    assert_eq!(tsx_triplet.language, StructuralLanguage::Tsx);
    assert_eq!(tsx_triplet.base.parse_span, 0..tsx.len());
    assert_eq!(tsx_triplet.base.nodes[0].span, 0..tsx.len());

    let base = b"<template><p>Welcome</p></template>\n<script setup lang=\"ts\">\nconst count = 1;\n</script>\n";
    let ours = b"<template><p>Welcome</p></template>\n<script setup lang=\"ts\">\nconst count = 2;\n</script>\n";
    let StructuralParseOutcome::Parsed(vue_triplet) =
        parse_structural_triplet("view.vue", base, ours, base).expect("parser operation")
    else {
        panic!("valid Vue script declined");
    };
    assert_eq!(vue_triplet.language, StructuralLanguage::VueScript);
    let span = vue_triplet.ours.parse_span.clone();
    assert_eq!(&vue_triplet.ours.source[span.clone()], b"\nconst count = 2;\n");
    let root_span = vue_triplet.ours.nodes[0].span.clone();
    assert_eq!(root_span, span.start + b"\n".len()..span.end);
    assert_eq!(&vue_triplet.ours.source[root_span], b"const count = 2;\n");
}

#[test]
fn malformed_binary_duplicate_and_opaque_inputs_decline() {
    let cases: [(&str, &[u8], StructuralDeclineReason); 10] = [
        ("module.rs", b"fn broken( {", StructuralDeclineReason::MalformedSyntax),
        ("module.json", b"{broken}", StructuralDeclineReason::MalformedSyntax),
        ("module.json", br#"{"a":1,"\u0061":2}"#, StructuralDeclineReason::DuplicateJsonKey),
        ("module.rs", b"fn x() {}\0", StructuralDeclineReason::Binary),
        ("module.rs", b"\xff", StructuralDeclineReason::InvalidUtf8),
        ("module.vue", b"<template><p>Hi</p></template>", StructuralDeclineReason::VueBoundary),
        ("module.txt", b"hello", StructuralDeclineReason::UnsupportedPath),
        ("module.vue", b"<script lang=\"coffee\">x</script>", StructuralDeclineReason::VueBoundary),
        ("module.vue", b"<script>const x = 1;", StructuralDeclineReason::VueBoundary),
        (
            "module.vue",
            b"<script>const x = 1;</script><script>const y = 2;</script>",
            StructuralDeclineReason::VueBoundary,
        ),
    ];
    assert!(!cases.is_empty());
    for (path, source, expected) in cases {
        let StructuralParseOutcome::Declined(decline) = parsed(path, source) else {
            panic!("invalid input accepted: {path}");
        };
        assert_eq!(decline.reason, expected, "{path}");
    }
    let base = b"<template>A</template><script>const x = 1;</script>";
    let ours = b"<template>B</template><script>const x = 1;</script>";
    let StructuralParseOutcome::Declined(decline) =
        parse_structural_triplet("module.vue", base, ours, base).expect("parser operation")
    else {
        panic!("opaque Vue edit accepted");
    };
    assert_eq!(decline.reason, StructuralDeclineReason::OpaqueVueChange);

    let valid = b"fn valid() {}";
    let invalid = b"fn invalid( {";
    let StructuralParseOutcome::Declined(decline) =
        parse_structural_triplet("module.rs", valid, invalid, valid).expect("parser operation")
    else {
        panic!("malformed ours side accepted");
    };
    assert_eq!(decline.side, Some(BlobSide::Ours));
    assert_eq!(decline.reason, StructuralDeclineReason::MalformedSyntax);
}

#[test]
fn deterministic_input_and_node_budgets_decline() {
    let oversize = vec![b' '; MAX_STRUCTURAL_BLOB_BYTES + 1];
    let StructuralParseOutcome::Declined(decline) = parsed("module.rs", &oversize) else {
        panic!("oversize blob accepted");
    };
    assert_eq!(decline.side, Some(BlobSide::Base));
    assert_eq!(decline.reason, StructuralDeclineReason::Oversize);

    let source = format!("[{}]", vec!["0"; MAX_STRUCTURAL_NODES].join(","));
    assert!(source.len() <= MAX_STRUCTURAL_BLOB_BYTES);
    let StructuralParseOutcome::Declined(decline) = parsed("module.json", source.as_bytes()) else {
        panic!("over-budget tree accepted");
    };
    assert_eq!(decline.reason, StructuralDeclineReason::NodeBudget);

    let element_count = (MAX_STRUCTURAL_BLOB_BYTES - "[]0".len()) / "0,".len();
    let flat = format!("[{}0]", "0,".repeat(element_count));
    assert!(flat.len() <= MAX_STRUCTURAL_BLOB_BYTES);
    let StructuralParseOutcome::Declined(decline) = parsed("module.json", flat.as_bytes()) else {
        panic!("flat near-limit array accepted");
    };
    assert_eq!(decline.side, Some(BlobSide::Base));
    assert!(matches!(
        decline.reason,
        StructuralDeclineReason::NodeBudget | StructuralDeclineReason::ParseTimeout
    ));

    let nested = format!(
        "{}0{}",
        "[".repeat(MAX_STRUCTURAL_DEPTH + 1),
        "]".repeat(MAX_STRUCTURAL_DEPTH + 1)
    );
    let StructuralParseOutcome::Declined(decline) = parsed("module.json", nested.as_bytes()) else {
        panic!("over-depth tree accepted");
    };
    assert_eq!(decline.reason, StructuralDeclineReason::NodeBudget);
}

#[test]
fn traversal_observes_cancellation_after_parsing() {
    let source = format!("[{}]", vec!["0"; WALK_CANCELLATION_ELEMENTS].join(","));
    let checks = AtomicUsize::new(0);
    let StructuralParseOutcome::Declined(decline) = parse_structural_triplet_with_cancel(
        "module.json",
        source.as_bytes(),
        source.as_bytes(),
        source.as_bytes(),
        &|| checks.fetch_add(1, Ordering::Relaxed) >= WALK_CANCELLATION_CHECKS,
    )
    .expect("parser operation") else {
        panic!("cancelled traversal accepted");
    };
    assert_eq!(decline.side, Some(BlobSide::Base));
    assert_eq!(decline.reason, StructuralDeclineReason::Cancelled);
    assert!(checks.load(Ordering::Relaxed) > WALK_CANCELLATION_CHECKS);
}

#[test]
fn parse_cancellation_declines_the_active_side() {
    let source = format!("[{}]", vec!["0"; 1_000].join(","));
    let checks = AtomicUsize::new(0);
    let StructuralParseOutcome::Declined(decline) = parse_structural_triplet_with_cancel(
        "module.json",
        source.as_bytes(),
        source.as_bytes(),
        source.as_bytes(),
        &|| checks.fetch_add(1, Ordering::Relaxed) > 0,
    )
    .expect("parser operation") else {
        panic!("cancelled parse accepted");
    };
    assert_eq!(decline.side, Some(BlobSide::Base));
    assert_eq!(decline.reason, StructuralDeclineReason::Cancelled);
    assert!(checks.load(Ordering::Relaxed) >= 2);
}

#[test]
fn vue_template_comment_does_not_end_the_template() {
    let malformed = b"<template><!-- </template><script>const x = 1;</script>";
    let StructuralParseOutcome::Declined(decline) = parsed("module.vue", malformed) else {
        panic!("unterminated Vue template comment accepted");
    };
    assert_eq!(decline.reason, StructuralDeclineReason::VueBoundary);

    let valid = b"<template><!-- </template> --><p>Hi</p></template><script>const x = 1;</script>";
    let StructuralParseOutcome::Parsed(triplet) = parsed("module.vue", valid) else {
        panic!("Vue template comment obscured the actual close tag");
    };
    assert_eq!(&triplet.base.source[triplet.base.parse_span], b"const x = 1;");
}

#[test]
fn vue_template_with_two_nested_template_levels_parses() {
    let source = br#"<template><div><template v-if="a > b"><template v-for="x in xs"><span>{{ x }}</span></template></template><template data="a > b" /><template-card /></div></template><script>const x = 1;</script>"#;
    let StructuralParseOutcome::Parsed(triplet) = parsed("module.vue", source) else {
        panic!("nested Vue templates declined");
    };
    assert_eq!(&triplet.base.source[triplet.base.parse_span], b"const x = 1;");
}

#[test]
fn vue_nested_template_comment_does_not_close_the_template() {
    let source = b"<template><template v-if=\"ok\"><!-- </template> --><span>ok</span></template></template><script>const x = 1;</script>";
    let StructuralParseOutcome::Parsed(triplet) = parsed("module.vue", source) else {
        panic!("nested Vue template comment obscured the actual close tag");
    };
    assert_eq!(&triplet.base.source[triplet.base.parse_span], b"const x = 1;");
}

#[test]
fn vue_nested_template_interpolation_with_open_tag_parses() {
    let source = b"<template><template>{{ '<template>' }}</template></template><script>const x = 1;</script>";
    let StructuralParseOutcome::Parsed(triplet) = parsed("module.vue", source) else {
        panic!("Vue interpolation with template open text declined");
    };
    assert_eq!(&triplet.base.source[triplet.base.parse_span], b"const x = 1;");
}

#[test]
fn vue_nested_template_interpolation_with_close_tag_parses() {
    let source = b"<template><template>{{ '</template>' }}</template></template><script>const x = 1;</script>";
    let StructuralParseOutcome::Parsed(triplet) = parsed("module.vue", source) else {
        panic!("Vue interpolation with template close text declined");
    };
    assert_eq!(&triplet.base.source[triplet.base.parse_span], b"const x = 1;");
}

#[test]
fn vue_unterminated_interpolation_declines() {
    let source =
        b"<template><template>{{ value </template></template><script>const x = 1;</script>";
    let StructuralParseOutcome::Declined(decline) = parsed("module.vue", source) else {
        panic!("unterminated Vue interpolation accepted");
    };
    assert_eq!(decline.reason, StructuralDeclineReason::VueBoundary);
}

#[test]
fn vue_quoted_tag_attributes_do_not_shift_template_depth() {
    let source = b"<template><template data-open=\"<template>\"><div data-close=\"</template>\">ok</div></template></template><script>const x = 1;</script>";
    let StructuralParseOutcome::Parsed(triplet) = parsed("module.vue", source) else {
        panic!("Vue quoted tag attributes obscured the actual close tags");
    };
    assert_eq!(&triplet.base.source[triplet.base.parse_span], b"const x = 1;");
}

#[test]
fn vue_quoted_open_tag_attribute_does_not_add_nested_template() {
    let source = b"<template><template><div data-open='<template>'>ok</div></template></template><script>const x = 1;</script>";
    let StructuralParseOutcome::Parsed(triplet) = parsed("module.vue", source) else {
        panic!("Vue quoted open tag added a nested template");
    };
    assert_eq!(&triplet.base.source[triplet.base.parse_span], b"const x = 1;");
}

#[test]
fn vue_unbalanced_nested_template_declines() {
    let source =
        b"<template><template v-if=\"ok\"><span>ok</span></template><script>const x = 1;</script>";
    let StructuralParseOutcome::Declined(decline) = parsed("module.vue", source) else {
        panic!("unbalanced nested Vue template accepted");
    };
    assert_eq!(decline.reason, StructuralDeclineReason::VueBoundary);
}

#[test]
fn vue_raw_text_comment_marker_does_not_hide_closing_tags() {
    let source =
        b"<style>p::before { content: \"<!--\"; }</style><script>const marker = \"<!--\";</script>";
    let StructuralParseOutcome::Parsed(triplet) = parsed("module.vue", source) else {
        panic!("valid Vue raw text declined");
    };
    assert_eq!(triplet.language, StructuralLanguage::VueScript);
    assert_eq!(&triplet.base.source[triplet.base.parse_span], b"const marker = \"<!--\";");
}
