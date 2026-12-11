use std::collections::BTreeSet;
use std::io::{Read, Seek, SeekFrom};

use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::{
    Ecosystem, MAX_ADVISORY_ARCHIVE_ENTRY_BYTES, MAX_ADVISORY_BUNDLE_BYTES,
    MAX_DEPENDENCY_PATH_BYTES,
};

use super::{invalid, record::normalize_record, rejected};

pub const MAX_ADVISORY_ARCHIVE_ENTRIES: usize = 500_000;
pub const MAX_ADVISORY_COMPRESSION_RATIO: u64 = 200;
pub const MAX_ADVISORY_TOTAL_UNCOMPRESSED_BYTES: u64 = 4 * 1024 * 1024 * 1024;
pub const MAX_ADVISORY_CENTRAL_DIRECTORY_BYTES: u64 = 32 * 1024 * 1024;
const MAX_REJECTION_SAMPLES: usize = 32;
const MAX_REJECTED_RECORDS_PERMILLE: u64 = 20;
const PERMILLE_DENOMINATOR: u64 = 1_000;
const ZIP_END_BYTES: usize = 22;
const ZIP64_LOCATOR_BYTES: usize = 20;
const ZIP64_LOCATOR_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x06, 0x07];
const ZIP64_LOCATOR_DISK_OFFSET: usize = 4;
const ZIP64_LOCATOR_RECORD_OFFSET: usize = 8;
const ZIP64_LOCATOR_DISKS_OFFSET: usize = 16;
const ZIP64_END_BYTES: usize = 56;
const ZIP64_END_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x06, 0x06];
const ZIP64_END_PAYLOAD_BYTES: u64 = 44;
const ZIP64_END_SIZE_OFFSET: usize = 4;
const ZIP64_END_DISK_OFFSET: usize = 16;
const ZIP64_END_CENTRAL_DISK_OFFSET: usize = 20;
const ZIP64_END_DISK_ENTRIES_OFFSET: usize = 24;
const ZIP64_END_TOTAL_ENTRIES_OFFSET: usize = 32;
const ZIP64_END_CENTRAL_SIZE_OFFSET: usize = 40;
const ZIP64_END_CENTRAL_START_OFFSET: usize = 48;
const ZIP64_SINGLE_DISK: u32 = 1;
const ZIP_MAX_COMMENT_BYTES: usize = u16::MAX as usize;
const ZIP_END_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
const ZIP_DISK_OFFSET: usize = 4;
const ZIP_CENTRAL_DISK_OFFSET: usize = 6;
const ZIP_DISK_ENTRIES_OFFSET: usize = 8;
const ZIP_TOTAL_ENTRIES_OFFSET: usize = 10;
const ZIP_CENTRAL_SIZE_OFFSET: usize = 12;
const ZIP_CENTRAL_START_OFFSET: usize = 16;
const ZIP_COMMENT_LENGTH_OFFSET: usize = 20;
const ZIP_CENTRAL_HEADER_BYTES: usize = 46;
const ZIP_CENTRAL_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x01, 0x02];
const ZIP_NAME_LENGTH_OFFSET: usize = 28;
const ZIP_EXTRA_LENGTH_OFFSET: usize = 30;
const ZIP_ENTRY_COMMENT_LENGTH_OFFSET: usize = 32;
const UNIX_FILE_TYPE_MASK: u32 = 0o170000;
const UNIX_REGULAR_FILE: u32 = 0o100000;
const ZIP_IDENTIFIER: &str = "osv-archive";
const JSON_EXTENSION: &str = ".json";
const READ_OVERFLOW_SENTINEL: u64 = 1;
const _: () = assert!(MAX_ADVISORY_ARCHIVE_ENTRY_BYTES < MAX_ADVISORY_TOTAL_UNCOMPRESSED_BYTES);

#[derive(Debug)]
pub struct ArchiveInspection {
    pub accepted_records: u64,
    pub rejected_records: u64,
    pub rejection_samples: Vec<DependencyInsightsRejection>,
    pub rejected_packages: Vec<shared_types::dependency_insights::RejectedAdvisoryPackage>,
    pub uncompressed_bytes: u64,
}

impl ArchiveInspection {
    pub fn invalid_ratio(&self) -> bool {
        let total = self.accepted_records + self.rejected_records;
        total == 0
            || self.rejected_records * PERMILLE_DENOMINATOR > total * MAX_REJECTED_RECORDS_PERMILLE
    }
}

pub fn inspect_archive<R: Read + Seek>(
    reader: R,
    ecosystem: Ecosystem,
) -> Result<ArchiveInspection> {
    let mut reader = reader;
    let expected_count = preflight(&mut reader)?;
    let mut archive =
        zip::ZipArchive::new(reader).map_err(|error| invalid(ZIP_IDENTIFIER, error))?;
    if archive.len() != expected_count {
        return Err(invalid(ZIP_IDENTIFIER, "central directory entry count mismatch"));
    }
    let mut names = BTreeSet::new();
    let mut inspection = ArchiveInspection {
        accepted_records: 0,
        rejected_records: 0,
        rejection_samples: Vec::new(),
        rejected_packages: Vec::new(),
        uncompressed_bytes: 0,
    };
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| invalid(ZIP_IDENTIFIER, error))?;
        let name = validate_name(entry.name_raw())?;
        if !names.insert(name.clone()) {
            return Err(invalid(&name, "duplicate archive entry"));
        }
        if let Some(mode) = entry.unix_mode() {
            let kind = mode & UNIX_FILE_TYPE_MASK;
            if kind != 0 && kind != UNIX_REGULAR_FILE {
                return Err(rejected(DependencyInsightsRejection::ArchiveEntryPathRejected {
                    entry: name,
                }));
            }
        }
        if !matches!(
            entry.compression(),
            zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated
        ) {
            return Err(invalid(&name, "unsupported compression method"));
        }
        let compressed = entry.compressed_size();
        let declared = entry.size();
        check_entry_size(&name, declared)?;
        check_ratio(&name, declared, compressed)?;
        check_total(inspection.uncompressed_bytes + declared)?;
        let mut bytes = Vec::new();
        entry
            .by_ref()
            .take(MAX_ADVISORY_ARCHIVE_ENTRY_BYTES + READ_OVERFLOW_SENTINEL)
            .read_to_end(&mut bytes)
            .map_err(|error| invalid(&name, error))?;
        let actual = bytes.len() as u64;
        check_entry_size(&name, actual)?;
        check_ratio(&name, actual, compressed)?;
        if actual != declared {
            return Err(invalid(&name, "uncompressed entry length mismatch"));
        }
        inspection.uncompressed_bytes += actual;
        check_total(inspection.uncompressed_bytes)?;
        match normalize_record(&name, &bytes, ecosystem) {
            Ok(_) => inspection.accepted_records += 1,
            Err(Error::DependencyInsights {
                reason: reason @ DependencyInsightsRejection::AdvisoryRecordInvalid { .. },
            }) => {
                inspection.rejected_records += 1;
                let markers = super::record::rejected_packages(&bytes, ecosystem);
                if inspection.rejected_packages.len() + markers.len()
                    > shared_types::dependency_insights::MAX_ADVISORY_REJECTED_PACKAGES
                {
                    return Err(invalid(&name, "rejected package marker count exceeds bound"));
                }
                inspection.rejected_packages.extend(markers);
                if inspection.rejection_samples.len() < MAX_REJECTION_SAMPLES {
                    inspection.rejection_samples.push(reason);
                }
            }
            Err(error) => return Err(error),
        }
    }
    if inspection.accepted_records + inspection.rejected_records == 0 {
        return Err(invalid(ZIP_IDENTIFIER, "empty advisory archive"));
    }
    Ok(inspection)
}

fn check_total(bytes: u64) -> Result<()> {
    if bytes > MAX_ADVISORY_TOTAL_UNCOMPRESSED_BYTES {
        return Err(rejected(DependencyInsightsRejection::BundleOverBudget {
            bytes,
            limit: MAX_ADVISORY_TOTAL_UNCOMPRESSED_BYTES,
        }));
    }
    Ok(())
}

fn check_entry_size(entry: &str, bytes: u64) -> Result<()> {
    if bytes > MAX_ADVISORY_ARCHIVE_ENTRY_BYTES {
        return Err(rejected(DependencyInsightsRejection::ArchiveEntryOverCap {
            entry: entry.to_owned(),
            bytes,
            limit: MAX_ADVISORY_ARCHIVE_ENTRY_BYTES,
        }));
    }
    Ok(())
}

fn check_ratio(entry: &str, bytes: u64, compressed: u64) -> Result<()> {
    let limit = compressed
        .checked_mul(MAX_ADVISORY_COMPRESSION_RATIO)
        .ok_or_else(|| invalid(entry, "compression ratio overflow"))?;
    if bytes > limit {
        return Err(rejected(DependencyInsightsRejection::ArchiveEntryOverCap {
            entry: entry.to_owned(),
            bytes,
            limit,
        }));
    }
    Ok(())
}

fn validate_name(raw: &[u8]) -> Result<String> {
    let name =
        std::str::from_utf8(raw).map_err(|_| invalid(ZIP_IDENTIFIER, "non-UTF8 entry name"))?;
    if name.len() > MAX_DEPENDENCY_PATH_BYTES
        || name.starts_with('/')
        || !name.ends_with(JSON_EXTENSION)
        || name.contains(['\\', '\0', ':', '%'])
        || name.chars().any(char::is_control)
        || name.split('/').any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(rejected(DependencyInsightsRejection::ArchiveEntryPathRejected {
            entry: name.chars().take(MAX_DEPENDENCY_PATH_BYTES).collect(),
        }));
    }
    Ok(name.to_owned())
}

fn classic_matches(classic: u64, sentinel: u64, zip64: u64) -> bool {
    classic == sentinel || classic == zip64
}

fn preflight<R: Read + Seek>(reader: &mut R) -> Result<usize> {
    let length = reader.seek(SeekFrom::End(0)).map_err(|error| invalid(ZIP_IDENTIFIER, error))?;
    if length > MAX_ADVISORY_BUNDLE_BYTES {
        return Err(rejected(DependencyInsightsRejection::BundleOverBudget {
            bytes: length,
            limit: MAX_ADVISORY_BUNDLE_BYTES,
        }));
    }
    let tail_size =
        length.min((ZIP64_LOCATOR_BYTES + ZIP_END_BYTES + ZIP_MAX_COMMENT_BYTES) as u64) as usize;
    reader
        .seek(SeekFrom::End(-(tail_size as i64)))
        .map_err(|error| invalid(ZIP_IDENTIFIER, error))?;
    let mut tail = vec![0; tail_size];
    reader.read_exact(&mut tail).map_err(|error| invalid(ZIP_IDENTIFIER, error))?;
    let end = tail
        .windows(ZIP_END_BYTES)
        .rposition(|window| window.starts_with(&ZIP_END_SIGNATURE))
        .ok_or_else(|| invalid(ZIP_IDENTIFIER, "ZIP end record missing"))?;
    let footer = &tail[end..];
    let word = |offset: usize| u16::from_le_bytes([footer[offset], footer[offset + 1]]);
    let dword = |offset: usize| {
        u32::from_le_bytes([
            footer[offset],
            footer[offset + 1],
            footer[offset + 2],
            footer[offset + 3],
        ]) as u64
    };
    let end_offset = length - tail_size as u64 + end as u64;
    let (count, central_size, central_start) = if end >= ZIP64_LOCATOR_BYTES
        && tail[end - ZIP64_LOCATOR_BYTES..].starts_with(&ZIP64_LOCATOR_SIGNATURE)
    {
        let locator = &tail[end - ZIP64_LOCATOR_BYTES..end];
        let locator_disk = u32::from_le_bytes(
            locator[ZIP64_LOCATOR_DISK_OFFSET..ZIP64_LOCATOR_RECORD_OFFSET]
                .try_into()
                .map_err(|_| invalid(ZIP_IDENTIFIER, "invalid ZIP64 locator"))?,
        );
        let record_offset = u64::from_le_bytes(
            locator[ZIP64_LOCATOR_RECORD_OFFSET..ZIP64_LOCATOR_DISKS_OFFSET]
                .try_into()
                .map_err(|_| invalid(ZIP_IDENTIFIER, "invalid ZIP64 locator"))?,
        );
        let disks = u32::from_le_bytes(
            locator[ZIP64_LOCATOR_DISKS_OFFSET..ZIP64_LOCATOR_BYTES]
                .try_into()
                .map_err(|_| invalid(ZIP_IDENTIFIER, "invalid ZIP64 locator"))?,
        );
        if locator_disk != 0
            || disks != ZIP64_SINGLE_DISK
            || record_offset.checked_add(ZIP64_END_BYTES as u64)
                != Some(end_offset - ZIP64_LOCATOR_BYTES as u64)
        {
            return Err(invalid(ZIP_IDENTIFIER, "invalid ZIP64 locator"));
        }
        reader
            .seek(SeekFrom::Start(record_offset))
            .map_err(|error| invalid(ZIP_IDENTIFIER, error))?;
        let mut record = [0; ZIP64_END_BYTES];
        reader.read_exact(&mut record).map_err(|error| invalid(ZIP_IDENTIFIER, error))?;
        let long = |start: usize| -> Result<u64> {
            Ok(u64::from_le_bytes(
                record[start..start + 8]
                    .try_into()
                    .map_err(|_| invalid(ZIP_IDENTIFIER, "invalid ZIP64 record"))?,
            ))
        };
        let disk = u32::from_le_bytes(
            record[ZIP64_END_DISK_OFFSET..ZIP64_END_CENTRAL_DISK_OFFSET]
                .try_into()
                .map_err(|_| invalid(ZIP_IDENTIFIER, "invalid ZIP64 record"))?,
        );
        let central_disk = u32::from_le_bytes(
            record[ZIP64_END_CENTRAL_DISK_OFFSET..ZIP64_END_DISK_ENTRIES_OFFSET]
                .try_into()
                .map_err(|_| invalid(ZIP_IDENTIFIER, "invalid ZIP64 record"))?,
        );
        let entries_on_disk = long(ZIP64_END_DISK_ENTRIES_OFFSET)?;
        let entries = long(ZIP64_END_TOTAL_ENTRIES_OFFSET)?;
        if !record.starts_with(&ZIP64_END_SIGNATURE)
            || long(ZIP64_END_SIZE_OFFSET)? != ZIP64_END_PAYLOAD_BYTES
            || disk != 0
            || central_disk != 0
            || entries_on_disk != entries
            || !classic_matches(u64::from(word(ZIP_DISK_ENTRIES_OFFSET)), u16::MAX.into(), entries)
            || !classic_matches(u64::from(word(ZIP_TOTAL_ENTRIES_OFFSET)), u16::MAX.into(), entries)
            || !classic_matches(
                dword(ZIP_CENTRAL_SIZE_OFFSET),
                u32::MAX.into(),
                long(ZIP64_END_CENTRAL_SIZE_OFFSET)?,
            )
            || !classic_matches(
                dword(ZIP_CENTRAL_START_OFFSET),
                u32::MAX.into(),
                long(ZIP64_END_CENTRAL_START_OFFSET)?,
            )
        {
            return Err(invalid(ZIP_IDENTIFIER, "invalid ZIP64 directory"));
        }
        (
            usize::try_from(entries)
                .map_err(|_| invalid(ZIP_IDENTIFIER, "ZIP64 entry count overflow"))?,
            long(ZIP64_END_CENTRAL_SIZE_OFFSET)?,
            long(ZIP64_END_CENTRAL_START_OFFSET)?,
        )
    } else {
        (
            usize::from(word(ZIP_TOTAL_ENTRIES_OFFSET)),
            dword(ZIP_CENTRAL_SIZE_OFFSET),
            dword(ZIP_CENTRAL_START_OFFSET),
        )
    };
    let directory_end = central_start
        .checked_add(central_size)
        .ok_or_else(|| invalid(ZIP_IDENTIFIER, "central directory overflow"))?;
    let expected_end = if end >= ZIP64_LOCATOR_BYTES
        && tail[end - ZIP64_LOCATOR_BYTES..].starts_with(&ZIP64_LOCATOR_SIGNATURE)
    {
        end_offset - ZIP64_LOCATOR_BYTES as u64 - ZIP64_END_BYTES as u64
    } else {
        end_offset
    };
    if count == 0
        || count > MAX_ADVISORY_ARCHIVE_ENTRIES
        || word(ZIP_DISK_OFFSET) != 0
        || word(ZIP_CENTRAL_DISK_OFFSET) != 0
        || (count < u16::MAX as usize
            && usize::from(word(ZIP_DISK_ENTRIES_OFFSET)) != count
            && word(ZIP_DISK_ENTRIES_OFFSET) != u16::MAX)
        || central_size > MAX_ADVISORY_CENTRAL_DIRECTORY_BYTES
        || directory_end != expected_end
        || ZIP_END_BYTES + usize::from(word(ZIP_COMMENT_LENGTH_OFFSET)) != footer.len()
    {
        return Err(invalid(
            ZIP_IDENTIFIER,
            "ZIP directory exceeds bounds or uses unsupported layout",
        ));
    }
    reader.seek(SeekFrom::Start(central_start)).map_err(|error| invalid(ZIP_IDENTIFIER, error))?;
    let mut remaining = central_size;
    for _ in 0..count {
        if remaining < ZIP_CENTRAL_HEADER_BYTES as u64 {
            return Err(invalid(ZIP_IDENTIFIER, "truncated central directory"));
        }
        let mut header = [0; ZIP_CENTRAL_HEADER_BYTES];
        reader.read_exact(&mut header).map_err(|error| invalid(ZIP_IDENTIFIER, error))?;
        if !header.starts_with(&ZIP_CENTRAL_SIGNATURE) {
            return Err(invalid(ZIP_IDENTIFIER, "invalid central entry signature"));
        }
        let field = |offset: usize| u16::from_le_bytes([header[offset], header[offset + 1]]) as u64;
        let name_length = field(ZIP_NAME_LENGTH_OFFSET);
        let skipped = field(ZIP_EXTRA_LENGTH_OFFSET) + field(ZIP_ENTRY_COMMENT_LENGTH_OFFSET);
        let entry_bytes = ZIP_CENTRAL_HEADER_BYTES as u64 + name_length + skipped;
        if entry_bytes > remaining || name_length > MAX_DEPENDENCY_PATH_BYTES as u64 {
            return Err(invalid(ZIP_IDENTIFIER, "central entry metadata exceeds bounds"));
        }
        let mut name = vec![0; name_length as usize];
        reader.read_exact(&mut name).map_err(|error| invalid(ZIP_IDENTIFIER, error))?;
        validate_name(&name)?;
        reader
            .seek(SeekFrom::Current(skipped as i64))
            .map_err(|error| invalid(ZIP_IDENTIFIER, error))?;
        remaining -= entry_bytes;
    }
    if remaining != 0 {
        return Err(invalid(ZIP_IDENTIFIER, "central entry population mismatch"));
    }
    reader.rewind().map_err(|error| invalid(ZIP_IDENTIFIER, error))?;
    Ok(count)
}

pub struct AdvisoryPackages<R: Read + Seek> {
    archive: zip::ZipArchive<R>,
    ecosystem: Ecosystem,
    index: usize,
    pending: std::vec::IntoIter<shared_types::dependency_insights::AdvisoryPackage>,
    failed: bool,
}

impl<R: Read + Seek> AdvisoryPackages<R> {
    pub(super) fn verified(mut reader: R, ecosystem: Ecosystem) -> Result<Self> {
        let inspection = inspect_archive(&mut reader, ecosystem)?;
        if inspection.invalid_ratio() {
            return Err(invalid(ZIP_IDENTIFIER, "invalid records prevent corpus publication"));
        }
        let archive =
            zip::ZipArchive::new(reader).map_err(|error| invalid(ZIP_IDENTIFIER, error))?;
        Ok(Self { archive, ecosystem, index: 0, pending: Vec::new().into_iter(), failed: false })
    }

    fn read_next(&mut self) -> Result<()> {
        let mut entry =
            self.archive.by_index(self.index).map_err(|error| invalid(ZIP_IDENTIFIER, error))?;
        self.index += 1;
        let name = validate_name(entry.name_raw())?;
        let mut bytes = Vec::new();
        entry
            .by_ref()
            .take(MAX_ADVISORY_ARCHIVE_ENTRY_BYTES + READ_OVERFLOW_SENTINEL)
            .read_to_end(&mut bytes)
            .map_err(|error| invalid(&name, error))?;
        check_entry_size(&name, bytes.len() as u64)?;
        self.pending = match super::record::normalize_record(&name, &bytes, self.ecosystem) {
            Ok(packages) => packages.into_iter(),
            Err(Error::DependencyInsights {
                reason: DependencyInsightsRejection::AdvisoryRecordInvalid { .. },
            }) => Vec::new().into_iter(),
            Err(error) => return Err(error),
        };
        Ok(())
    }
}

impl<R: Read + Seek> Iterator for AdvisoryPackages<R> {
    type Item = Result<shared_types::dependency_insights::AdvisoryPackage>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        loop {
            if let Some(package) = self.pending.next() {
                return Some(Ok(package));
            }
            if self.index == self.archive.len() {
                return None;
            }
            if let Err(error) = self.read_next() {
                self.failed = true;
                return Some(Err(error));
            }
        }
    }
}
