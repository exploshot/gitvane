use gitvane_gpui::model::{CardView, IssuePill, PillCardBody};

const KEYS: [&str; 3] = ["#7", "#8", "#9"];
const MINIMUM_KEYS: usize = 3;

fn body() -> PillCardBody {
    PillCardBody::Provider(CardView {
        target: gitvane_gpui::model::CardTarget::Issue,
        heading: String::new(),
        description: None,
        badges: Vec::new(),
        sections: Vec::new(),
    })
}

#[test]
fn second_hover_does_not_start_a_second_lookup() {
    assert!(KEYS.len() >= MINIMUM_KEYS);
    let mut pill = IssuePill::default();
    for key in KEYS {
        let generation = pill.begin(key).expect("first hover starts a lookup");
        assert!(pill.resolve(generation, key.to_owned(), vec![body()]));
    }
    for key in KEYS {
        assert!(pill.begin(key).is_none());
        assert!(pill.ready(key).is_some());
    }
}

#[test]
fn refresh_forgets_resolved_cards() {
    let mut pill = IssuePill::default();
    let generation = pill.begin(KEYS[0]).expect("lookup");
    assert!(pill.resolve(generation, KEYS[0].to_owned(), vec![body()]));
    pill.refresh();
    assert!(pill.begin(KEYS[0]).is_some());
}

#[test]
fn unbound_prefix_message_is_owned_only_by_core() {
    let mut owners = Vec::new();
    for (owner, source) in [
        ("gpui", include_str!("../src/runtime.rs")),
        ("core", include_str!("../../gitvane-core/src/issue_trackers.rs")),
    ] {
        let syntax = syn::parse_file(source).expect("valid Rust source");
        assert!(!syntax.items.is_empty(), "{owner}");
        for item in syntax.items {
            if let syn::Item::Const(item) = item
                && let syn::Expr::Lit(value) = *item.expr
                && let syn::Lit::Str(value) = value.lit
                && value.value() == "no tracker is linked to this ticket prefix"
            {
                owners.push(owner);
            }
        }
    }
    assert_eq!(owners, ["core"]);
}
