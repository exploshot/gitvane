use shared_errors::Error;

use crate::error::{store_err, store_failure};

#[test]
fn store_err_preserves_operation_table_and_display_detail() {
    let table = String::from("mutable_table");
    let detail = "redb transaction failed while reading table metadata at offset 4096";
    let error = store_err("read", &table)(std::io::Error::other(detail));
    match error {
        Error::Store { operation, table, detail } => {
            assert_eq!(operation, "read");
            assert_eq!(table, "mutable_table");
            assert_eq!(
                detail,
                "redb transaction failed while reading table metadata at offset 4096"
            );
        }
        other => panic!("expected store error, got {other:?}"),
    }
}

#[test]
fn store_failure_preserves_operation_table_and_detail() {
    let error = store_failure("validate", "durable_table", "invalid record");
    match error {
        Error::Store { operation, table, detail } => {
            assert_eq!(operation, "validate");
            assert_eq!(table, "durable_table");
            assert_eq!(detail, "invalid record");
        }
        other => panic!("expected store error, got {other:?}"),
    }
}
