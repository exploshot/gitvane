use std::fs;
use std::path::Path;

const REMOVED_APIS: [(&str, &str); 5] = [
    ("accounts.rs", "resolve_account_credential"),
    ("gitlab.rs", "diff_versions"),
    ("oauth/pkce.rs", "from_verifier"),
    ("contract/identity.rs", "is_nested"),
    ("contract/time.rs", "is_older_than"),
];
const MIN_FUNCTIONS: usize = 20;

fn functions(file: &syn::File) -> Vec<String> {
    let mut names = Vec::new();
    for item in &file.items {
        match item {
            syn::Item::Fn(function) => {
                names.push(function.sig.ident.to_string());
            }
            syn::Item::Impl(block) => {
                for member in &block.items {
                    if let syn::ImplItem::Fn(function) = member {
                        names.push(function.sig.ident.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    names
}

#[test]
fn unused_provider_operations_are_removed() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut inspected = 0;
    let mut offenders = Vec::new();
    for (relative_path, removed_api) in REMOVED_APIS {
        let path = root.join(relative_path);
        let source = fs::read_to_string(&path).expect("provider source is readable");
        let syntax = syn::parse_file(&source).expect("provider source parses");
        let names = functions(&syntax);
        inspected += names.len();
        if names.iter().any(|name| name.as_str() == removed_api) {
            offenders.push(format!("{relative_path}::{removed_api}"));
        }
    }
    assert!(inspected >= MIN_FUNCTIONS, "inspected {inspected} functions");
    assert!(offenders.is_empty(), "unused APIs: {offenders:?}");
}
