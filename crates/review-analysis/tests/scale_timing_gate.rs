use syn::visit::Visit;
use syn::{Attribute, ExprMethodCall, ExprPath, Item};

const SCALE_TEST_SOURCES: [&str; 3] = [
    include_str!("analysis_scale.rs"),
    include_str!("reconciliation_scale.rs"),
    include_str!("../../git-engine/tests/review_diff_scale.rs"),
];

const CORRECTNESS_TEST_NAMES: [&str; 4] = [
    "analyzes_two_thousand_files_without_rereading_a_revision_per_hunk",
    "reconciles_a_single_large_hunk_without_rescanning_accumulated_lines",
    "a_single_provider_page_over_six_hundred_files_degrades_the_unlisted_files",
    "selects_one_file_out_of_two_thousand_without_materializing_the_whole_patch",
];

const MIN_MEASUREMENT_TESTS: usize = 3;

#[derive(Default)]
struct TimingCalls {
    wall_clock: bool,
}

impl<'ast> Visit<'ast> for TimingCalls {
    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        if call.method.to_string() == "elapsed" {
            self.wall_clock = true;
        }
        syn::visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_path(&mut self, path: &'ast ExprPath) {
        if path.path.segments.iter().any(|segment| segment.ident.to_string() == "Instant") {
            self.wall_clock = true;
        }
        if let Some(segment) = path.path.segments.last() {
            let name = segment.ident.to_string();
            if name.starts_with("RELEASE_CEILING_")
                || name == "MAX_RECONCILE_SCALE"
                || name == "MAX_LOOKUP_SCALE"
            {
                self.wall_clock = true;
            }
        }
        syn::visit::visit_expr_path(self, path);
    }
}

fn has_attribute(attributes: &[Attribute], name: &str) -> bool {
    attributes.iter().any(|attribute| attribute.path().is_ident(name))
}

#[test]
fn elapsed_time_assertions_stay_out_of_correctness_tests() {
    let mut correctness_found = Vec::new();
    let mut measurement_count = 0usize;

    for source in SCALE_TEST_SOURCES {
        let file = syn::parse_file(source).expect("parse scale test source");
        for item in file.items {
            let Item::Fn(function) = item else {
                continue;
            };
            if !has_attribute(&function.attrs, "test") {
                continue;
            }

            let name = function.sig.ident.to_string();
            let ignored = has_attribute(&function.attrs, "ignore");
            let mut timing_calls = TimingCalls::default();
            timing_calls.visit_block(&function.block);

            if CORRECTNESS_TEST_NAMES.contains(&name.as_str()) {
                correctness_found.push(name.clone());
                assert!(!ignored, "correctness test {name} must run in the normal gate");
                assert!(!timing_calls.wall_clock, "correctness test {name} uses a timing budget");
            }
            if timing_calls.wall_clock {
                measurement_count += 1;
                assert!(ignored, "timing test {name} must be opt-in");
            }
        }
    }

    assert_eq!(correctness_found.len(), CORRECTNESS_TEST_NAMES.len());
    for name in CORRECTNESS_TEST_NAMES {
        assert!(correctness_found.iter().any(|found| found.as_str() == name));
    }
    assert!(measurement_count >= MIN_MEASUREMENT_TESTS);
}

#[test]
fn scale_guard_parser_is_recorded_in_the_lockfile() {
    let lockfile = include_str!("../../../Cargo.lock");
    let packages = lockfile.split("\n[[package]]\n").collect::<Vec<_>>();
    let review_analysis = packages
        .iter()
        .filter(|package| package.starts_with("name = \"review-analysis\"\n"))
        .collect::<Vec<_>>();
    assert_eq!(review_analysis.len(), 1);
    assert!(
        review_analysis[0].lines().any(|line| line == " \"syn 2.0.119\","),
        "review-analysis must lock its syn dev dependency"
    );
}
