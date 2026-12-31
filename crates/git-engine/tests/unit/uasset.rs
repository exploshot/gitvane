use shared_types::UassetSummaryRead;

use super::uasset_summary_from_bytes;

const OBJECT_VERSION: i32 = 522;
const OBJECT_VERSION_UE5: i32 = 1018;
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const DEFAULT_NAMES: [&str; 5] =
    ["/Script/CoreUObject", "Package", "/Script/Engine", "Class", "StaticMesh"];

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

#[derive(Clone, Copy)]
struct Export {
    class_index: i32,
    outer_index: i32,
    is_asset: bool,
}

fn write_export(buf: &mut Vec<u8>, export: Export) {
    write_i32(buf, export.class_index);
    write_i32(buf, 0);
    write_i32(buf, 0);
    write_i32(buf, export.outer_index);
    write_fname(buf, 0);
    write_u32(buf, 0);
    buf.extend_from_slice(&[0u8; 16 + 12 + 4]);
    write_u32(buf, 0);
    write_i32(buf, 0);
    write_i32(buf, i32::from(export.is_asset));
    buf.extend_from_slice(&[0u8; 4 + 20 + 16]);
}

struct PackageOptions {
    legacy_file_version: i32,
    package_flags: u32,
    with_thumbnail: bool,
    thumbnail_height: i32,
    exports: Vec<Export>,
    names: Option<Vec<String>>,
    import_refs: Option<Vec<(i32, i32)>>,
}

impl Default for PackageOptions {
    fn default() -> Self {
        Self {
            legacy_file_version: -8,
            package_flags: 0,
            with_thumbnail: true,
            thumbnail_height: 4,
            exports: vec![Export { class_index: -2, outer_index: 0, is_asset: true }],
            names: None,
            import_refs: None,
        }
    }
}

struct BuiltPackage {
    bytes: Vec<u8>,
    name_count_at: usize,
    export_offset: usize,
}

fn build_package(options: &PackageOptions) -> BuiltPackage {
    let names: Vec<String> = options
        .names
        .clone()
        .unwrap_or_else(|| DEFAULT_NAMES.iter().map(|name| (*name).to_string()).collect());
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
    write_i32(&mut header, names.len() as i32);
    let name_offset_at = header.len();
    write_i32(&mut header, 0);
    write_i32(&mut header, 0);
    write_i32(&mut header, 0);
    write_fstring(&mut header, "");
    write_i32(&mut header, 0);
    write_i32(&mut header, 0);
    write_i32(&mut header, options.exports.len() as i32);
    let export_offset_at = header.len();
    write_i32(&mut header, 0);
    let import_count = options.import_refs.as_ref().map_or(2, Vec::len);
    write_i32(&mut header, import_count as i32);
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
    for name in &names {
        write_fstring(&mut header, name);
        write_u32(&mut header, 0);
    }

    let import_offset = header.len() as i32;
    match &options.import_refs {
        None => {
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
        }
        Some(refs) => {
            for (index, number) in refs {
                write_fname(&mut header, 0);
                write_fname(&mut header, 0);
                write_i32(&mut header, 0);
                write_i32(&mut header, *index);
                write_i32(&mut header, *number);
                write_fname(&mut header, 0);
                write_i32(&mut header, 0);
            }
        }
    }

    let export_offset = header.len() as i32;
    for export in &options.exports {
        write_export(&mut header, *export);
    }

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
    BuiltPackage { bytes: header, name_count_at, export_offset: export_offset as usize }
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
    assert_eq!(summary.imports, Some(vec!["/Script/Engine.StaticMesh (Class)".to_string()]));
    assert_eq!(summary.exports, Some(vec!["/Script/CoreUObject (StaticMesh)".to_string()]));
    let thumbnail = summary.thumbnail.expect("thumbnail present");
    assert_eq!(thumbnail.mime_type, "image/png");
    assert_eq!(thumbnail.bytes, PNG_SIGNATURE);
}

#[test]
fn exports_are_listed_with_their_outer_path_and_class() {
    let options = PackageOptions {
        exports: vec![
            Export { class_index: -2, outer_index: 0, is_asset: true },
            Export { class_index: 0, outer_index: 1, is_asset: false },
        ],
        ..PackageOptions::default()
    };
    let bytes = build_package(&options).bytes;
    let UassetSummaryRead::Ready { summary } = uasset_summary_from_bytes(&bytes) else {
        panic!("expected a ready summary");
    };
    assert_eq!(
        summary.exports,
        Some(vec![
            "/Script/CoreUObject (StaticMesh)".to_string(),
            "/Script/CoreUObject./Script/CoreUObject (Class)".to_string(),
        ])
    );
}

#[test]
fn a_cycle_of_outers_leaves_the_exports_unlisted() {
    let options = PackageOptions {
        exports: vec![Export { class_index: -2, outer_index: 1, is_asset: true }],
        ..PackageOptions::default()
    };
    let bytes = build_package(&options).bytes;
    let UassetSummaryRead::Ready { summary } = uasset_summary_from_bytes(&bytes) else {
        panic!("expected a ready summary");
    };
    assert_eq!(summary.exports, None);
    assert!(summary.imports.is_some());
}

#[test]
fn a_map_is_read_like_an_asset() {
    for path in ["Content/Level.umap", "Content/Mesh.UASSET"] {
        assert!(super::is_uasset_path(path.as_bytes()), "{path}");
    }
    assert!(!super::is_uasset_path(b"Content/Level.uexp"));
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
fn the_class_is_that_of_the_main_asset_not_of_the_first_export() {
    for outer_index in [0, 1] {
        let options = PackageOptions {
            with_thumbnail: false,
            exports: vec![
                Export { class_index: -1, outer_index: 3, is_asset: false },
                Export { class_index: -1, outer_index: 0, is_asset: false },
                Export { class_index: -2, outer_index, is_asset: true },
            ],
            ..PackageOptions::default()
        };
        let bytes = build_package(&options).bytes;
        let UassetSummaryRead::Ready { summary } = uasset_summary_from_bytes(&bytes) else {
            panic!("expected a ready summary");
        };
        assert_eq!(summary.asset_class.as_deref(), Some("StaticMesh"));
    }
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
    assert!(matches!(
        uasset_summary_from_bytes(&bytes),
        UassetSummaryRead::UnsupportedVersion { legacy_file_version: -4, .. }
    ));
}

#[test]
fn legacy_file_version_nine_and_later_ones_are_read_with_and_without_a_thumbnail() {
    for legacy_file_version in [-9, -10] {
        for with_thumbnail in [false, true] {
            let options =
                PackageOptions { legacy_file_version, with_thumbnail, ..PackageOptions::default() };
            let bytes = build_package(&options).bytes;
            let UassetSummaryRead::Ready { summary } = uasset_summary_from_bytes(&bytes) else {
                panic!("version {legacy_file_version} was not read");
            };
            assert_eq!(summary.thumbnail.is_some(), with_thumbnail);
            assert!(summary.asset_class.is_some());
            assert!(!summary.imported_packages.is_empty());
        }
    }
}

#[test]
fn an_unknown_newer_version_that_cannot_be_read_names_its_version_numbers() {
    let options = PackageOptions { legacy_file_version: -10, ..PackageOptions::default() };
    let package = build_package(&options);
    let mut bytes = package.bytes;
    patch_i32(&mut bytes, package.name_count_at, -1);
    assert!(matches!(
        uasset_summary_from_bytes(&bytes),
        UassetSummaryRead::UnsupportedVersion {
            legacy_file_version: -10,
            object_version: OBJECT_VERSION,
            object_version_ue5: OBJECT_VERSION_UE5,
        }
    ));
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
fn shared_name_references_are_bounded_by_total_string_budget() {
    let big_name = "X".repeat(1023);
    let options = PackageOptions {
        with_thumbnail: false,
        exports: Vec::new(),
        names: Some(vec![big_name]),
        import_refs: Some((1..=2000).map(|number| (0, number)).collect()),
        ..PackageOptions::default()
    };
    let bytes = build_package(&options).bytes;
    assert!(bytes.len() < 256 * 1024);
    assert!(matches!(uasset_summary_from_bytes(&bytes), UassetSummaryRead::Malformed));
}

#[test]
fn out_of_range_name_index_is_malformed_not_a_placeholder() {
    let options = PackageOptions {
        with_thumbnail: false,
        exports: Vec::new(),
        import_refs: Some(vec![(0, 0), (99, 0)]),
        ..PackageOptions::default()
    };
    let bytes = build_package(&options).bytes;
    assert!(matches!(uasset_summary_from_bytes(&bytes), UassetSummaryRead::Malformed));
}

#[test]
fn out_of_range_class_indices_keep_the_summary_without_the_export_class() {
    for with_thumbnail in [false, true] {
        let options = PackageOptions { with_thumbnail, ..PackageOptions::default() };
        let package = build_package(&options);
        for class_index in [-3, 2, i32::MIN] {
            let mut bytes = package.bytes.clone();
            patch_i32(&mut bytes, package.export_offset, class_index);
            let UassetSummaryRead::Ready { summary } = uasset_summary_from_bytes(&bytes) else {
                panic!("class index {class_index} lost the summary");
            };
            assert_eq!(summary.asset_class.as_deref(), with_thumbnail.then_some("Blueprint"));
        }
    }
}

#[test]
#[cfg(unix)]
fn working_asset_preview_checks_diff_identity_and_refuses_symlinks() {
    use std::os::unix::fs::MetadataExt;

    let (directory, repo) = test_support::repository();
    let path = directory.path().to_str().unwrap();
    let bytes = build_package(&PackageOptions::default()).bytes;
    let asset = directory.path().join("asset.uasset");
    std::fs::write(&asset, &bytes).unwrap();
    let written = std::fs::metadata(&asset).unwrap();
    let modified = (written.mtime(), written.mtime_nsec());
    let source = shared_types::DiffBlob {
        working: Some(shared_types::WorkingBlob { path: "asset.uasset".into(), modified }),
        oid: Some(git2::Oid::hash_object(git2::ObjectType::Blob, &bytes).unwrap().to_string()),
        bytes: bytes.len() as u64,
        lfs: None,
    };
    assert!(matches!(
        super::read_uasset_summary(path, &source).unwrap(),
        UassetSummaryRead::Ready { .. }
    ));
    let mut changed = bytes.clone();
    changed[0] ^= 1;
    std::fs::write(&asset, &changed).unwrap();
    let later = written.modified().unwrap() + std::time::Duration::from_secs(1);
    std::fs::File::options().write(true).open(&asset).unwrap().set_modified(later).unwrap();
    assert!(matches!(
        super::read_uasset_summary(path, &source),
        Err(shared_errors::Error::WorkingFileStale { .. })
    ));
    std::fs::remove_file(&asset).unwrap();
    let outside = directory.path().join("outside");
    std::fs::write(&outside, &bytes).unwrap();
    std::os::unix::fs::symlink(&outside, &asset).unwrap();
    assert!(matches!(
        super::read_uasset_summary(path, &source).unwrap(),
        UassetSummaryRead::Unavailable { reason: shared_types::UassetAbsence::NotRegularFile }
    ));
    drop(repo);
}

#[test]
fn oversized_added_working_asset_and_git_object_report_too_large() {
    let (directory, repo) = test_support::repository();
    let path = directory.path().to_str().unwrap();
    let bytes = build_package(&PackageOptions::default()).bytes;
    let asset = directory.path().join("added.uasset");
    std::fs::write(&asset, bytes).unwrap();
    let size = super::MAX_UASSET_BLOB_BYTES as u64 + 1;
    std::fs::OpenOptions::new().write(true).open(&asset).unwrap().set_len(size).unwrap();
    let files = crate::get_diff(path, &shared_types::DiffTarget::WorkdirToIndex).unwrap();
    assert_eq!(files.len(), 1);
    let source = files[0].new_blob.as_ref().unwrap();
    assert_eq!(source.working.as_ref().map(|working| working.path.as_str()), Some("added.uasset"));
    assert!(
        matches!(super::read_uasset_summary(path, source).unwrap(), UassetSummaryRead::TooLarge { size: actual } if actual == size)
    );
    let oid = repo.blob(&vec![0; size as usize]).unwrap();
    let source = shared_types::DiffBlob {
        working: None,
        oid: Some(oid.to_string()),
        bytes: size,
        lfs: None,
    };
    assert!(
        matches!(super::read_uasset_summary(path, &source).unwrap(), UassetSummaryRead::TooLarge { size: actual } if actual == size)
    );
}
