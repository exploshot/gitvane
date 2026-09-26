use syn::{ImplItem, Item, Type};

fn methods_for(source: &str, type_name: &str) -> Vec<String> {
    let parsed = syn::parse_file(source).expect("shared type source parses");
    let implementations = parsed
        .items
        .into_iter()
        .filter_map(|item| match item {
            Item::Impl(implementation) => Some(implementation),
            _ => None,
        })
        .filter(|implementation| match implementation.self_ty.as_ref() {
            Type::Path(path) => path.path.is_ident(type_name),
            _ => false,
        })
        .collect::<Vec<_>>();
    assert!(!implementations.is_empty(), "missing implementation for {type_name}");
    implementations
        .into_iter()
        .flat_map(|implementation| implementation.items)
        .filter_map(|item| match item {
            ImplItem::Fn(function) => Some(function.sig.ident.to_string()),
            _ => None,
        })
        .collect()
}

#[test]
fn unused_shared_type_helpers_are_absent() {
    let ecosystem = methods_for(include_str!("../src/dependency_insights.rs"), "Ecosystem");
    let analysis = methods_for(include_str!("../src/review_analysis.rs"), "ReviewAnalysis");

    assert!(!ecosystem.iter().any(|name| name == "lockfile_file_name"));
    assert!(!analysis.iter().any(|name| name == "validated_against_rules"));
}
