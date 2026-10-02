use syn::Item;

const REMOTE_SOURCES: [&str; 3] = [
    include_str!("../src/remote_protocol.rs"),
    include_str!("../src/remote_leases.rs"),
    include_str!("../src/remote_workers.rs"),
];
const MINIMUM_STRING_NEWTYPES: usize = 9;
const EXPECTED_STRING_NEWTYPES: usize = 10;

#[test]
fn remote_string_newtypes_use_one_macro() {
    let mut population = 0;
    let mut old_macros = Vec::new();
    for source in REMOTE_SOURCES {
        let syntax = syn::parse_file(source).expect("remote source parses");
        for item in syntax.items {
            let Item::Macro(item_macro) = item else {
                continue;
            };
            if let Some(name) = &item_macro.ident {
                old_macros.push(name.to_string());
            }
            if item_macro.mac.path.is_ident("validated_string") {
                population += 1;
            }
        }
    }
    assert!(population >= MINIMUM_STRING_NEWTYPES);
    assert_eq!(population, EXPECTED_STRING_NEWTYPES);
    assert!(old_macros.is_empty(), "duplicate macros: {old_macros:?}");
}
