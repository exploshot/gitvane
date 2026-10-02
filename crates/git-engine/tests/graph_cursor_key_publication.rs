const GRAPH_PAGES: &str = include_str!("../src/graph_pages.rs");

#[test]
fn cursor_key_is_synced_before_atomic_publication() {
    let source = GRAPH_PAGES
        .split_once("fn streamed_cursor_key(")
        .expect("cursor key function must exist")
        .1
        .split_once("fn encode_streamed_position(")
        .expect("following function must exist")
        .0;
    let temporary = source.find("tempfile_in(repo.commondir())").expect("private temporary file");
    let write = source.find("temporary.write_all(&key)").expect("write temporary key");
    let sync = source.find("temporary.as_file().sync_all()").expect("sync temporary key");
    let publish =
        source.find("temporary.persist_noclobber(&path)").expect("atomic key publication");

    assert!(temporary < write);
    assert!(write < sync);
    assert!(sync < publish);
}
