use shared_types::pull_request_inbox::{PR_INBOX_CHANGED_EVENT, PR_INBOX_LIST_LIMIT};

#[test]
fn generated_bindings_export_the_inbox_event_and_list_limit() {
    let bindings = ngg::specta_builder().export_str(ngg::specta_typescript_config()).unwrap();
    let expected = format!(
        "export const PR_INBOX_CONSTANTS = {{\"changedEvent\":\"{PR_INBOX_CHANGED_EVENT}\",\"listLimit\":{PR_INBOX_LIST_LIMIT}}} as const;"
    );
    let declarations: Vec<_> = bindings
        .lines()
        .filter(|line| line.starts_with("export const PR_INBOX_CONSTANTS ="))
        .collect();
    assert_eq!(declarations.len(), 1);
    assert_eq!(declarations[0], expected);
}
