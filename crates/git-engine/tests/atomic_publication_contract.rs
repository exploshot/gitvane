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
fn manifest_syncs_new_directory_entries_before_publication() {
    let body = between(HISTORY_PURGE, "fn write_manifest(", "fn read_manifest(");
    let root_creation =
        body.find("fs::create_dir_all(manifest_root)").expect("manifest root created");
    let common_directory_sync =
        body.find("fs::File::open(repo.commondir())").expect("common directory opened for sync");
    let manifest_directory_creation =
        body.find("fs::create_dir_all(parent)").expect("manifest directory created");
    let root_sync =
        body.find("fs::File::open(manifest_root)").expect("manifest root opened for sync");
    let publication = body.find("atomic_write::publish(&path, &bytes, true)").expect("publication");
    assert!(
        body[common_directory_sync..manifest_directory_creation].contains("directory.sync_all()")
    );
    assert!(body[root_sync..publication].contains("directory.sync_all()"));
    assert!(root_creation < common_directory_sync);
    assert!(common_directory_sync < manifest_directory_creation);
    assert!(manifest_directory_creation < root_sync);
    assert!(root_sync < publication);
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
