use gitvane_core::issue_intake::{WORK_BRANCH_PREFIX, work_branch_name};

const ISSUE_ID: &str = "PROJ-7";
const FALLBACK_SLUG: &str = "work";
const ADVERSARIAL_TITLES: [&str; 8] =
    ["../x", "a..b", "~^:", "a b\\c", "refs/heads/x", "\u{e9}\u{4e2d}\u{6587}", "", "   "];
const FORBIDDEN_FRAGMENTS: [&str; 7] = ["..", "~", "^", ":", "\\", "//", "@{"];

fn branch(title: &str) -> String {
    work_branch_name(ISSUE_ID, title).unwrap_or_default()
}

#[test]
fn adversarial_titles_yield_only_safe_branch_names() {
    let names: Vec<String> = ADVERSARIAL_TITLES.iter().map(|title| branch(title)).collect();
    assert_eq!(names.len(), ADVERSARIAL_TITLES.len());
    let head = format!("{WORK_BRANCH_PREFIX}{ISSUE_ID}-");
    for (title, name) in ADVERSARIAL_TITLES.iter().zip(&names) {
        assert!(name.starts_with(&head), "{title:?} gave {name:?}");
        assert!(name.len() > head.len(), "{title:?} gave {name:?}");
        assert!(!name.ends_with('-'), "{title:?} gave {name:?}");
        assert!(
            name.chars().all(|character| character.is_ascii_alphanumeric()
                || character == '-'
                || character == '/'),
            "{title:?} gave {name:?}"
        );
        for fragment in FORBIDDEN_FRAGMENTS {
            assert!(!name.contains(fragment), "{title:?} gave {name:?}");
        }
    }
    let fallbacks = names.iter().filter(|name| name.ends_with(FALLBACK_SLUG)).count();
    assert!(fallbacks >= 3, "empty, blank and non-ASCII titles fall back to the default slug");
}

#[test]
fn issue_ids_that_are_not_tracker_keys_are_refused() {
    let refused =
        ["proj-7", "PROJ-0", "PROJ-07", "7", "PROJ-", "-7", "PROJ-7x", "../x-1", "N GG-7", ""];
    let refusals = refused.iter().filter(|id| work_branch_name(id, "x").is_err()).count();
    assert_eq!(refusals, refused.len());
}

#[test]
fn umlauts_and_accents_keep_their_letters_in_branch_names() {
    let head = format!("{WORK_BRANCH_PREFIX}{ISSUE_ID}-");
    assert_eq!(
        branch("Über Größe: Änderung für Café"),
        format!("{head}ueber-groesse-aenderung-fuer-cafe")
    );
    assert_eq!(branch("U\u{308}ber Cafe\u{301} a\u{300}"), format!("{head}ueber-cafe-a"));
}
