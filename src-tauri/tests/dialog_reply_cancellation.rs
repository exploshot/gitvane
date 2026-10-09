use ngg::ipc::clone_destination_from_selection;
use syn::{ExprMacro, ExprMethodCall, Item, StmtMacro, parse_file, visit::Visit};

const CLONE_DIALOG_PERMISSION: &str = "dialog:allow-open";
const EXPECTED_CLONE_DIALOG_PERMISSION_COUNT: usize = 1;

#[derive(Default)]
struct ReplyHandling {
    sends: usize,
    checked_errors: usize,
    logs: usize,
}

impl<'ast> Visit<'ast> for ReplyHandling {
    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        if call.method == "send" {
            self.sends += 1;
        }
        if call.method == "is_err" {
            self.checked_errors += 1;
        }
        syn::visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_macro(&mut self, expression: &'ast ExprMacro) {
        if expression.mac.path.is_ident("eprintln") {
            self.logs += 1;
        }
        syn::visit::visit_expr_macro(self, expression);
    }

    fn visit_stmt_macro(&mut self, statement: &'ast StmtMacro) {
        if statement.mac.path.is_ident("eprintln") {
            self.logs += 1;
        }
        syn::visit::visit_stmt_macro(self, statement);
    }
}

fn function_handling(source: &str, name: &str) -> ReplyHandling {
    let file = parse_file(source).expect("valid Rust source");
    let function = file
        .items
        .into_iter()
        .find_map(|item| match item {
            Item::Fn(function) if function.sig.ident == name => Some(function),
            _ => None,
        })
        .expect("target function exists");
    let mut handling = ReplyHandling::default();
    handling.visit_block(&function.block);
    handling
}

#[test]
fn local_clone_consent_reply_failure_is_logged() {
    let source = include_str!("../src/local_clone.rs");
    let handling = function_handling(source, "confirm_local_clone_destination");
    assert_eq!(handling.sends, 1);
    assert_eq!(handling.checked_errors, 1);
    assert_eq!(handling.logs, 1);
}

#[test]
fn repository_picker_reply_failure_is_logged() {
    let source = include_str!("../src/ipc/mod.rs");
    let handling = function_handling(source, "pick_repository_directory");
    assert_eq!(handling.sends, 1);
    assert_eq!(handling.checked_errors, 1);
    assert_eq!(handling.logs, 1);
}

#[tokio::test]
async fn cancelled_clone_destination_dialog_returns_typed_cancel() {
    let selected: Result<Option<String>, ngg::error::IpcError> =
        clone_destination_from_selection(None).await;
    assert_eq!(selected.expect("cancel is a successful IPC result"), None);
}

#[tokio::test]
async fn clone_destination_picker_admits_a_plain_directory_without_opening_a_repository() {
    let directory = tempfile::tempdir().expect("plain destination parent");
    let expected = directory.path().canonicalize().expect("canonical directory");
    let selected = clone_destination_from_selection(Some(directory.path().to_path_buf()))
        .await
        .expect("plain directory is an admitted clone parent");
    assert_eq!(selected.as_deref(), expected.to_str());
}

#[tokio::test]
async fn clone_destination_picker_reports_a_disappeared_directory_as_typed_error() {
    let directory = tempfile::tempdir().expect("temporary destination parent");
    let path = directory.path().to_path_buf();
    drop(directory);
    let failure = clone_destination_from_selection(Some(path))
        .await
        .expect_err("disappeared selection is unavailable");
    assert_eq!(failure.code, ngg::error::IpcErrorCode::Repo);
}

#[test]
fn clone_destination_dialog_permission_is_enabled() {
    let capability: serde_json::Value =
        serde_json::from_str(include_str!("../capabilities/default.json"))
            .expect("default capability JSON");
    let permissions = capability["permissions"].as_array().expect("permission list");
    assert!(permissions.len() >= EXPECTED_CLONE_DIALOG_PERMISSION_COUNT);
    let matches =
        permissions.iter().filter(|entry| entry.as_str() == Some(CLONE_DIALOG_PERMISSION));
    assert_eq!(matches.count(), EXPECTED_CLONE_DIALOG_PERMISSION_COUNT);
}
