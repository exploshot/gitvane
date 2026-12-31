use std::collections::BTreeSet;
use std::time::{SystemTime, UNIX_EPOCH};

use git2::{ErrorCode, ObjectType};
use shared_errors::Error;
use shared_types::{
    BlobRefusal, DiffBlob, UassetAbsence, UassetPackageSummary, UassetSummaryRead, UassetThumbnail,
    WorkingBlob, WorkingFileUnavailable,
};

use crate::repository::{git_err, open_repository};
use crate::validation::validated_oid;

pub const MAX_UASSET_BLOB_BYTES: usize = 16 * 1024 * 1024;

const UASSET_MAGIC: u32 = 0x9E2A_83C1;
const NEWEST_KNOWN_LEGACY_FILE_VERSION: i32 = -9;
const NEWEST_KNOWN_OBJECT_VERSION: i32 = 522;
const NEWEST_KNOWN_OBJECT_VERSION_UE5: i32 = 1018;
const MAX_SUPPORTED_LEGACY_FILE_VERSION: i32 = -6;
const PKG_COOKED: u32 = 0x0000_0200;
const PKG_FILTER_EDITOR_ONLY: u32 = 0x8000_0000;

const OBJECT_VERSION_NAME_HASHES_SERIALIZED: i32 = 504;
const MIN_SUPPORTED_OBJECT_VERSION: i32 = OBJECT_VERSION_NAME_HASHES_SERIALIZED;
const OBJECT_VERSION_PRELOAD_DEPENDENCIES: i32 = 507;
const OBJECT_VERSION_EXPORT_TEMPLATE_INDEX: i32 = 508;
const OBJECT_VERSION_ADDED_SEARCHABLE_NAMES: i32 = 510;
const OBJECT_VERSION_64BIT_EXPORT_SIZES: i32 = 511;
const OBJECT_VERSION_ADDED_PACKAGE_SUMMARY_LOCALIZATION_ID: i32 = 516;
const OBJECT_VERSION_ADDED_PACKAGE_OWNER: i32 = 518;
const OBJECT_VERSION_NON_OUTER_PACKAGE_IMPORT: i32 = 520;

const OBJECT_VERSION_UE5_REMOVE_EXPORT_PACKAGE_GUID: i32 = 1005;
const OBJECT_VERSION_UE5_TRACK_INHERITED_EXPORTS: i32 = 1006;
const OBJECT_VERSION_UE5_ADD_SOFTOBJECTPATH_LIST: i32 = 1008;
const OBJECT_VERSION_UE5_SCRIPT_SERIALIZATION_OFFSETS: i32 = 1010;
const OBJECT_VERSION_UE5_OPTIONAL_RESOURCES: i32 = 1003;
const OBJECT_VERSION_UE5_METADATA_SERIALIZATION_OFFSET: i32 = 1014;
const OBJECT_VERSION_UE5_VERSE_CELLS: i32 = 1015;
const OBJECT_VERSION_UE5_PACKAGE_SAVED_HASH: i32 = 1016;
const OBJECT_VERSION_UE5_IMPORT_TYPE_HIERARCHIES: i32 = 1018;

const MAX_NAME_COUNT: i32 = 131_072;
const MAX_IMPORT_COUNT: i32 = 65_536;
const MAX_CUSTOM_VERSION_COUNT: i32 = 4_096;
const MAX_GENERATION_COUNT: i32 = 1_024;
const MAX_FSTRING_UNITS: i32 = 32_768;
const MAX_NAME_FSTRING_UNITS: i32 = 1_024;
const MAX_THUMBNAIL_BYTES: i32 = 1024 * 1024;
const MAX_SUMMARY_STRING_BYTES: usize = 1024 * 1024;
const MAX_LISTED_OBJECTS: usize = 4_096;
const MAX_OUTER_DEPTH: usize = 16;
const ROOT_CLASS_NAME: &str = "Class";
const CUSTOM_VERSION_ENTRY_BYTES: usize = 20;
const SAVED_HASH_BYTES: usize = 20;
const GUID_BYTES: usize = 16;
const EXPORT_SIZES_32BIT_BYTES: usize = 8;
const EXPORT_SIZES_64BIT_BYTES: usize = 16;
const EXPORT_LOAD_FLAG_BYTES: usize = 12;
const EXPORT_PRELOAD_BYTES: usize = 20;
const EXPORT_SCRIPT_OFFSET_BYTES: usize = 16;

const UASSET_READ_OPERATION: &str = "uasset_summary_read";
const UASSET_HEADER_OPERATION: &str = "uasset_summary_header";
const UASSET_OBJECT_TYPE_REASON: &str = "uasset preview object must be a blob";

struct Cursor<'a> {
    bytes: &'a [u8],
    position: usize,
}

#[derive(Clone, Copy)]
struct NameRef {
    index: i32,
    number: i32,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    fn seek(&mut self, position: usize) -> Option<()> {
        if position > self.bytes.len() {
            return None;
        }
        self.position = position;
        Some(())
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.position.checked_add(len)?;
        let slice = self.bytes.get(self.position..end)?;
        self.position = end;
        Some(slice)
    }

    fn read_array<const N: usize>(&mut self) -> Option<[u8; N]> {
        let slice = self.take(N)?;
        slice.try_into().ok()
    }

    fn read_u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.read_array()?))
    }

    fn read_u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.read_array()?))
    }

    fn read_i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.read_array()?))
    }

    fn read_fstring(&mut self, max_units: i32) -> Option<String> {
        let length = self.read_i32()?;
        if length == 0 {
            return Some(String::new());
        }
        if !(-max_units..=max_units).contains(&length) {
            return None;
        }
        if length > 0 {
            let total = usize::try_from(length).ok()?;
            let bytes = self.take(total)?;
            let body = bytes.get(..total.checked_sub(1)?)?;
            Some(String::from_utf8_lossy(body).into_owned())
        } else {
            let units = usize::try_from(length.checked_neg()?).ok()?;
            let bytes = self.take(units.checked_mul(2)?)?;
            let kept = units.checked_sub(1)?;
            let code_units: Vec<u16> = bytes
                .as_chunks()
                .0
                .iter()
                .take(kept)
                .map(|unit| u16::from_le_bytes(*unit))
                .collect();
            Some(String::from_utf16_lossy(&code_units))
        }
    }

    fn read_fname_ref(&mut self) -> Option<NameRef> {
        Some(NameRef { index: self.read_i32()?, number: self.read_i32()? })
    }

    fn skip_fname(&mut self) -> Option<()> {
        self.read_i32()?;
        self.read_i32()?;
        Some(())
    }
}

fn resolve_name(reference: NameRef, names: &[String], budget: &mut usize) -> Option<String> {
    let position = usize::try_from(reference.index).ok()?;
    let base = names.get(position)?;
    let resolved = if reference.number > 0 {
        format!("{base}_{}", reference.number - 1)
    } else {
        base.clone()
    };
    *budget = budget.checked_sub(resolved.len())?;
    Some(resolved)
}

struct ImportEntry {
    class_name: NameRef,
    object_name: NameRef,
    outer_index: i32,
}

#[derive(Clone, Copy)]
struct Versions {
    legacy_file: i32,
    object: i32,
    object_ue5: i32,
}

impl Versions {
    fn read(cursor: &mut Cursor<'_>) -> Option<Self> {
        let legacy_file = cursor.read_i32()?;
        cursor.read_i32()?;
        let object = cursor.read_i32()?;
        let object_ue5 =
            if legacy_file <= -8 && object > 0 { cursor.read_i32()?.max(0) } else { 0 };
        Some(Self { legacy_file, object, object_ue5 })
    }

    fn newer_than_known(self) -> bool {
        self.legacy_file < NEWEST_KNOWN_LEGACY_FILE_VERSION
            || self.object > NEWEST_KNOWN_OBJECT_VERSION
            || self.object_ue5 > NEWEST_KNOWN_OBJECT_VERSION_UE5
    }

    fn unsupported(self) -> UassetSummaryRead {
        UassetSummaryRead::UnsupportedVersion {
            legacy_file_version: self.legacy_file,
            object_version: self.object,
            object_version_ue5: self.object_ue5,
        }
    }
}

pub(crate) fn uasset_summary_from_bytes(bytes: &[u8]) -> UassetSummaryRead {
    match parse_summary(bytes) {
        Some(outcome) => outcome,
        None => {
            let mut cursor = Cursor::new(bytes);
            match cursor.read_u32().and_then(|_| Versions::read(&mut cursor)) {
                Some(versions) if versions.newer_than_known() => versions.unsupported(),
                _ => UassetSummaryRead::Malformed,
            }
        }
    }
}

fn parse_summary(bytes: &[u8]) -> Option<UassetSummaryRead> {
    let mut cursor = Cursor::new(bytes);
    if cursor.read_u32()? != UASSET_MAGIC {
        return Some(UassetSummaryRead::NotAPackage);
    }
    let versions = Versions::read(&mut cursor)?;
    if versions.legacy_file > MAX_SUPPORTED_LEGACY_FILE_VERSION {
        return Some(versions.unsupported());
    }
    let object_version = versions.object;
    if object_version <= 0 {
        return Some(UassetSummaryRead::Unversioned);
    }
    if object_version < MIN_SUPPORTED_OBJECT_VERSION {
        return Some(versions.unsupported());
    }
    let object_version_ue5 = versions.object_ue5;
    cursor.read_i32()?;
    if object_version_ue5 >= OBJECT_VERSION_UE5_PACKAGE_SAVED_HASH {
        cursor.take(SAVED_HASH_BYTES)?;
        cursor.read_i32()?;
    }
    let custom_version_count = cursor.read_i32()?;
    if !(0..=MAX_CUSTOM_VERSION_COUNT).contains(&custom_version_count) {
        return None;
    }
    for _ in 0..custom_version_count {
        cursor.take(CUSTOM_VERSION_ENTRY_BYTES)?;
    }
    if object_version_ue5 < OBJECT_VERSION_UE5_PACKAGE_SAVED_HASH {
        cursor.read_i32()?;
    }
    cursor.read_fstring(MAX_FSTRING_UNITS)?;
    let package_flags = cursor.read_u32()?;
    if package_flags & PKG_COOKED != 0 {
        return Some(UassetSummaryRead::Cooked);
    }
    let filter_editor_only = package_flags & PKG_FILTER_EDITOR_ONLY != 0;
    let name_count = cursor.read_i32()?;
    let name_offset = cursor.read_i32()?;
    if !(0..=MAX_NAME_COUNT).contains(&name_count) || name_offset < 0 {
        return None;
    }
    if object_version_ue5 >= OBJECT_VERSION_UE5_ADD_SOFTOBJECTPATH_LIST {
        cursor.read_i32()?;
        cursor.read_i32()?;
    }
    if !filter_editor_only && object_version >= OBJECT_VERSION_ADDED_PACKAGE_SUMMARY_LOCALIZATION_ID
    {
        cursor.read_fstring(MAX_FSTRING_UNITS)?;
    }
    cursor.read_i32()?;
    cursor.read_i32()?;
    let export_count = cursor.read_i32()?;
    let export_offset = cursor.read_i32()?;
    let import_count = cursor.read_i32()?;
    let import_offset = cursor.read_i32()?;
    if export_count < 0
        || export_offset < 0
        || !(0..=MAX_IMPORT_COUNT).contains(&import_count)
        || import_offset < 0
    {
        return None;
    }
    if object_version_ue5 >= OBJECT_VERSION_UE5_VERSE_CELLS {
        cursor.read_i32()?;
        cursor.read_i32()?;
        cursor.read_i32()?;
        cursor.read_i32()?;
    }
    if object_version_ue5 >= OBJECT_VERSION_UE5_METADATA_SERIALIZATION_OFFSET {
        cursor.read_i32()?;
    }
    cursor.read_i32()?;
    cursor.read_i32()?;
    cursor.read_i32()?;
    if object_version >= OBJECT_VERSION_ADDED_SEARCHABLE_NAMES {
        cursor.read_i32()?;
    }
    let thumbnail_table_offset = cursor.read_i32()?;
    if object_version_ue5 >= OBJECT_VERSION_UE5_IMPORT_TYPE_HIERARCHIES {
        cursor.read_i32()?;
        cursor.read_i32()?;
    }
    if object_version_ue5 < OBJECT_VERSION_UE5_PACKAGE_SAVED_HASH {
        cursor.take(GUID_BYTES)?;
    }
    if !filter_editor_only {
        if object_version >= OBJECT_VERSION_ADDED_PACKAGE_OWNER {
            cursor.take(GUID_BYTES)?;
        }
        if (OBJECT_VERSION_ADDED_PACKAGE_OWNER..OBJECT_VERSION_NON_OUTER_PACKAGE_IMPORT)
            .contains(&object_version)
        {
            cursor.take(GUID_BYTES)?;
        }
    }
    let generation_count = cursor.read_i32()?;
    if !(0..=MAX_GENERATION_COUNT).contains(&generation_count) {
        return None;
    }
    for _ in 0..generation_count {
        cursor.read_i32()?;
        cursor.read_i32()?;
    }
    let major = cursor.read_u16()?;
    let minor = cursor.read_u16()?;
    let patch = cursor.read_u16()?;
    cursor.read_u32()?;
    cursor.read_fstring(MAX_FSTRING_UNITS)?;
    let engine_version = format!("{major}.{minor}.{patch}");

    let name_table = read_name_table(
        bytes,
        usize::try_from(name_offset).ok()?,
        usize::try_from(name_count).ok()?,
    )?;
    let imports = read_import_table(
        bytes,
        usize::try_from(import_offset).ok()?,
        usize::try_from(import_count).ok()?,
        object_version,
        object_version_ue5,
        filter_editor_only,
    )?;
    let mut budget = MAX_SUMMARY_STRING_BYTES;
    let mut imported_packages = BTreeSet::new();
    for entry in imports.iter().filter(|entry| entry.outer_index == 0) {
        imported_packages.insert(resolve_name(entry.object_name, &name_table, &mut budget)?);
    }
    let imported_packages = imported_packages.into_iter().collect::<Vec<_>>();
    let (thumbnail_class, thumbnail) = read_thumbnail(bytes, thumbnail_table_offset)?;
    let export_class = resolve_export_class(
        bytes,
        usize::try_from(export_offset).ok()?,
        export_count,
        versions,
        &imports,
        &name_table,
        &mut budget,
    )
    .flatten();
    let asset_class = thumbnail_class.or(export_class);
    let export_entries = usize::try_from(export_count)
        .ok()
        .zip(usize::try_from(export_offset).ok())
        .and_then(|(count, offset)| read_export_list(bytes, offset, count, versions));
    let tables =
        Tables { imports: &imports, exports: export_entries.as_deref(), names: &name_table };
    let imported_objects = tables.imported_objects();
    let exported_objects = tables.exported_objects();

    Some(UassetSummaryRead::Ready {
        summary: UassetPackageSummary {
            asset_class,
            engine_version,
            imported_packages,
            imports: imported_objects,
            exports: exported_objects,
            thumbnail,
        },
    })
}

fn read_name_table(bytes: &[u8], name_offset: usize, name_count: usize) -> Option<Vec<String>> {
    let mut cursor = Cursor::new(bytes);
    cursor.seek(name_offset)?;
    let mut names = Vec::with_capacity(name_count.min(4096));
    for _ in 0..name_count {
        let name = cursor.read_fstring(MAX_NAME_FSTRING_UNITS)?;
        if !name.is_empty() {
            cursor.read_u32()?;
        }
        names.push(name);
    }
    Some(names)
}

fn read_import_table(
    bytes: &[u8],
    import_offset: usize,
    import_count: usize,
    object_version: i32,
    object_version_ue5: i32,
    filter_editor_only: bool,
) -> Option<Vec<ImportEntry>> {
    let mut cursor = Cursor::new(bytes);
    cursor.seek(import_offset)?;
    let mut imports = Vec::with_capacity(import_count.min(4096));
    for _ in 0..import_count {
        cursor.skip_fname()?;
        let class_name = cursor.read_fname_ref()?;
        let outer_index = cursor.read_i32()?;
        let object_name = cursor.read_fname_ref()?;
        if object_version >= OBJECT_VERSION_NON_OUTER_PACKAGE_IMPORT && !filter_editor_only {
            cursor.skip_fname()?;
        }
        if object_version_ue5 >= OBJECT_VERSION_UE5_OPTIONAL_RESOURCES {
            cursor.read_i32()?;
        }
        imports.push(ImportEntry { class_name, object_name, outer_index });
    }
    Some(imports)
}

struct ExportEntry {
    class_index: i32,
    outer_index: i32,
    object_name: NameRef,
    is_asset: bool,
}

fn read_export_entry(cursor: &mut Cursor<'_>, versions: Versions) -> Option<ExportEntry> {
    let class_index = cursor.read_i32()?;
    cursor.read_i32()?;
    if versions.object >= OBJECT_VERSION_EXPORT_TEMPLATE_INDEX {
        cursor.read_i32()?;
    }
    let outer_index = cursor.read_i32()?;
    let object_name = cursor.read_fname_ref()?;
    cursor.read_u32()?;
    cursor.take(if versions.object >= OBJECT_VERSION_64BIT_EXPORT_SIZES {
        EXPORT_SIZES_64BIT_BYTES
    } else {
        EXPORT_SIZES_32BIT_BYTES
    })?;
    cursor.take(EXPORT_LOAD_FLAG_BYTES)?;
    if versions.object_ue5 < OBJECT_VERSION_UE5_REMOVE_EXPORT_PACKAGE_GUID {
        cursor.take(GUID_BYTES)?;
    }
    if versions.object_ue5 >= OBJECT_VERSION_UE5_TRACK_INHERITED_EXPORTS {
        cursor.read_i32()?;
    }
    cursor.read_u32()?;
    cursor.read_i32()?;
    let is_asset = cursor.read_i32()? != 0;
    if versions.object_ue5 >= OBJECT_VERSION_UE5_OPTIONAL_RESOURCES {
        cursor.read_i32()?;
    }
    if versions.object >= OBJECT_VERSION_PRELOAD_DEPENDENCIES {
        cursor.take(EXPORT_PRELOAD_BYTES)?;
    }
    if versions.object_ue5 >= OBJECT_VERSION_UE5_SCRIPT_SERIALIZATION_OFFSETS {
        cursor.take(EXPORT_SCRIPT_OFFSET_BYTES)?;
    }
    Some(ExportEntry { class_index, outer_index, object_name, is_asset })
}

fn resolve_export_class(
    bytes: &[u8],
    export_offset: usize,
    export_count: i32,
    versions: Versions,
    imports: &[ImportEntry],
    names: &[String],
    budget: &mut usize,
) -> Option<Option<String>> {
    let mut cursor = Cursor::new(bytes);
    cursor.seek(export_offset)?;
    let mut main_class = None;
    for _ in 0..export_count {
        let export = read_export_entry(&mut cursor, versions)?;
        if export.is_asset {
            main_class = Some(export.class_index);
            break;
        }
        if export.outer_index == 0 {
            main_class.get_or_insert(export.class_index);
        }
    }
    let Some(class_index) = main_class else {
        return Some(None);
    };
    if class_index >= 0 {
        return (class_index <= export_count).then_some(None);
    }
    let import_index = usize::try_from(class_index.checked_neg()?.checked_sub(1)?).ok()?;
    Some(Some(resolve_name(imports.get(import_index)?.object_name, names, budget)?))
}

fn read_export_list(
    bytes: &[u8],
    export_offset: usize,
    export_count: usize,
    versions: Versions,
) -> Option<Vec<ExportEntry>> {
    if export_count > MAX_LISTED_OBJECTS {
        return None;
    }
    let mut cursor = Cursor::new(bytes);
    cursor.seek(export_offset)?;
    (0..export_count).map(|_| read_export_entry(&mut cursor, versions)).collect()
}

struct Tables<'a> {
    imports: &'a [ImportEntry],
    exports: Option<&'a [ExportEntry]>,
    names: &'a [String],
}

enum ObjectRef<'a> {
    Import(&'a ImportEntry),
    Export(&'a ExportEntry),
}

impl<'a> Tables<'a> {
    fn object(&self, index: i32) -> Option<ObjectRef<'a>> {
        let position = usize::try_from(index.checked_abs()?.checked_sub(1)?).ok()?;
        if index < 0 {
            self.imports.get(position).map(ObjectRef::Import)
        } else {
            self.exports?.get(position).map(ObjectRef::Export)
        }
    }

    fn path(&self, name: NameRef, outer_index: i32, budget: &mut usize) -> Option<String> {
        let mut parts = vec![resolve_name(name, self.names, budget)?];
        let mut outer = outer_index;
        while outer != 0 {
            if parts.len() >= MAX_OUTER_DEPTH {
                return None;
            }
            let (name, next) = match self.object(outer)? {
                ObjectRef::Import(entry) => (entry.object_name, entry.outer_index),
                ObjectRef::Export(entry) => (entry.object_name, entry.outer_index),
            };
            parts.push(resolve_name(name, self.names, budget)?);
            outer = next;
        }
        parts.reverse();
        Some(parts.join("."))
    }

    fn class_of(&self, export: &ExportEntry, budget: &mut usize) -> Option<String> {
        if export.class_index == 0 {
            return Some(ROOT_CLASS_NAME.to_string());
        }
        let name = match self.object(export.class_index)? {
            ObjectRef::Import(entry) => entry.object_name,
            ObjectRef::Export(entry) => entry.object_name,
        };
        resolve_name(name, self.names, budget)
    }

    fn imported_objects(&self) -> Option<Vec<String>> {
        let objects = self.imports.iter().filter(|entry| entry.outer_index != 0);
        if objects.clone().count() > MAX_LISTED_OBJECTS {
            return None;
        }
        let mut budget = MAX_SUMMARY_STRING_BYTES;
        let labels = objects.map(|entry| {
            let path = self.path(entry.object_name, entry.outer_index, &mut budget)?;
            let class = resolve_name(entry.class_name, self.names, &mut budget)?;
            Some(format!("{path} ({class})"))
        });
        Some(labels.collect::<Option<BTreeSet<_>>>()?.into_iter().collect())
    }

    fn exported_objects(&self) -> Option<Vec<String>> {
        let mut budget = MAX_SUMMARY_STRING_BYTES;
        let labels = self.exports?.iter().map(|entry| {
            let path = self.path(entry.object_name, entry.outer_index, &mut budget)?;
            let class = self.class_of(entry, &mut budget)?;
            Some(format!("{path} ({class})"))
        });
        Some(labels.collect::<Option<BTreeSet<_>>>()?.into_iter().collect())
    }
}

fn read_thumbnail(
    bytes: &[u8],
    thumbnail_table_offset: i32,
) -> Option<(Option<String>, Option<UassetThumbnail>)> {
    if thumbnail_table_offset < 0 {
        return None;
    }
    if thumbnail_table_offset == 0 {
        return Some((None, None));
    }
    let mut table_cursor = Cursor::new(bytes);
    table_cursor.seek(usize::try_from(thumbnail_table_offset).ok()?)?;
    let count = table_cursor.read_i32()?;
    if count < 0 {
        return None;
    }
    if count == 0 {
        return Some((None, None));
    }
    let class = table_cursor.read_fstring(MAX_FSTRING_UNITS)?;
    table_cursor.read_fstring(MAX_FSTRING_UNITS)?;
    let file_offset = table_cursor.read_i32()?;
    if file_offset < 0 {
        return None;
    }
    let mut thumbnail_cursor = Cursor::new(bytes);
    thumbnail_cursor.seek(usize::try_from(file_offset).ok()?)?;
    thumbnail_cursor.read_i32()?;
    let height = thumbnail_cursor.read_i32()?;
    let data_size = thumbnail_cursor.read_i32()?;
    if !(0..=MAX_THUMBNAIL_BYTES).contains(&data_size) {
        return None;
    }
    if data_size == 0 {
        return Some((Some(class), None));
    }
    let data = thumbnail_cursor.take(usize::try_from(data_size).ok()?)?;
    let mime_type = if height < 0 { "image/jpeg" } else { "image/png" }.to_string();
    Some((Some(class), Some(UassetThumbnail { mime_type, bytes: data.to_vec() })))
}

pub fn is_uasset_path(path: &[u8]) -> bool {
    crate::image_blob::path_has_extension(path, &[b"uasset", b"umap"])
}

fn absence(reason: WorkingFileUnavailable) -> UassetAbsence {
    match reason {
        WorkingFileUnavailable::Missing => UassetAbsence::Missing,
        WorkingFileUnavailable::NotRegularFile => UassetAbsence::NotRegularFile,
        WorkingFileUnavailable::Binary
        | WorkingFileUnavailable::NotUtf8
        | WorkingFileUnavailable::TooLarge
        | WorkingFileUnavailable::UnsupportedPlatform => UassetAbsence::Unreadable,
    }
}

fn since_epoch(moment: SystemTime) -> Option<(i64, i64)> {
    let elapsed = moment.duration_since(UNIX_EPOCH).ok()?;
    Some((i64::try_from(elapsed.as_secs()).ok()?, i64::from(elapsed.subsec_nanos())))
}

const TABLE_LFS_ABSENT_REASON: &str = "the Git LFS content of this file is not on this computer";
const TABLE_LFS_DAMAGED_REASON: &str = "the Git LFS object of this file is damaged";

pub(crate) enum BlobContent {
    Bytes(Vec<u8>),
    Refused(BlobRefusal),
}

fn refusal_read(refusal: BlobRefusal) -> UassetSummaryRead {
    match refusal {
        BlobRefusal::TooLarge { size } => UassetSummaryRead::TooLarge { size },
        BlobRefusal::Unavailable { reason } => UassetSummaryRead::Unavailable { reason },
        BlobRefusal::LfsNotDownloaded { size } => UassetSummaryRead::LfsNotDownloaded { size },
        BlobRefusal::LfsDamaged { size } => UassetSummaryRead::LfsDamaged { size },
    }
}

pub(crate) fn blob_content(
    repo_path: &str,
    source: &DiffBlob,
    limit: usize,
) -> Result<BlobContent, Error> {
    let repo = open_repository(repo_path)?;
    let refused = |read| Ok(BlobContent::Refused(read));
    let absent = |reason| refused(BlobRefusal::Unavailable { reason });
    let raw = if let Some(WorkingBlob { path, modified }) = &source.working {
        match crate::working_file::inspect_working_blob_at(
            &crate::working_file::working_root(&repo)?,
            path,
            limit,
        )? {
            crate::working_file::WorkingImageInspection::Ready(inspection) => {
                if inspection.bytes.len() as u64 != source.bytes
                    || since_epoch(inspection.modified) != Some(*modified)
                {
                    return Err(Error::WorkingFileStale { path: path.clone() });
                }
                inspection.bytes
            }
            crate::working_file::WorkingImageInspection::TooLarge { size } => {
                return refused(BlobRefusal::TooLarge { size });
            }
            crate::working_file::WorkingImageInspection::Unavailable(reason) => {
                return absent(absence(reason));
            }
        }
    } else {
        let Some(oid) = &source.oid else {
            return absent(UassetAbsence::ObjectMissing);
        };
        let oid = validated_oid(oid)?;
        let odb = repo.odb().map_err(|error| git_err(UASSET_READ_OPERATION, error))?;
        let (size, kind) = match odb.read_header(oid) {
            Ok(header) => header,
            Err(error) if error.code() == ErrorCode::NotFound => {
                return absent(UassetAbsence::ObjectMissing);
            }
            Err(error) => return Err(git_err(UASSET_HEADER_OPERATION, error)),
        };
        if kind != ObjectType::Blob {
            return Err(Error::Validation { reason: UASSET_OBJECT_TYPE_REASON.to_string() });
        }
        if size > limit {
            return refused(BlobRefusal::TooLarge { size: size as u64 });
        }
        let blob = repo.find_blob(oid).map_err(|error| git_err(UASSET_READ_OPERATION, error))?;
        blob.content().to_vec()
    };
    match crate::lfs_pointer::resolve_pointer_content(&repo, &raw, limit)? {
        crate::lfs_pointer::PointerContent::NotAPointer => Ok(BlobContent::Bytes(raw)),
        crate::lfs_pointer::PointerContent::Found { bytes, .. } => Ok(BlobContent::Bytes(bytes)),
        crate::lfs_pointer::PointerContent::NotOnComputer { size } => {
            refused(BlobRefusal::LfsNotDownloaded { size })
        }
        crate::lfs_pointer::PointerContent::Damaged { size } => {
            refused(BlobRefusal::LfsDamaged { size })
        }
        crate::lfs_pointer::PointerContent::TooLarge { size } => {
            refused(BlobRefusal::TooLarge { size })
        }
    }
}

pub fn read_uasset_summary(repo_path: &str, source: &DiffBlob) -> Result<UassetSummaryRead, Error> {
    Ok(match blob_content(repo_path, source, MAX_UASSET_BLOB_BYTES)? {
        BlobContent::Bytes(bytes) => uasset_summary_from_bytes(&bytes),
        BlobContent::Refused(refusal) => refusal_read(refusal),
    })
}

pub fn read_table_blob(repo_path: &str, source: &DiffBlob) -> Result<Option<String>, Error> {
    let refused = |reason: &str| Err(Error::Validation { reason: reason.to_string() });
    match blob_content(repo_path, source, crate::text_table::MAX_TEXT_TABLE_BYTES)? {
        BlobContent::Bytes(bytes) => Ok(String::from_utf8(bytes).ok()),
        BlobContent::Refused(BlobRefusal::LfsNotDownloaded { .. }) => {
            refused(TABLE_LFS_ABSENT_REASON)
        }
        BlobContent::Refused(BlobRefusal::LfsDamaged { .. }) => refused(TABLE_LFS_DAMAGED_REASON),
        BlobContent::Refused(_) => Ok(None),
    }
}

#[cfg(test)]
#[path = "../tests/unit/uasset.rs"]
mod uasset_tests;
