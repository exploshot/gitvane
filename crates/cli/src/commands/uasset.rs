use std::fs::File;
use std::io::Write;
use std::path::Path;

use git_engine::is_uasset_path;
use serde::Serialize;
use shared_errors::Error;
use shared_types::{
    DiffBlob, DiffFile, DiffTarget, UassetAbsence, UassetPackageSummary, UassetSummaryRead,
    UassetThumbnail, names_missing_from,
};
use workspace_runtime::reads::ReadOperation;

use crate::copy;
use crate::reply::{Failure, expect_read};
use crate::target::Target;
use crate::views::sanitize;

const COMMAND: &str = "uasset";
const WRITE_OPERATION: &str = "write_uasset_thumbnail";

type Names = fn(&UassetPackageSummary) -> Option<&[String]>;

fn lists() -> [(&'static str, texts::Text, Names); 3] {
    [
        ("dependencies", copy::COMMON_DEPENDENCIES, |summary| Some(&summary.imported_packages)),
        ("imports", copy::COMMON_IMPORTS, |summary| summary.imports.as_deref()),
        ("exports", copy::COMMON_EXPORTS, |summary| summary.exports.as_deref()),
    ]
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Thumbnail {
    mime_type: String,
    bytes: usize,
}

#[derive(Serialize)]
pub(crate) struct Side {
    #[serde(flatten)]
    read: UassetSummaryRead,
    thumbnail: Option<Thumbnail>,
}

#[derive(Serialize)]
pub(crate) struct ListChange {
    list: &'static str,
    added: Vec<String>,
    removed: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct Comparison {
    path: String,
    before: Option<Side>,
    after: Option<Side>,
    changes: Vec<ListChange>,
}

fn side(mut read: UassetSummaryRead) -> (Side, Option<UassetThumbnail>) {
    let thumbnail = match &mut read {
        UassetSummaryRead::Ready { summary } => summary.thumbnail.take(),
        _ => None,
    };
    let described = thumbnail.as_ref().map(|thumbnail| Thumbnail {
        mime_type: thumbnail.mime_type.clone(),
        bytes: thumbnail.bytes.len(),
    });
    (Side { read, thumbnail: described }, thumbnail)
}

async fn summary(target: &Target, source: DiffBlob) -> Result<UassetSummaryRead, Failure> {
    let read = target.read(ReadOperation::UassetSummary { source }).await?;
    expect_read!(read, UassetSummary(read), COMMAND);
    Ok(read)
}

pub(crate) async fn at_revision(
    target: &Target,
    sha: &str,
    path: &str,
) -> Result<Option<(Side, Option<UassetThumbnail>)>, Failure> {
    if !is_uasset_path(path.as_bytes()) {
        return Ok(None);
    }
    let operation = ReadOperation::DiffPath {
        target: DiffTarget::EmptyTreeToTree { new_sha: sha.to_owned() },
        path: path.to_owned(),
        ignore_whitespace: false,
    };
    let files = target.read(operation).await?;
    expect_read!(files, DiffPath(files), COMMAND);
    let blob = files
        .into_iter()
        .find(|file| file.new_path.as_deref() == Some(path))
        .and_then(|file| file.new_blob);
    match blob {
        Some(blob) => Ok(Some(side(summary(target, blob).await?))),
        None => Ok(None),
    }
}

pub(crate) fn write_thumbnail(
    output: &Path,
    thumbnail: Option<&UassetThumbnail>,
) -> Result<(), Failure> {
    let Some(thumbnail) = thumbnail else {
        let reason = copy::COMMON_NO_THUMBNAIL_IN_THIS_ASSET.to_string();
        return Err(Error::Validation { reason }.into());
    };
    File::create_new(output).and_then(|mut file| file.write_all(&thumbnail.bytes)).map_err(
        |error| {
            Error::Repo {
                operation: WRITE_OPERATION,
                path: Some(output.to_path_buf()),
                detail: error.to_string(),
            }
            .into()
        },
    )
}

fn ready(side: Option<&Side>) -> Option<&UassetPackageSummary> {
    match side.map(|side| &side.read) {
        Some(UassetSummaryRead::Ready { summary }) => Some(summary),
        _ => None,
    }
}

fn comparable(before: Option<&Side>, after: Option<&Side>) -> bool {
    [before, after]
        .into_iter()
        .flatten()
        .all(|side| matches!(side.read, UassetSummaryRead::Ready { .. }))
}

fn names_of(side: Option<&Side>, names: Names) -> Option<&[String]> {
    match ready(side) {
        Some(summary) => names(summary),
        None => Some(&[]),
    }
}

fn changes(before: Option<&Side>, after: Option<&Side>) -> Vec<ListChange> {
    if !comparable(before, after) {
        return Vec::new();
    }
    let mut changes = Vec::new();
    for (list, _, names) in lists() {
        if let (Some(old), Some(new)) = (names_of(before, names), names_of(after, names)) {
            let owned = |names: Vec<&str>| names.into_iter().map(str::to_owned).collect();
            changes.push(ListChange {
                list,
                added: owned(names_missing_from(new, old)),
                removed: owned(names_missing_from(old, new)),
            });
        }
    }
    changes
}

pub(crate) async fn compare(
    target: &Target,
    file: &DiffFile,
) -> Result<Option<Comparison>, Failure> {
    let Some(path) = file.new_path.as_ref().or(file.old_path.as_ref()) else {
        return Ok(None);
    };
    if !is_uasset_path(path.as_bytes()) {
        return Ok(None);
    }
    let mut sides = Vec::new();
    for blob in [&file.old_blob, &file.new_blob] {
        sides.push(match blob {
            Some(blob) => Some(side(summary(target, blob.clone()).await?).0),
            None => None,
        });
    }
    let after = sides.pop().flatten();
    let before = sides.pop().flatten();
    let changes = changes(before.as_ref(), after.as_ref());
    Ok(Some(Comparison { path: path.clone(), before, after, changes }))
}

fn absence(reason: UassetAbsence) -> texts::Text {
    match reason {
        UassetAbsence::Missing => copy::COMMON_THIS_FILE_IS_NO_LONGER_IN,
        UassetAbsence::NotRegularFile => copy::COMMON_THIS_PATH_IS_NOT_A_REGULAR,
        UassetAbsence::ObjectMissing => copy::COMMON_THE_STORED_CONTENTS_OF_THIS_FILE,
        UassetAbsence::Unreadable | UassetAbsence::ReadFailed => {
            copy::COMMON_THIS_FILE_CANNOT_BE_READ_ON
        }
    }
}

fn notice(read: &UassetSummaryRead) -> Option<String> {
    let text = match read {
        UassetSummaryRead::Ready { .. } => return None,
        UassetSummaryRead::UnsupportedVersion {
            legacy_file_version,
            object_version,
            object_version_ue5,
        } => {
            return Some(copy::uasset_unsupported_version_line(
                legacy_file_version,
                object_version,
                object_version_ue5,
            ));
        }
        UassetSummaryRead::Unavailable { reason } => absence(*reason),
        UassetSummaryRead::NotAPackage => copy::COMMON_NOT_AN_UNREAL_PACKAGE,
        UassetSummaryRead::Unversioned => copy::COMMON_UNVERSIONED_PACKAGE_NOT_PREVIEWED,
        UassetSummaryRead::Cooked => copy::COMMON_COOKED_PACKAGE_NOT_PREVIEWED,
        UassetSummaryRead::Malformed => copy::COMMON_COULD_NOT_READ_THIS_UNREAL_PACKAGE,
        UassetSummaryRead::TooLarge { .. } => copy::COMMON_UNREAL_ASSET_TOO_LARGE_TO_PREVIEW,
        UassetSummaryRead::LfsNotDownloaded { .. } => copy::UASSET_LFS_ABSENT,
        UassetSummaryRead::LfsDamaged { .. } => copy::UASSET_LFS_DAMAGED,
    };
    Some(text.to_string())
}

fn field(before: Option<String>, after: Option<String>) -> String {
    match (before, after) {
        (Some(before), Some(after)) if before != after => {
            format!("{} -> {}", sanitize(&before), sanitize(&after))
        }
        (_, Some(value)) | (Some(value), None) => sanitize(&value),
        (None, None) => copy::COMMON_UNKNOWN_2.to_string(),
    }
}

fn head(before: Option<&Side>, after: Option<&Side>) -> String {
    let class = |side| ready(side).and_then(|summary| summary.asset_class.clone());
    let engine = |side| ready(side).map(|summary| summary.engine_version.clone());
    let mut text = String::new();
    for side in [before, after].into_iter().flatten() {
        if let Some(notice) = notice(&side.read) {
            text.push_str(&format!("{notice}\n"));
        }
    }
    if ready(before).is_none() && ready(after).is_none() {
        return text;
    }
    text.push_str(&format!("{}\n", copy::uasset_class_line(field(class(before), class(after)))));
    text.push_str(&format!("{}\n", copy::uasset_engine(field(engine(before), engine(after)))));
    for side in [before, after].into_iter().flatten() {
        let line = match &side.thumbnail {
            Some(thumbnail) => copy::uasset_thumbnail(&thumbnail.mime_type, thumbnail.bytes),
            None => copy::COMMON_NO_THUMBNAIL_IN_THIS_ASSET.to_string(),
        };
        text.push_str(&format!("{line}\n"));
    }
    text
}

pub(crate) fn metadata_text(side: &Side) -> String {
    let mut text = head(None, Some(side));
    let Some(summary) = ready(Some(side)) else {
        return text;
    };
    for (_, label, names) in lists() {
        match names(summary) {
            Some(names) => {
                text.push_str(&format!("{}\n", copy::uasset_list(label, names.len())));
                names.iter().for_each(|name| text.push_str(&format!("  {}\n", sanitize(name))));
            }
            None => text.push_str(&format!("{}\n", copy::uasset_not_listed_line(label))),
        }
    }
    text
}

pub(crate) fn comparison_text(comparison: &Comparison) -> String {
    let (before, after) = (comparison.before.as_ref(), comparison.after.as_ref());
    let mut text = head(before, after);
    if !comparable(before, after) {
        return text;
    }
    for (list, label, _) in lists() {
        let Some(change) = comparison.changes.iter().find(|change| change.list == list) else {
            text.push_str(&format!("{}\n", copy::uasset_not_listed_line(label)));
            continue;
        };
        let heading =
            copy::common_added_removed_line(label, change.added.len(), change.removed.len());
        text.push_str(&format!("{heading}\n"));
        for (mark, names) in [("+", &change.added), ("-", &change.removed)] {
            names.iter().for_each(|name| {
                text.push_str(&format!("  {mark} {}\n", sanitize(name)));
            });
        }
    }
    text
}
