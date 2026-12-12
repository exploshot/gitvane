use gitvane_core::provider_commands::ReferenceUrls;
use gitvane_gpui::model::link_references;
use shared_types::provider::ProviderKind;

const GITHUB_WEB: &str = "https://github.com/owner/repository";

fn github() -> ReferenceUrls {
    ReferenceUrls::new(ProviderKind::GitHub, GITHUB_WEB)
}

#[test]
fn ngg_3927_pull_request_number_in_a_description_becomes_a_link() {
    let linked = link_references("Follows up on #5209 today", Some(&github()));

    assert_eq!(
        linked,
        "Follows up on [#5209](https://github.com/owner/repository/issues/5209) today"
    );
}

#[test]
fn ngg_3927_numbers_inside_code_are_left_alone() {
    let text = "run `git show #5209` first\n\n```\n#5209\n```\n";

    let linked = link_references(text, Some(&github()));

    assert_eq!(linked, text);
}
