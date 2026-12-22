use shared_errors::Error;

use crate::error::store_err;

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
