const SYNC_CONTRACT: &str = include_str!("../src/contract/sync.rs");

#[test]
fn full_database_id_has_no_explanatory_doc_comment() {
    let lines: Vec<&str> = SYNC_CONTRACT.lines().collect();
    let declaration = lines
        .iter()
        .position(|line| line.trim() == "pub struct FullDatabaseId(i64);")
        .expect("FullDatabaseId declaration exists");
    let doc_comment_lines = lines[..declaration]
        .iter()
        .rev()
        .take_while(|line| line.trim_start().starts_with("///"))
        .count();

    assert_eq!(doc_comment_lines, 0);
}
