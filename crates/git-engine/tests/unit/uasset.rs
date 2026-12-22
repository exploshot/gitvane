use shared_types::UassetSummaryRead;

use super::uasset_summary_from_bytes;

const OBJECT_VERSION: i32 = 522;
const OBJECT_VERSION_UE5: i32 = 1018;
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

struct PackageOptions {
    legacy_file_version: i32,
    package_flags: u32,
    with_thumbnail: bool,
    thumbnail_height: i32,
}

impl Default for PackageOptions {
    fn default() -> Self {
        Self {
            legacy_file_version: -8,
            package_flags: 0,
            with_thumbnail: true,
            thumbnail_height: 4,
        }
    }
}

struct BuiltPackage {
    bytes: Vec<u8>,
    name_count_at: usize,
}

fn build_package(options: &PackageOptions) -> BuiltPackage {
    let mut header = Vec::new();
    write_u32(&mut header, 0x9E2A_83C1);
    write_i32(&mut header, options.legacy_file_version);
    write_i32(&mut header, 864);
    write_i32(&mut header, OBJECT_VERSION);
    let ue5_present = options.legacy_file_version <= -8;
    if ue5_present {
        write_i32(&mut header, OBJECT_VERSION_UE5);
    }
    write_i32(&mut header, 0);
    if ue5_present {
        header.extend_from_slice(&[0u8; 20]);
        write_i32(&mut header, 0);
    }
    write_i32(&mut header, 0);
    if !ue5_present {
        write_i32(&mut header, 0);
    }
    write_fstring(&mut header, "");
    write_u32(&mut header, options.package_flags);
    let name_count_at = header.len();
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

    let thumbnail_offset = if options.with_thumbnail { header.len() as i32 } else { 0 };
    if options.with_thumbnail {
        write_i32(&mut header, 1);
        write_fstring(&mut header, "Blueprint");
        write_fstring(&mut header, "MyMesh");
        let file_offset_at = header.len();
        write_i32(&mut header, 0);
        let file_offset = header.len() as i32;
        write_i32(&mut header, 4);
        write_i32(&mut header, options.thumbnail_height);
        write_i32(&mut header, PNG_SIGNATURE.len() as i32);
        header.extend_from_slice(PNG_SIGNATURE);
        patch_i32(&mut header, file_offset_at, file_offset);
    }

    patch_i32(&mut header, name_offset_at, name_offset);
    patch_i32(&mut header, export_offset_at, export_offset);
    patch_i32(&mut header, import_offset_at, import_offset);
    patch_i32(&mut header, thumbnail_offset_at, thumbnail_offset);
    BuiltPackage { bytes: header, name_count_at }
}

#[test]
fn valid_ue5_package_with_thumbnail_resolves_class_imports_and_thumbnail() {
    let bytes = build_package(&PackageOptions::default()).bytes;
    let UassetSummaryRead::Ready { summary } = uasset_summary_from_bytes(&bytes) else {
        panic!("expected a ready summary");
    };
    assert_eq!(summary.asset_class.as_deref(), Some("Blueprint"));
    assert_eq!(summary.engine_version, "5.3.2");
    assert_eq!(summary.imported_packages, vec!["/Script/Engine".to_string()]);
    let thumbnail = summary.thumbnail.expect("thumbnail present");
    assert_eq!(thumbnail.mime_type, "image/png");
    assert_eq!(thumbnail.bytes, PNG_SIGNATURE);
}

#[test]
fn negative_thumbnail_height_reports_jpeg_mime_type() {
    let options = PackageOptions { thumbnail_height: -4, ..PackageOptions::default() };
    let bytes = build_package(&options).bytes;
    let UassetSummaryRead::Ready { summary } = uasset_summary_from_bytes(&bytes) else {
        panic!("expected a ready summary");
    };
    assert_eq!(summary.thumbnail.expect("thumbnail present").mime_type, "image/jpeg");
}

#[test]
fn missing_thumbnail_reports_no_thumbnail() {
    let options = PackageOptions { with_thumbnail: false, ..PackageOptions::default() };
    let bytes = build_package(&options).bytes;
    let UassetSummaryRead::Ready { summary } = uasset_summary_from_bytes(&bytes) else {
        panic!("expected a ready summary");
    };
    assert!(summary.thumbnail.is_none());
    assert_eq!(summary.asset_class.as_deref(), Some("StaticMesh"));
}

#[test]
fn truncation_at_every_prefix_length_never_panics_or_reports_ready() {
    let bytes = build_package(&PackageOptions::default()).bytes;
    for cut in 0..bytes.len() {
        let prefix = &bytes[..cut];
        let outcome = uasset_summary_from_bytes(prefix);
        assert!(!matches!(outcome, UassetSummaryRead::Ready { .. }));
    }
}

#[test]
fn name_count_overflow_is_reported_as_malformed() {
    let mut package = build_package(&PackageOptions::default());
    patch_i32(&mut package.bytes, package.name_count_at, i32::MAX);
    assert!(matches!(uasset_summary_from_bytes(&package.bytes), UassetSummaryRead::Malformed));
}

#[test]
fn legacy_file_version_outside_supported_window_is_unsupported_version() {
    let options = PackageOptions { legacy_file_version: -4, ..PackageOptions::default() };
    let bytes = build_package(&options).bytes;
    assert!(matches!(uasset_summary_from_bytes(&bytes), UassetSummaryRead::UnsupportedVersion));
}

#[test]
fn cooked_package_flag_is_reported_before_further_parsing() {
    let options = PackageOptions { package_flags: 0x0000_0200, ..PackageOptions::default() };
    let bytes = build_package(&options).bytes;
    assert!(matches!(uasset_summary_from_bytes(&bytes), UassetSummaryRead::Cooked));
}

#[test]
fn bad_magic_is_reported_as_not_a_package() {
    let bytes = vec![0u8; 64];
    assert!(matches!(uasset_summary_from_bytes(&bytes), UassetSummaryRead::NotAPackage));
}

#[test]
fn unversioned_package_is_reported_distinctly() {
    let mut header = Vec::new();
    write_u32(&mut header, 0x9E2A_83C1);
    write_i32(&mut header, -8);
    write_i32(&mut header, 0);
    write_i32(&mut header, 0);
    assert!(matches!(uasset_summary_from_bytes(&header), UassetSummaryRead::Unversioned));
}

#[test]
fn lfs_pointer_content_is_recognized_before_parsing() {
    let mut bytes = crate::lfs_pointer::LFS_POINTER_PREFIX.to_vec();
    bytes.extend_from_slice(
        b"oid sha256:0000000000000000000000000000000000000000000000000000000000000000\nsize 42\n",
    );
    assert!(matches!(uasset_summary_from_bytes(&bytes), UassetSummaryRead::LfsPointer));
}
