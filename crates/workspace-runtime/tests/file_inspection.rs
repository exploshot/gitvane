use workspace_runtime::reads::ReadOperation;

#[test]
fn file_inspection_read_rejects_parent_path_before_history_read() {
    for operation in [
        ReadOperation::FileHistory { path: "../secret".to_owned(), revision: None },
        ReadOperation::FileBlame { path: "../secret".to_owned(), revision: None },
    ] {
        assert!(operation.validate_indexed_history().is_err());
    }
}
