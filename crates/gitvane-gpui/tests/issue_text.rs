use gitvane_core::issue_references::ReferenceBinding;
use gitvane_core::provider_commands::ReferenceUrls;
use gitvane_gpui::model::{
    CommitCard, comment_issue_ranges, issue_ranges, link_references, text_emphases,
};
use gitvane_gpui::theme;
use shared_types::provider::ProviderKind;

const PROVIDER_PATH: &str = "acme/widgets";
const KEY: &str = "NGG-12";

fn prefixes() -> Vec<String> {
    vec!["NGG".to_owned(), "ABC_9".to_owned()]
}

fn keys<'a>(text: &'a str, binding: ReferenceBinding<'a>) -> Vec<&'a str> {
    issue_ranges(text, binding).filter_map(|range| text.get(range)).collect()
}

fn tracker_only(prefixes: &[String]) -> ReferenceBinding<'_> {
    ReferenceBinding { prefixes, provider_path: None }
}

#[test]
fn finds_bound_prefix_keys_at_word_boundaries() {
    let text = "fix(NGG-12): close ABC_9-3, see x/NGG-7, NGG-12-fix lk-NGG-12 ngg-4";
    let bound = prefixes();
    assert_eq!(
        keys(text, tracker_only(&bound)),
        vec!["NGG-12", "ABC_9-3", "NGG-7", "NGG-12", "NGG-12", "ngg-4"]
    );
}

#[test]
fn rejects_unbound_prefixes_malformed_keys_and_unresolved_provider_refs() {
    let text = "UTF-8 SHA-256 ISO-8601 X-1 NGG- -12 NGG-12345678901 NGG--1 NGG 12 #5 !6 a/b#7";
    let bound = prefixes();
    assert!(keys(text, tracker_only(&bound)).is_empty());
    assert!(keys("NGG-12", ReferenceBinding::default()).is_empty());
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
fn hover_opens_after_the_delay_and_leave_closes_after_the_close_delay() {
    let mut card = CommitCard::default();
    let enter = card.hover(KEY, true);
    assert_eq!(enter.map(|timer| timer.delay_ms), Some(theme::COMMIT_CARD_OPEN_DELAY_MS));
    let timer = enter.expect("hover enter starts the open timer");
    assert!(card.confirms(timer));
    card.settle(timer, KEY.to_owned());
    assert_eq!(card.open(), Some(KEY));
    assert!(!card.pinned());
    let leave = card.hover(KEY, false);
    assert_eq!(leave.map(|timer| timer.delay_ms), Some(theme::COMMIT_CARD_CLOSE_DELAY_MS));
    let timer = leave.expect("hover leave starts the close timer");
    card.settle(timer, KEY.to_owned());
    assert_eq!(card.open(), None);
}

#[test]
fn returning_to_the_card_cancels_the_pending_close_and_a_closed_card_stays_closed_while_hovered() {
    let mut card = CommitCard::default();
    let enter = card.hover(KEY, true).expect("hover enter starts the open timer");
    card.settle(enter, KEY.to_owned());
    let leave = card.hover(KEY, false);
    assert!(card.hover(KEY, true).is_none());
    assert!(leave.is_some_and(|timer| !card.confirms(timer)));
    card.close();
    assert_eq!(card.open(), None);
    assert!(card.hover(KEY, true).is_none());
    assert!(card.hover(KEY, false).is_none());
    assert!(card.hover(KEY, true).is_some());
}

#[test]
fn click_pins_and_leave_does_not_close_a_pinned_card() {
    let mut card = CommitCard::default();
    card.open_pinned(KEY.to_owned());
    assert!(card.pinned());
    assert!(card.hover(KEY, false).is_none());
    assert_eq!(card.open(), Some(KEY));
    assert!(card.dismiss());
    assert_eq!(card.open(), None);
}

#[test]
fn ngg_3927_pull_request_number_in_a_description_becomes_a_link() {
    let urls = ReferenceUrls::new(ProviderKind::GitHub, "https://github.com/owner/repository");

    let linked = link_references("Follows up on #5209 today", Some(&urls));

    assert_eq!(
        linked,
        "Follows up on [#5209](https://github.com/owner/repository/issues/5209) today"
    );
}

#[test]
fn only_bound_tickets_inside_comments_are_found() {
    let lines =
        ["/** NGG-12 (decision): see UTF-8 and AG-67 */", "let code = \"NGG-12\"; // ABC_9-3"];
    let bound = prefixes();
    let found: Vec<_> = text_emphases(Some("rust"), lines.into_iter())
        .iter()
        .zip(lines)
        .map(|(emphasis, line)| comment_issue_ranges(line, emphasis, tracker_only(&bound)))
        .collect();
    assert_eq!(found, vec![vec![4..10], vec![24..31]]);
}
