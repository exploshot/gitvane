use shared_types::{
    validate_id, validate_oid, validate_repository_path, validate_text, MAX_REVIEW_ID_BYTES,
    MAX_REVIEW_PATH_BYTES,
};
use syn::visit::Visit;

const RECONCILIATION_SOURCE: &str = include_str!("../../review-analysis/src/reconciliation.rs");
const SHARED_VALIDATOR_COUNT: usize = 4;
const SHARED_LIMIT_COUNT: usize = 2;

#[derive(Default)]
struct ReconciliationSyntax {
    validator_calls: std::collections::BTreeSet<String>,
    duplicate_definitions: Vec<String>,
}

impl<'ast> Visit<'ast> for ReconciliationSyntax {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if matches!(
            item.sig.ident.to_string().as_str(),
            "valid_text"
                | "valid_repository_path"
                | "valid_inventory_id"
                | "valid_oid"
                | "validate_text"
                | "validate_repository_path"
                | "validate_id"
                | "validate_oid"
        ) {
            self.duplicate_definitions.push(item.sig.ident.to_string());
        }
        syn::visit::visit_item_fn(self, item);
    }

    fn visit_item_const(&mut self, item: &'ast syn::ItemConst) {
        if matches!(
            item.ident.to_string().as_str(),
            "MAX_REVIEW_ID_BYTES" | "MAX_REVIEW_PATH_BYTES"
        ) {
            self.duplicate_definitions.push(item.ident.to_string());
        }
        syn::visit::visit_item_const(self, item);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = &*call.func {
            if let Some(segment) = path.path.segments.last() {
                let name = segment.ident.to_string();
                if matches!(
                    name.as_str(),
                    "validate_text" | "validate_repository_path" | "validate_id" | "validate_oid"
                ) {
                    self.validator_calls.insert(name);
                }
            }
        }
        syn::visit::visit_expr_call(self, call);
    }
}

fn reconciliation_syntax(source: &str) -> ReconciliationSyntax {
    let file = syn::parse_file(source).expect("reconciliation source parses");
    let mut syntax = ReconciliationSyntax::default();
    syntax.visit_file(&file);
    syntax
}

#[test]
fn reconciliation_uses_shared_review_validators_and_limits_exclusively() {
    let syntax = reconciliation_syntax(RECONCILIATION_SOURCE);
    assert_eq!(syntax.validator_calls.len(), SHARED_VALIDATOR_COUNT);
    let file = syn::parse_file(RECONCILIATION_SOURCE).expect("reconciliation source parses");
    let shared_limits = file
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Use(item) => Some(item),
            _ => None,
        })
        .filter(|item| {
            let syn::UseTree::Path(path) = &item.tree else { return false };
            path.ident == "shared_types"
        })
        .flat_map(|item| {
            let syn::UseTree::Path(path) = &item.tree else { unreachable!() };
            let syn::UseTree::Group(group) = &*path.tree else { unreachable!() };
            group.items.iter()
        })
        .filter(|tree| match tree {
            syn::UseTree::Name(name) => {
                matches!(
                    name.ident.to_string().as_str(),
                    "MAX_REVIEW_ID_BYTES" | "MAX_REVIEW_PATH_BYTES"
                )
            }
            _ => false,
        })
        .count();
    assert_eq!(shared_limits, SHARED_LIMIT_COUNT);
    assert!(
        syntax.duplicate_definitions.is_empty(),
        "duplicate review definitions: {:?}",
        syntax.duplicate_definitions
    );
}

#[test]
fn review_cleanup_detector_rejects_old_local_definitions() {
    let source = "const MAX_REVIEW_ID_BYTES: usize = 64; fn valid_oid(_: &str) -> bool { true }";
    let syntax = reconciliation_syntax(source);
    assert_eq!(syntax.duplicate_definitions.len(), 2);
}

#[test]
fn shared_review_text_validation_enforces_length_and_controls() {
    assert!(validate_text("account-1", MAX_REVIEW_PATH_BYTES, "account").is_ok());
    assert!(validate_text("", MAX_REVIEW_PATH_BYTES, "account").is_err());
    assert!(validate_text("account\n1", MAX_REVIEW_PATH_BYTES, "account").is_err());
    assert!(validate_text(
        &"a".repeat(MAX_REVIEW_PATH_BYTES + 1),
        MAX_REVIEW_PATH_BYTES,
        "account"
    )
    .is_err());
}

#[test]
fn shared_review_path_validation_rejects_unsafe_components() {
    assert!(validate_repository_path("src/runtime.rs", "path").is_ok());
    assert!(validate_repository_path("src/../runtime.rs", "path").is_err());
    assert!(validate_repository_path("src/.GIT/config", "path").is_err());
    assert!(validate_repository_path("C:/runtime.rs", "path").is_err());
    assert!(validate_repository_path("src\\runtime.rs", "path").is_err());
    assert!(validate_repository_path("/src/runtime.rs", "path").is_err());
}

#[test]
fn shared_review_id_and_oid_validation_enforces_formats() {
    assert!(validate_id("file-001", "id").is_ok());
    assert!(validate_id("-file", "id").is_err());
    assert!(validate_id("File", "id").is_err());
    assert!(validate_id(&"a".repeat(MAX_REVIEW_ID_BYTES + 1), "id").is_err());
    assert!(validate_oid(&"a".repeat(40), "oid").is_ok());
    assert!(validate_oid(&"a".repeat(64), "oid").is_ok());
    assert!(validate_oid(&"a".repeat(39), "oid").is_err());
    assert!(validate_oid(&"z".repeat(40), "oid").is_err());
}
