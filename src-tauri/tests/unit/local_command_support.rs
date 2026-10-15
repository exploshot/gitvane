use super::*;
use syn::visit::Visit;

#[derive(Default)]
struct StructuralUses {
    repository_path_calls: usize,
    repository_path_literals: usize,
    merge_path_literals: usize,
    provider_account_refs: usize,
    provider_account_literals: usize,
    connection_unavailable_calls: usize,
    authorize_calls: usize,
    authority_calls: usize,
    authority_refusal_literals: usize,
    authority_refusal_refs: usize,
    try_state_calls: usize,
    store_with_reason_calls: usize,
    to_str_calls: usize,
}

impl<'ast> Visit<'ast> for StructuralUses {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = call.func.as_ref() {
            match path.path.segments.last().map(|segment| segment.ident.to_string()).as_deref() {
                Some("repository_path_str") => self.repository_path_calls += 1,
                Some("store_with_reason") => self.store_with_reason_calls += 1,
                Some("connection_unavailable_error") => self.connection_unavailable_calls += 1,
                _ => {}
            }
        }
        syn::visit::visit_expr_call(self, call);
    }

    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        if path
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "PROVIDER_ACCOUNT_NOT_CONNECTED")
        {
            self.provider_account_refs += 1;
        }
        if path.path.segments.last().is_some_and(|segment| segment.ident == "AUTHORITY_REFUSED") {
            self.authority_refusal_refs += 1;
        }
        syn::visit::visit_expr_path(self, path);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        match call.method.to_string().as_str() {
            "authorize" => self.authorize_calls += 1,
            "authority" => self.authority_calls += 1,
            "try_state" => self.try_state_calls += 1,
            "to_str" => self.to_str_calls += 1,
            _ => {}
        }
        syn::visit::visit_expr_method_call(self, call);
    }

    fn visit_lit_str(&mut self, literal: &'ast syn::LitStr) {
        match literal.value().as_str() {
            "repository path is not valid UTF-8" => self.repository_path_literals += 1,
            "local merge repository path is not UTF-8" => self.merge_path_literals += 1,
            "Provider account is not connected" => self.provider_account_literals += 1,
            "remote window authority refused" => self.authority_refusal_literals += 1,
            _ => {}
        }
    }
}

fn scan_named_modules(names: &[&str]) -> Vec<(String, StructuralUses)> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let modules = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| names.contains(&name))
        })
        .map(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let source = std::fs::read_to_string(&path).unwrap();
            let syntax = syn::parse_file(&source).unwrap();
            let mut uses = StructuralUses::default();
            uses.visit_file(&syntax);
            (name, uses)
        })
        .collect::<Vec<_>>();
    assert_eq!(modules.len(), names.len(), "missing source module in structural scan");
    modules
}

#[test]
fn repository_path_and_identity_share_one_validated_value() {
    let path = Path::new("/fixture/repository");
    let (text, identity) = repository_identity(path).unwrap();
    assert_eq!(text, repository_path_str(path).unwrap());
    assert_eq!(identity.as_str(), text);
}

#[cfg(unix)]
#[test]
fn non_utf8_repository_path_keeps_the_validation_reason() {
    use std::os::unix::ffi::OsStringExt;

    let path = std::path::PathBuf::from(std::ffi::OsString::from_vec(vec![b'/', 0xff]));
    match repository_identity(&path) {
        Err(Error::Validation { reason }) => assert_eq!(reason, NON_UTF8_REPOSITORY_PATH),
        other => panic!("expected path validation error, got {other:?}"),
    }
}

#[test]
fn timestamp_matches_the_system_clock_in_seconds() {
    let before = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let observed = unix_timestamp_secs(CLOCK_UNREPRESENTABLE).unwrap();
    let after = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    assert!(observed >= i64::try_from(before).unwrap());
    assert!(observed <= i64::try_from(after).unwrap());
}

#[test]
fn local_command_modules_have_no_duplicate_helpers() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let modules = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
                matches!(
                    name,
                    "local_merge_commands.rs"
                        | "local_pull_request_commands.rs"
                        | "local_review_thread_commands.rs"
                )
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(modules.len(), 3, "expected three local command modules");
    let mut duplicates = Vec::new();
    for path in &modules {
        let source = std::fs::read_to_string(path).unwrap();
        let syntax = syn::parse_file(&source).unwrap();
        for item in syntax.items {
            if let syn::Item::Fn(function) = item {
                let name = function.sig.ident.to_string();
                if matches!(name.as_str(), "store" | "timestamp" | "repository_identity") {
                    duplicates.push((path.clone(), name));
                }
            }
        }
    }
    assert!(duplicates.is_empty(), "duplicate local command helpers: {duplicates:?}");
}

#[test]
fn repository_path_errors_have_one_owner() {
    let modules = scan_named_modules(&[
        "local_command_support.rs",
        "local_merge_commands.rs",
        "local_pull_request_commands.rs",
        "local_review_thread_commands.rs",
        "repository_provider_link_commands.rs",
        "stack_submission.rs",
    ]);
    let path_calls: usize = modules.iter().map(|(_, uses)| uses.repository_path_calls).sum();
    let shared_literals: usize =
        modules.iter().map(|(_, uses)| uses.repository_path_literals).sum();
    let merge_literals: usize = modules.iter().map(|(_, uses)| uses.merge_path_literals).sum();
    let merge = modules.iter().find(|(name, _)| name == "local_merge_commands.rs").unwrap();
    assert!(path_calls >= 6, "repository path validation call population shrank");
    assert_eq!(shared_literals, 1);
    assert_eq!(merge_literals, 0);
    assert_eq!(merge.1.to_str_calls, 0);
}

#[test]
fn provider_account_error_has_one_owner() {
    let modules = scan_named_modules(&["provider_commands.rs", "review_analysis_commands.rs"]);
    let references: usize = modules.iter().map(|(_, uses)| uses.provider_account_refs).sum();
    let literals: usize = modules.iter().map(|(_, uses)| uses.provider_account_literals).sum();
    let source =
        syn::parse_file(include_str!("../../../crates/gitvane-core/src/provider_service.rs"))
            .unwrap();
    let mut owner = StructuralUses::default();
    owner.visit_file(&source);
    assert!(owner.connection_unavailable_calls >= 4, "provider account helper population shrank");
    assert!(
        owner.provider_account_refs + owner.connection_unavailable_calls >= 9,
        "provider account error call population shrank"
    );
    assert_eq!(owner.provider_account_literals, 1);
    assert_eq!(references, 0);
    assert_eq!(literals, 0);
}

#[test]
fn remote_authority_errors_have_one_owner() {
    let modules = scan_named_modules(&["remote_connection_service.rs"]);
    let uses = &modules[0].1;
    assert!(uses.authorize_calls >= 8, "remote authorization call population shrank");
    assert_eq!(uses.authority_calls, 5);
    assert_eq!(uses.authority_refusal_literals, 1);
    assert_eq!(uses.authority_refusal_refs, 1);
}

#[test]
fn stack_store_uses_the_shared_lookup() {
    let modules = scan_named_modules(&["local_command_support.rs", "stack_commands.rs"]);
    let lookups: usize = modules.iter().map(|(_, uses)| uses.try_state_calls).sum();
    let shared_calls: usize = modules.iter().map(|(_, uses)| uses.store_with_reason_calls).sum();
    assert!(shared_calls >= 2, "shared store lookup call population shrank");
    assert_eq!(lookups, 1);
}
