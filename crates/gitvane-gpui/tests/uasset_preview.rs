use std::path::Path;

use gitvane_gpui::element_ids::{
    UASSET_COMPARE_SELECTOR, UASSET_TABLE_SELECTOR, commit_row_selector,
};
use gpui::TestAppContext;
use tokio::runtime::Runtime;

use crate::{click_support, git_fixture, repository_mount, support};

const ASSET_PATH: &str = "Content/MyMesh.uasset";
const OBJECT_VERSION: i32 = 522;
const OBJECT_VERSION_UE5: i32 = 1018;
const EXPORT_BYTES_AFTER_CLASS: usize = 108;
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

fn write_i32(buf: &mut Vec<u8>, value: i32) {
    buf.extend_from_slice(&value.to_le_bytes());
}

fn write_u32(buf: &mut Vec<u8>, value: u32) {
    buf.extend_from_slice(&value.to_le_bytes());
}

fn write_u16(buf: &mut Vec<u8>, value: u16) {
    buf.extend_from_slice(&value.to_le_bytes());
}

fn write_fstring(buf: &mut Vec<u8>, text: &str) {
    if text.is_empty() {
        write_i32(buf, 0);
        return;
    }
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    write_i32(buf, bytes.len() as i32);
    buf.extend_from_slice(&bytes);
}

fn write_fname(buf: &mut Vec<u8>, index: i32) {
    write_i32(buf, index);
    write_i32(buf, 0);
}

fn patch_i32(buf: &mut [u8], at: usize, value: i32) {
    buf[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

pub(crate) fn build_package(thumbnail_height: i32) -> Vec<u8> {
    let mut header = Vec::new();
    write_u32(&mut header, 0x9E2A_83C1);
    write_i32(&mut header, -8);
    write_i32(&mut header, 864);
    write_i32(&mut header, OBJECT_VERSION);
    write_i32(&mut header, OBJECT_VERSION_UE5);
    write_i32(&mut header, 0);
    header.extend_from_slice(&[0u8; 20]);
    write_i32(&mut header, 0);
    write_i32(&mut header, 0);
    write_fstring(&mut header, "");
    write_u32(&mut header, 0);
    write_i32(&mut header, 5);
    let name_offset_at = header.len();
    write_i32(&mut header, 0);
    write_i32(&mut header, 0);
    write_i32(&mut header, 0);
    write_fstring(&mut header, "");
    write_i32(&mut header, 0);
    write_i32(&mut header, 0);
    write_i32(&mut header, 1);
    let export_offset_at = header.len();
    write_i32(&mut header, 0);
    write_i32(&mut header, 2);
    let import_offset_at = header.len();
    write_i32(&mut header, 0);
    write_i32(&mut header, 0);
    write_i32(&mut header, 0);
    write_i32(&mut header, 0);
    write_i32(&mut header, 0);
    write_i32(&mut header, 0);
    write_i32(&mut header, 0);
    write_i32(&mut header, 0);
    write_i32(&mut header, 0);
    write_i32(&mut header, 0);
    let thumbnail_offset_at = header.len();
    write_i32(&mut header, 0);
    write_i32(&mut header, 0);
    write_i32(&mut header, 0);
    header.extend_from_slice(&[0u8; 16]);
    write_i32(&mut header, 0);
    write_u16(&mut header, 5);
    write_u16(&mut header, 3);
    write_u16(&mut header, 2);
    write_u32(&mut header, 0);
    write_fstring(&mut header, "");

    let name_offset = header.len() as i32;
    let names = ["/Script/CoreUObject", "Package", "/Script/Engine", "Class", "StaticMesh"];
    for name in names {
        write_fstring(&mut header, name);
        write_u32(&mut header, 0);
    }

    let import_offset = header.len() as i32;
    write_fname(&mut header, 0);
    write_fname(&mut header, 1);
    write_i32(&mut header, 0);
    write_fname(&mut header, 2);
    write_fname(&mut header, 2);
    write_i32(&mut header, 0);
    write_fname(&mut header, 0);
    write_fname(&mut header, 3);
    write_i32(&mut header, -1);
    write_fname(&mut header, 4);
    write_fname(&mut header, 0);
    write_i32(&mut header, 0);

    let export_offset = header.len() as i32;
    write_i32(&mut header, -2);
    header.extend_from_slice(&[0u8; EXPORT_BYTES_AFTER_CLASS]);

    let thumbnail_offset = header.len() as i32;
    write_i32(&mut header, 1);
    write_fstring(&mut header, "StaticMesh");
    write_fstring(&mut header, "MyMesh");
    let file_offset_at = header.len();
    write_i32(&mut header, 0);
    let file_offset = header.len() as i32;
    write_i32(&mut header, 4);
    write_i32(&mut header, thumbnail_height);
    write_i32(&mut header, PNG_SIGNATURE.len() as i32);
    header.extend_from_slice(PNG_SIGNATURE);
    patch_i32(&mut header, file_offset_at, file_offset);

    patch_i32(&mut header, name_offset_at, name_offset);
    patch_i32(&mut header, export_offset_at, export_offset);
    patch_i32(&mut header, import_offset_at, import_offset);
    patch_i32(&mut header, thumbnail_offset_at, thumbnail_offset);
    header
}

fn commit_binary_file(repository: &Path, path: &str, bytes: &[u8], message: &str) {
    let target = repository.join(path);
    std::fs::create_dir_all(target.parent().expect("parent")).expect("directory");
    std::fs::write(target, bytes).expect("file");
    git_fixture::git(repository, &["add", "--all"]);
    git_fixture::git(repository, &["commit", "--quiet", "-m", message]);
}

#[test]
fn a_changed_uasset_shows_its_thumbnail_and_table_in_the_diff() {
    let root = tempfile::tempdir().expect("root");
    let repository = repository_mount::init_repository(root.path());
    commit_binary_file(&repository, ASSET_PATH, &build_package(4), "baseline");
    commit_binary_file(&repository, ASSET_PATH, &build_package(-4), "recook");
    let head = git_fixture::git(&repository, &["rev-parse", "HEAD"]);
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    let view = shell
        .read_with(&*window, |shell, _| shell.repository_view().cloned())
        .expect("repository view");
    repository_mount::wait_until(window, "the commit row never rendered", |window| {
        support::bounds(window, commit_row_selector(&head)).is_some()
    });
    click_support::click(window, commit_row_selector(&head));
    repository_mount::wait_until(window, "uasset diff never loaded", |window| {
        view.read_with(&*window, |view, _| view.diff_paths().iter().any(|path| path == ASSET_PATH))
    });
    repository_mount::wait_until(window, "uasset preview never rendered", |window| {
        support::bounds(window, UASSET_COMPARE_SELECTOR.to_owned()).is_some()
    });
    repository_mount::wait_until(window, "the asset metadata table never rendered", |window| {
        support::bounds(window, UASSET_TABLE_SELECTOR.to_owned()).is_some()
    });
}
