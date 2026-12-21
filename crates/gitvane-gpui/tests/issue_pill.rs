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
