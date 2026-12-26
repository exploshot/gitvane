use gitvane_core::issue_references::ReferenceBinding;
use gitvane_core::provider_commands::ReferenceUrls;
use gitvane_gpui::model::{issue_ranges, link_references};
use shared_types::provider::ProviderKind;

const PROVIDER_PATH: &str = "acme/widgets";

fn prefixes() -> Vec<String> {
    vec!["PROJ".to_owned(), "ABC_9".to_owned()]
}

fn keys<'a>(text: &'a str, binding: ReferenceBinding<'a>) -> Vec<&'a str> {
    issue_ranges(text, binding).filter_map(|range| text.get(range)).collect()
}

fn tracker_only(prefixes: &[String]) -> ReferenceBinding<'_> {
    ReferenceBinding { prefixes, provider_path: None }
}

#[test]
fn finds_bound_prefix_keys_at_word_boundaries() {
    let text = "fix(PROJ-12): close ABC_9-3, see x/PROJ-7, PROJ-12-fix lk-PROJ-12 proj-4";
    let bound = prefixes();
    assert_eq!(
        keys(text, tracker_only(&bound)),
        vec!["PROJ-12", "ABC_9-3", "PROJ-7", "PROJ-12", "PROJ-12", "proj-4"]
    );
}

#[test]
fn rejects_unbound_prefixes_malformed_keys_and_unresolved_provider_refs() {
    let text = "UTF-8 SHA-256 ISO-8601 X-1 PROJ- -12 PROJ-12345678901 PROJ--1 PROJ 12 #5 !6 a/b#7";
    let bound = prefixes();
    assert!(keys(text, tracker_only(&bound)).is_empty());
    assert!(keys("PROJ-12", ReferenceBinding::default()).is_empty());
}

#[test]
fn provider_refs_bind_only_to_the_linked_repository() {
    let text = "fix #5 and !6 and acme/widgets#7 and ACME/Widgets!8 but not other/repo#9";
    let binding = ReferenceBinding { prefixes: &[], provider_path: Some(PROVIDER_PATH) };
    let found = keys(text, binding);
    assert_eq!(found, vec!["#5", "!6", "acme/widgets#7", "ACME/Widgets!8"]);
    assert!(found.len() >= 4);
}

#[test]
fn pull_request_number_in_a_description_becomes_a_link() {
    let urls = ReferenceUrls::new(ProviderKind::GitHub, "https://github.com/owner/repository");

    let linked = link_references("Follows up on #5209 today", Some(&urls));

    assert_eq!(
        linked,
        "Follows up on [#5209](https://github.com/owner/repository/issues/5209) today"
    );
}

#[test]
fn an_escaped_backtick_does_not_start_code() {
    let urls = ReferenceUrls::new(ProviderKind::GitHub, "https://github.com/owner/repository");

    let linked = link_references(r"- tick \` (#5209)", Some(&urls));

    assert_eq!(linked, r"- tick \` ([#5209](https://github.com/owner/repository/issues/5209))");
}
