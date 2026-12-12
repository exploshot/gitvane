use gitvane_core::provider_commands::ReferenceUrls;
use gitvane_gpui::model::link_references;
use shared_types::provider::ProviderKind;

const GITLAB_WEB: &str = "https://git.example.test/group/subgroup/repository";
const GITHUB_WEB: &str = "https://github.com/owner/repository";

fn gitlab() -> ReferenceUrls {
    ReferenceUrls::new(ProviderKind::GitLab, GITLAB_WEB)
}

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
fn ngg_3927_self_hosted_gitlab_issue_and_merge_request_numbers_link_to_their_pages() {
    let linked = link_references("fixes #12 and !34", Some(&gitlab()));

    assert_eq!(
        linked,
        "fixes [#12](https://git.example.test/group/subgroup/repository/-/issues/12) and \
         [!34](https://git.example.test/group/subgroup/repository/-/merge_requests/34)"
    );
}

#[test]
fn ngg_3927_numbers_inside_code_are_left_alone() {
    let text = "run `git show #5209` first\n\n```\n#5209\n```\n";

    let linked = link_references(text, Some(&github()));

    assert_eq!(linked, text);
}

#[test]
fn ngg_3927_text_without_reference_urls_is_unchanged() {
    assert_eq!(link_references("see #5209", None), "see #5209");
}

#[test]
fn ngg_3927_linking_leaves_text_without_numbers_unchanged() {
    let text = "no references here, only a # sign and 5209";

    assert_eq!(link_references(text, Some(&github())), text);
}
