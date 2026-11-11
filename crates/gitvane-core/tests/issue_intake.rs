use gitvane_core::issue_intake::{WORK_BRANCH_PREFIX, key_prefix, work_branch_name};

const ISSUE_ID: &str = "NGG-7";
const SLUG_LIMIT: usize = 48;
const FALLBACK_SLUG: &str = "work";
const ADVERSARIAL_TITLES: [&str; 8] =
    ["../x", "a..b", "~^:", "a b\\c", "refs/heads/x", "\u{e9}\u{4e2d}\u{6587}", "", "   "];
const FORBIDDEN_FRAGMENTS: [&str; 7] = ["..", "~", "^", ":", "\\", "//", "@{"];

fn branch(title: &str) -> String {
    work_branch_name(ISSUE_ID, title).unwrap_or_default()
}

#[test]
fn branch_name_follows_the_vue_work_branch_rules() {
    assert_eq!(
        work_branch_name("NGG-2474", "Issue intake: link/create!").ok().as_deref(),
        Some("issue/NGG-2474-issue-intake-link-create")
    );
    let long = branch(&"a".repeat(SLUG_LIMIT * 2));
    assert_eq!(long.len(), format!("{WORK_BRANCH_PREFIX}{ISSUE_ID}-").len() + SLUG_LIMIT);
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
    let refused = ["ngg-7", "NGG-0", "NGG-07", "7", "NGG-", "-7", "NGG-7x", "../x-1", "N GG-7", ""];
    let refusals = refused.iter().filter(|id| work_branch_name(id, "x").is_err()).count();
    assert_eq!(refusals, refused.len());
}

#[test]
fn key_prefixes_are_trimmed_uppercased_and_validated() {
    let accepted = [(" ngg ", "NGG"), ("NGG", "NGG"), ("a1_b", "A1_B"), ("x", "X")];
    for (input, expected) in accepted {
        assert_eq!(key_prefix(input).ok().as_deref(), Some(expected), "{input:?}");
    }
    let rejected = ["", "   ", "1ngg", "_ngg", "ng-g", "ng g", "ng.g", "\u{e9}a", "ngg/..", "a\nb"];
    let refusals = rejected.iter().filter(|input| key_prefix(input).is_err()).count();
    assert_eq!(refusals, rejected.len());
}
