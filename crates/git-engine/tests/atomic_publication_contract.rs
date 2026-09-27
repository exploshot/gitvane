const HISTORY_PURGE: &str = include_str!("../src/history_purge.rs");
const BRANCH_INTEGRATION: &str = include_str!("../src/branch_integration.rs");
const WORKING_FILE: &str = include_str!("../src/working_file.rs");

fn between<'a>(source: &'a str, start: &str, end: &str) -> &'a str {
    let (_, remainder) = source.split_once(start).expect("publication function exists");
    let (body, _) = remainder.split_once(end).expect("publication boundary exists");
    body
}

#[test]
fn manifest_uses_atomic_file_and_directory_sync() {
    let body = between(HISTORY_PURGE, "fn write_manifest(", "fn read_manifest(");
    assert!(body.contains("atomic_write::publish(&path, &bytes, true)"));
    let atomic_write = atomic_write_source();
    let write = atomic_write.find("write_all(bytes)").expect("temporary receives content");
    let file_sync = atomic_write.find("as_file().sync_all()").expect("temporary is synced");
    let rename = atomic_write.find("persist_noclobber(path)").expect("temporary is published");
    let directory_sync = atomic_write.rfind("sync_all()").expect("directory is synced");
    assert!(write < file_sync && file_sync < rename && rename < directory_sync);
}

#[test]
fn branch_session_uses_atomic_create_new_publication() {
    let body = between(BRANCH_INTEGRATION, "fn write_session(", "fn remove_session(");
    assert!(body.contains("atomic_write::publish(&session_path(repo), &bytes, true)"));
    assert!(atomic_write_source().contains("temporary.persist_noclobber(path)"));
}

fn atomic_write_source() -> String {
    std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/atomic_write.rs"))
        .expect("atomic publisher exists")
}

#[test]
fn working_file_syncs_parent_after_rename() {
    let body =
        between(WORKING_FILE, "pub(super) fn write_with_checkpoint(", "fn verify_temporary(");
    let rename = body.find("renameat(&found.parent").expect("rename publication");
    let directory_sync = body[rename..].find(".sync_all()").expect("directory sync after rename");
    assert!(directory_sync > 0);
}
