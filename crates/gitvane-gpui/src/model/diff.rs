use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Weak};

use gpui::{Image, ImageFormat, SMOOTH_SVG_SCALE_FACTOR, SharedString, SvgRenderer};
use shared_errors::{Error, Result};
use shared_types::DiffScope;
use shared_types::provider::ProviderThreadAnchor;
use shared_types::{
    BlobRefusal, DiffBlob, DiffContextRequest, DiffEncoding, DiffFile, DiffFileStatus, DiffHunk,
    DiffLine, DiffLineOrigin, DiffSide, DiffTarget, HunkLineSelection, HunkSelection,
    ImageBlobRead, LfsBlobStatus, LfsPreviewUse, UassetAbsence, UassetSummaryRead,
};
use workspace_runtime::mutations::MutationOperation;

use super::detail::{FileEntry, FileStats, LineCounts, StatusCode};
use crate::copy;
use crate::model::diff_context::{
    ContextDirection, ContextGap, ContextIntent, initial_gaps, refusal,
};
use crate::model::diff_range::{LineRange, RangeGesture, RangeSource};
use crate::model::diff_sources::{ParsedSources, ReviewRevisions, SourceColors, SourceRequest};
use crate::model::diff_syntax::{
    Emphasis, SourceSyntax, SyntaxLanguage, syntax_emphases, syntax_language, word_emphasis,
};
use crate::model::diff_threads::{LineKey, file_path, marked_lines, weave_threads};
use crate::model::excalidraw::{drawing_preview, raster_pixels};
use crate::model::file_tree::PATH_SEPARATOR;
use crate::model::node_canvas::CanvasBounds;
use crate::model::recency_cache::RecencyCache;
use crate::model::text_tables::{TableLine, TableRequest, TableSheet};
use crate::model::text_tables::{TableSwitch, TextTables, table_width_px};
use crate::model::{
    CommentPrompt, ConsequenceView, HunkLine, LoadGate, ManagementConfirmation, ReviewThread,
    RowHeights, TextFlow, ThreadAnchor, ThreadBlock, ThreadComposeKind, ThreadListIntent,
    ThreadSlot, ThreadUi, anchored_lines, char_count,
};
use crate::model::{LoadedSound, SoundDecks, SoundNotice, SoundPreview, SoundVersions};
use crate::symbols;
use crate::theme;

const RASTER_PIXEL_BYTES: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Anchoring {
    #[default]
    Staging,
    Commenting,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentTarget {
    pub path: String,
    pub side: shared_types::DiffSide,
    pub first: u32,
    pub line: u32,
}

impl CommentTarget {
    pub fn thread_kind(&self) -> ThreadComposeKind {
        let (start, end) = (self.first.min(self.line), self.first.max(self.line));
        ThreadComposeKind::NewThread {
            path: self.path.clone(),
            anchor: ProviderThreadAnchor::Line {
                side: self.side,
                line: u64::from(end),
                start_line: (start != end).then_some(u64::from(start)),
                start_side: (start != end).then_some(self.side),
            },
        }
    }

    pub fn anchor(&self) -> ThreadAnchor {
        ThreadAnchor {
            path: self.path.clone(),
            slot: ThreadSlot::spanning(self.side, self.first, self.line),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiffLayout {
    #[default]
    Unified,
    Split,
}

impl DiffLayout {
    pub fn label(self) -> ::texts::Text {
        match self {
            Self::Unified => copy::DIFF_LAYOUT_UNIFIED,
            Self::Split => copy::DIFF_LAYOUT_SPLIT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiffMode {
    #[default]
    Diff,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffRead {
    File(Option<String>),
    Everything,
}

pub fn diff_read(scope: DiffScope, file: Option<String>) -> DiffRead {
    match scope {
        DiffScope::PerFile => DiffRead::File(file),
        DiffScope::Scrolling => DiffRead::Everything,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffStatus {
    Idle,
    Loading,
    Failed,
    Unavailable,
    TooLarge,
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileLocation {
    Row(usize),
    Pending,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHeader {
    pub revert_file: Option<(usize, Option<&'static str>)>,
    pub title: SharedString,
    pub status: &'static str,
    pub encoding: Option<&'static str>,
    pub comment_hint: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FilePaths<'a> {
    pub directory: &'a str,
    pub name: &'a str,
    pub renamed_from: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LineAnchor {
    pub file: usize,
    pub hunk: usize,
    pub index: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLineView {
    pub file: usize,
    pub anchor: Option<LineAnchor>,
    pub old_lineno: Option<u32>,
    pub new_lineno: Option<u32>,
    pub origin: DiffLineOrigin,
    pub text: SharedString,
    pub emphasis: Emphasis,
    pub run_head: bool,
    pub clipped: bool,
}

impl DiffLineView {
    pub fn line_key(&self) -> (usize, bool, Option<u32>) {
        (self.file, self.new_lineno.is_none(), self.new_lineno.or(self.old_lineno))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GapRow {
    pub file: usize,
    pub gap: usize,
    pub count: u32,
    pub allow_up: bool,
    pub allow_down: bool,
    pub loading: bool,
    pub expanded: bool,
}

#[derive(Debug, Clone)]
pub struct ContextLoad {
    pub generation: u64,
    pub token: u64,
    pub file: usize,
    pub gap: usize,
    pub direction: ContextDirection,
    pub request: DiffContextRequest,
}

fn row_chars(row: &DiffRow) -> usize {
    match row {
        DiffRow::Unified(view) => char_count(&view.text),
        DiffRow::Split { old, new } => [old, new]
            .into_iter()
            .flatten()
            .fold(0, |longest, view| longest.max(char_count(&view.text))),
        _ => 0,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffRow {
    File(FileHeader),
    Gap(GapRow),
    Hunk {
        file: usize,
        hunk: usize,
        header: SharedString,
    },
    Unified(DiffLineView),
    Split {
        old: Option<DiffLineView>,
        new: Option<DiffLineView>,
    },
    Binary {
        slice: usize,
        notice: BinaryNotice,
    },
    ContentUnchanged,
    ImageSlice {
        slice: usize,
        before: Option<PictureId>,
        after: Option<PictureId>,
    },
    MediaSlice {
        media: Media,
        slice: usize,
        before: Option<String>,
        after: Option<String>,
        before_target: Option<LfsDownloadTarget>,
        after_target: Option<LfsDownloadTarget>,
    },
    Thread {
        slice: usize,
        block: Arc<ThreadBlock>,
    },
    OutdatedHeading {
        count: usize,
    },
    Composer {
        slice: usize,
    },
    Table {
        file: usize,
        line: TableLine,
        sheet: Arc<TableSheet>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Media {
    Uasset,
    Sound,
}

impl Media {
    pub fn block_rows(self) -> usize {
        match self {
            Self::Uasset => theme::DIFF_UASSET_BLOCK_ROWS,
            Self::Sound => theme::DIFF_SOUND_BLOCK_ROWS,
        }
    }

    fn preview_use(self) -> LfsPreviewUse {
        match self {
            Self::Uasset => LfsPreviewUse::Uasset,
            Self::Sound => LfsPreviewUse::Sound,
        }
    }

    fn matches(self, path: &str) -> bool {
        match self {
            Self::Uasset => is_uasset_path(path),
            Self::Sound => engine_git::is_sound_path(path.as_bytes()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffEffect {
    Stale,
    Applied,
    Unchanged,
    TooLarge,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LfsDownloadTarget {
    pub oid: String,
    pub preview: LfsPreviewUse,
    pub bytes: u64,
}

fn lfs_download_target(
    blob: &Option<DiffBlob>,
    preview: LfsPreviewUse,
) -> Option<LfsDownloadTarget> {
    let blob = blob.as_ref()?;
    let LfsBlobStatus::NotDownloaded { size } = blob.lfs? else { return None };
    Some(LfsDownloadTarget { oid: blob.oid.clone()?, preview, bytes: size })
}

pub fn lfs_preview_limit_bytes(preview: LfsPreviewUse) -> u64 {
    match preview {
        LfsPreviewUse::Image | LfsPreviewUse::Text => engine_git::MAX_IMAGE_BLOB_BYTES as u64,
        LfsPreviewUse::Uasset => engine_git::MAX_UASSET_BLOB_BYTES as u64,
        LfsPreviewUse::Sound => engine_git::MAX_SOUND_BLOB_BYTES as u64,
    }
}

pub fn lfs_download_too_large(target: &LfsDownloadTarget) -> bool {
    target.bytes > lfs_preview_limit_bytes(target.preview)
}

pub fn image_lfs_target(
    picture: Option<&PictureId>,
    preview: Option<&ImagePreview>,
) -> Option<LfsDownloadTarget> {
    let picture = picture?;
    let ImagePreview::Notice(ImageNotice::LfsNotDownloaded { bytes }) = preview? else {
        return None;
    };
    Some(LfsDownloadTarget {
        oid: picture.oid.clone(),
        preview: LfsPreviewUse::Image,
        bytes: *bytes,
    })
}

pub fn uasset_lfs_target(
    target: Option<&LfsDownloadTarget>,
    preview: Option<&UassetPreview>,
) -> Option<LfsDownloadTarget> {
    let target = target?;
    let shown =
        matches!(preview, Some(UassetPreview::Notice(UassetSummaryRead::LfsNotDownloaded { .. })));
    shown.then(|| target.clone())
}

pub fn sound_lfs_target(
    target: Option<&LfsDownloadTarget>,
    preview: Option<&SoundPreview>,
) -> Option<LfsDownloadTarget> {
    let shown = matches!(
        preview,
        Some(SoundPreview::Notice(SoundNotice::Refused(BlobRefusal::LfsNotDownloaded { .. })))
    );
    target.filter(|_| shown).cloned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageNotice {
    Loading,
    TooLarge { bytes: u64 },
    Unsupported { bytes: u64 },
    Unreadable { bytes: u64 },
    Unavailable,
    LfsNotDownloaded { bytes: u64 },
    LfsDamaged { bytes: u64 },
}

impl ImageNotice {
    pub fn line(self) -> ::texts::Text {
        match self {
            Self::TooLarge { .. } => copy::IMAGE_TOO_LARGE,
            Self::Unsupported { .. } => copy::IMAGE_UNSUPPORTED,
            Self::LfsNotDownloaded { .. } => copy::IMAGE_LFS_NOT_DOWNLOADED,
            Self::LfsDamaged { .. } => copy::IMAGE_LFS_DAMAGED,
            Self::Loading | Self::Unreadable { .. } | Self::Unavailable => copy::IMAGE_ABSENT,
        }
    }

    pub fn bytes(self) -> Option<u64> {
        match self {
            Self::TooLarge { bytes }
            | Self::Unsupported { bytes }
            | Self::Unreadable { bytes }
            | Self::LfsNotDownloaded { bytes }
            | Self::LfsDamaged { bytes } => Some(bytes),
            Self::Loading | Self::Unavailable => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageDimensions {
    pub width: u32,
    pub height: u32,
}

impl ImageDimensions {
    pub fn measure(image: &Arc<Image>, renderer: SvgRenderer) -> Result<Self> {
        let data = image
            .to_image_data(renderer)
            .map_err(|error| Error::Validation { reason: error.to_string() })?;
        let extent = data.size(0);
        Ok(Self { width: u32::from(extent.width), height: u32::from(extent.height) })
    }
}

#[derive(Debug, Clone)]
pub struct ReadyImage {
    pub image: Arc<Image>,
    pub bytes: u64,
    pub dimensions: ImageDimensions,
    pub undrawn: usize,
    pub view: Option<[i32; 4]>,
}

#[derive(Debug, Clone)]
pub enum ImagePreview {
    Ready(ReadyImage),
    Notice(ImageNotice),
}

fn image_info(dimensions: Option<ImageDimensions>, bytes: u64) -> String {
    match dimensions {
        Some(found) => {
            format!(
                "{} {}",
                copy::image_dimensions(found.width, found.height),
                copy::image_bytes(bytes)
            )
        }
        None => copy::image_bytes(bytes),
    }
}

impl ImagePreview {
    pub fn info(&self) -> Option<String> {
        match self {
            Self::Ready(ready) => {
                let info = image_info(Some(ready.dimensions), ready.bytes);
                Some(match ready.undrawn {
                    0 => info,
                    count => format!("{info}, {}", copy::image_undrawn(count)),
                })
            }
            Self::Notice(notice) => notice.bytes().map(|bytes| image_info(None, bytes)),
        }
    }
}

pub fn image_change_line(
    before: Option<&ImagePreview>,
    after: Option<&ImagePreview>,
) -> Option<String> {
    let before = ready(before);
    let after = ready(after);
    if before.is_none() && after.is_none() {
        return None;
    }
    let total = |side: Option<&ReadyImage>, measure: fn(&ReadyImage) -> i64| -> i64 {
        side.into_iter().map(measure).sum()
    };
    let change = |measure: fn(&ReadyImage) -> i64| total(after, measure) - total(before, measure);
    Some(format!(
        "{} {}",
        copy::image_size_change(change(|side| side.bytes as i64)),
        copy::image_dimension_change(
            change(|side| i64::from(side.dimensions.width)),
            change(|side| i64::from(side.dimensions.height)),
        )
    ))
}

fn ready(preview: Option<&ImagePreview>) -> Option<&ReadyImage> {
    match preview? {
        ImagePreview::Ready(image) => Some(image),
        ImagePreview::Notice(_) => None,
    }
}

fn image_format(mime: &str) -> Option<ImageFormat> {
    match mime {
        "image/png" => Some(ImageFormat::Png),
        "image/jpeg" => Some(ImageFormat::Jpeg),
        "image/gif" => Some(ImageFormat::Gif),
        "image/webp" => Some(ImageFormat::Webp),
        "image/bmp" => Some(ImageFormat::Bmp),
        "image/x-icon" => Some(ImageFormat::Ico),
        "image/svg+xml" => Some(ImageFormat::Svg),
        _ => None,
    }
}

impl ReadyImage {
    pub fn raster_bytes(&self) -> usize {
        let pixels = self.dimensions.width as usize * self.dimensions.height as usize;
        let scale = self.view.map_or(1, |_| SMOOTH_SVG_SCALE_FACTOR as usize);
        pixels * scale * scale * RASTER_PIXEL_BYTES
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PictureId {
    pub oid: String,
    pub drawing: bool,
}

pub type LoadedImage = (ImagePreview, Option<Error>);

pub fn image_preview(read: ImageBlobRead, drawing: bool, renderer: SvgRenderer) -> LoadedImage {
    let notice = |notice| (ImagePreview::Notice(notice), None);
    match read {
        ImageBlobRead::Ready { mime_type, bytes, .. }
            if drawing && mime_type == engine_git::EXCALIDRAW_MIME =>
        {
            (drawing_preview(&bytes), None)
        }
        ImageBlobRead::Ready { size, .. } if drawing => {
            notice(ImageNotice::Unsupported { bytes: size })
        }
        ImageBlobRead::Ready { bytes, size, .. }
            if raster_pixels(&bytes)
                .is_some_and(|(_, found)| found > theme::PICTURE_MAX_PIXELS) =>
        {
            notice(ImageNotice::TooLarge { bytes: size })
        }
        ImageBlobRead::Ready { mime_type, bytes, size } => match image_format(&mime_type) {
            Some(format) => {
                let image = Arc::new(Image::from_bytes(format, bytes));
                match ImageDimensions::measure(&image, renderer) {
                    Ok(dimensions) => {
                        let ready =
                            ReadyImage { image, bytes: size, dimensions, undrawn: 0, view: None };
                        (ImagePreview::Ready(ready), None)
                    }
                    Err(error) => {
                        (ImagePreview::Notice(ImageNotice::Unreadable { bytes: size }), Some(error))
                    }
                }
            }
            None => notice(ImageNotice::Unsupported { bytes: size }),
        },
        ImageBlobRead::TooLarge { size } => notice(ImageNotice::TooLarge { bytes: size }),
        ImageBlobRead::Unsupported { size } => notice(ImageNotice::Unsupported { bytes: size }),
        ImageBlobRead::Unavailable => notice(ImageNotice::Unavailable),
        ImageBlobRead::LfsNotDownloaded { size } => {
            notice(ImageNotice::LfsNotDownloaded { bytes: size })
        }
        ImageBlobRead::LfsDamaged { size } => notice(ImageNotice::LfsDamaged { bytes: size }),
    }
}

pub(super) fn absence_line(reason: UassetAbsence) -> &'static str {
    match reason {
        UassetAbsence::Missing => copy::COMMON_THIS_FILE_IS_NO_LONGER_IN.as_str(),
        UassetAbsence::NotRegularFile => copy::COMMON_THIS_PATH_IS_NOT_A_REGULAR.as_str(),
        UassetAbsence::ObjectMissing => copy::COMMON_THE_STORED_CONTENTS_OF_THIS_FILE.as_str(),
        UassetAbsence::Unreadable => copy::COMMON_THIS_FILE_CANNOT_BE_READ_ON.as_str(),
        UassetAbsence::ReadFailed => copy::UASSET_ABSENT.as_str(),
    }
}

pub fn uasset_notice_line(notice: &UassetSummaryRead) -> SharedString {
    let line = match notice {
        UassetSummaryRead::UnsupportedVersion {
            legacy_file_version,
            object_version,
            object_version_ue5,
        } => {
            return copy::uasset_unsupported_version(
                *legacy_file_version,
                *object_version,
                *object_version_ue5,
            )
            .into();
        }
        UassetSummaryRead::Unavailable { reason } => absence_line(*reason),
        UassetSummaryRead::NotAPackage => copy::COMMON_NOT_AN_UNREAL_PACKAGE.as_str(),
        UassetSummaryRead::Unversioned => copy::COMMON_UNVERSIONED_PACKAGE_NOT_PREVIEWED.as_str(),
        UassetSummaryRead::Cooked => copy::COMMON_COOKED_PACKAGE_NOT_PREVIEWED.as_str(),
        UassetSummaryRead::Malformed => copy::COMMON_COULD_NOT_READ_THIS_UNREAL_PACKAGE.as_str(),
        UassetSummaryRead::TooLarge { .. } => {
            copy::COMMON_UNREAL_ASSET_TOO_LARGE_TO_PREVIEW.as_str()
        }
        UassetSummaryRead::LfsNotDownloaded { .. } => copy::IMAGE_LFS_NOT_DOWNLOADED.as_str(),
        UassetSummaryRead::LfsDamaged { .. } => copy::IMAGE_LFS_DAMAGED.as_str(),
        UassetSummaryRead::Ready { .. } => copy::UASSET_ABSENT.as_str(),
    };
    line.into()
}

#[derive(Clone)]
pub struct UassetReady {
    pub asset_class: Option<String>,
    pub engine_version: String,
    pub imported_packages: Vec<String>,
    pub imports: Option<Vec<String>>,
    pub exports: Option<Vec<String>>,
    pub thumbnail: Option<ImagePreview>,
}

#[derive(Clone)]
pub enum UassetPreview {
    Loading,
    Ready(UassetReady),
    Notice(UassetSummaryRead),
}

pub type LoadedUasset = (UassetPreview, Option<Error>);

pub fn uasset_preview(read: UassetSummaryRead, renderer: SvgRenderer) -> LoadedUasset {
    let UassetSummaryRead::Ready { summary } = read else {
        return (UassetPreview::Notice(read), None);
    };
    let (thumbnail, unreadable) = match summary.thumbnail {
        Some(thumbnail) => {
            let (preview, unreadable) = image_preview(
                ImageBlobRead::Ready {
                    mime_type: thumbnail.mime_type,
                    size: thumbnail.bytes.len() as u64,
                    bytes: thumbnail.bytes,
                },
                false,
                renderer,
            );
            (Some(preview), unreadable)
        }
        None => (None, None),
    };
    (
        UassetPreview::Ready(UassetReady {
            asset_class: summary.asset_class,
            engine_version: summary.engine_version,
            imported_packages: summary.imported_packages,
            imports: summary.imports,
            exports: summary.exports,
            thumbnail,
        }),
        unreadable,
    )
}

pub(super) fn path_title(old_path: &Option<String>, new_path: &Option<String>) -> String {
    match (old_path, new_path) {
        (Some(old), Some(new)) if old != new => {
            format!(
                "{}{}{}",
                engine_git::shown_path(old),
                symbols::SPACED_ARROW,
                engine_git::shown_path(new)
            )
        }
        _ => engine_git::shown_path(&current_path(old_path, new_path)),
    }
}

pub(super) fn current_path(old_path: &Option<String>, new_path: &Option<String>) -> String {
    match (old_path, new_path) {
        (_, Some(path)) | (Some(path), None) => path.clone(),
        (None, None) => String::new(),
    }
}

#[derive(Debug, Clone)]
pub struct DiscardTarget {
    pub subject: String,
    pub header: String,
    pub selection: HunkSelection,
}

impl DiscardTarget {
    pub fn selected_lines(&self) -> Option<usize> {
        match &self.selection.lines {
            HunkLineSelection::Lines { line_indices } => Some(line_indices.len()),
            HunkLineSelection::WholeHunk => None,
        }
    }

    pub fn confirmation(&self) -> ManagementConfirmation {
        let lines = self.selected_lines().is_some();
        ManagementConfirmation {
            title: if lines {
                copy::DISCARD_LINES_TITLE.as_str()
            } else {
                copy::DISCARD_TITLE.as_str()
            },
            warning: if lines {
                copy::DISCARD_LINES_WARNING.as_str()
            } else {
                copy::DISCARD_WARNING.as_str()
            },
            confirm: if lines {
                copy::ACTION_DISCARD_LINES.as_str()
            } else {
                copy::COMMON_DISCARD.as_str()
            },
            subject: self.subject.clone(),
        }
    }

    pub fn consequence(&self) -> ConsequenceView {
        let count = self.selected_lines().map(copy::discard_lines_selected);
        ConsequenceView {
            lines: std::iter::once(self.header.clone())
                .chain(count)
                .map(SharedString::from)
                .collect(),
            ..ConsequenceView::none()
        }
    }
}

fn file_title(file: &DiffFile) -> String {
    path_title(&file.old_path, &file.new_path)
}

fn file_entry(file: &DiffFile) -> FileEntry {
    FileEntry {
        title: SharedString::from(file_title(file)),
        path: SharedString::from(current_path(&file.old_path, &file.new_path)),
        status: StatusCode::from(file.status),
        stats: file_stats(file),
        stats_reason: file.unread_reason().map(|reason| SharedString::from(reason.to_owned())),
    }
}

fn lfs_status(file: &DiffFile) -> Option<LfsBlobStatus> {
    let old = file.old_blob.as_ref().and_then(|blob| blob.lfs);
    let Some(new) = &file.new_blob else { return old };
    new.lfs.or_else(|| old.map(|_| LfsBlobStatus::Found { size: new.bytes }))
}

fn reverts_whole(file: &DiffFile) -> bool {
    file.hunks.is_empty() && !file.content_unchanged && (file.binary || lfs_status(file).is_some())
}

fn revert_blocked(file: &DiffFile) -> Option<::texts::Text> {
    let limit = engine_git::MAX_REVERT_FILE_BYTES as u64;
    let old = file.old_blob.as_ref().and_then(|blob| blob.lfs);
    let too_large = [&file.old_blob, &file.new_blob].into_iter().flatten().any(|blob| {
        blob.bytes > limit
            || matches!(blob.lfs, Some(LfsBlobStatus::Found { size }) if size > limit)
    }) || matches!(old, Some(LfsBlobStatus::NotDownloaded { size }) if size > limit);
    match old {
        _ if too_large => Some(copy::FILE_REVERT_TOO_LARGE),
        Some(LfsBlobStatus::NotDownloaded { .. }) => Some(copy::FILE_REVERT_NOT_DOWNLOADED),
        Some(LfsBlobStatus::Damaged { .. }) => Some(copy::IMAGE_LFS_DAMAGED),
        Some(LfsBlobStatus::Found { .. }) | None => None,
    }
}

fn clip_long_lines(rows: &mut [DiffRow], whole: &BTreeSet<(usize, bool, Option<u32>)>) {
    for row in rows {
        let views = match row {
            DiffRow::Unified(view) => [Some(view), None],
            DiffRow::Split { old, new } => [old.as_mut(), new.as_mut()],
            _ => continue,
        };
        for view in views.into_iter().flatten() {
            let cut = view.text.char_indices().nth(theme::DIFF_LINE_MAX_CHARS);
            if let Some((end, _)) = cut
                && !whole.contains(&view.line_key())
            {
                view.text = SharedString::from(view.text[..end].to_owned());
                view.clipped = true;
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinaryNotice {
    pub line: SharedString,
    pub old: Option<LfsDownloadTarget>,
    pub new: Option<LfsDownloadTarget>,
}

fn binary_block_rows(file: &DiffFile) -> usize {
    match lfs_status(file) {
        Some(_) => theme::DIFF_BINARY_BLOCK_ROWS,
        None => 1,
    }
}

fn binary_row(file: &DiffFile) -> BinaryNotice {
    let unavailable = [&file.new_blob, &file.old_blob]
        .into_iter()
        .flatten()
        .filter_map(|blob| blob.lfs)
        .find(|status| !matches!(status, LfsBlobStatus::Found { .. }));
    let line = match unavailable.or_else(|| lfs_status(file)) {
        Some(LfsBlobStatus::NotDownloaded { .. }) => copy::IMAGE_LFS_NOT_DOWNLOADED,
        Some(LfsBlobStatus::Damaged { .. }) => copy::IMAGE_LFS_DAMAGED,
        Some(LfsBlobStatus::Found { .. }) | None => copy::DIFF_BINARY,
    };
    BinaryNotice {
        line: match file.unread_reason() {
            Some(reason) => SharedString::from(reason.to_owned()),
            None => SharedString::from(line),
        },
        old: lfs_download_target(&file.old_blob, LfsPreviewUse::Text),
        new: lfs_download_target(&file.new_blob, LfsPreviewUse::Text),
    }
}

fn file_stats(file: &DiffFile) -> FileStats {
    if file.binary {
        return match lfs_status(file) {
            Some(status) => FileStats::Lfs(status),
            None => FileStats::Binary,
        };
    }
    if file.unread_reason().is_some() {
        return FileStats::Unavailable;
    }
    let count = |origin: DiffLineOrigin| {
        let lines = file.hunks.iter().flat_map(|hunk| &hunk.lines);
        lines.filter(|line| line.origin == origin).count() as u32
    };
    FileStats::Ready(LineCounts {
        additions: count(DiffLineOrigin::Addition),
        deletions: count(DiffLineOrigin::Deletion),
    })
}

fn line_text(line: &DiffLine) -> &str {
    line.content.trim_end_matches(['\r', '\n'])
}

fn named(file: &DiffFile, known: fn(&[u8]) -> bool) -> bool {
    [&file.old_path, &file.new_path].into_iter().flatten().any(|path| known(path.as_bytes()))
}

pub fn is_uasset_path(path: &str) -> bool {
    engine_git::is_uasset_path(path.as_bytes())
}

fn previewable(file: &DiffFile) -> bool {
    let moved = matches!(file.status, DiffFileStatus::Renamed | DiffFileStatus::Copied);
    let opaque = file.binary || lfs_status(file).is_some() || (moved && file.hunks.is_empty());
    named(file, engine_git::is_drawing_path) || (opaque && named(file, engine_git::is_image_path))
}

fn picture_id(file: &DiffFile, blob: &Option<DiffBlob>) -> Option<PictureId> {
    let oid = blob.as_ref()?.oid.clone()?;
    Some(PictureId { oid, drawing: named(file, engine_git::is_drawing_path) })
}

fn shown_as(file: &DiffFile, media: Media) -> bool {
    let moved = matches!(file.status, DiffFileStatus::Renamed | DiffFileStatus::Copied);
    (file.binary || lfs_status(file).is_some() || (moved && file.hunks.is_empty()))
        && [&file.old_path, &file.new_path].into_iter().flatten().any(|path| media.matches(path))
}

fn media_blobs(file: &DiffFile, media: Media) -> impl Iterator<Item = (&String, &DiffBlob)> {
    [&file.old_blob, &file.new_blob]
        .into_iter()
        .flatten()
        .filter(move |_| shown_as(file, media))
        .filter_map(|blob| media_key(blob).map(|key| (key, blob)))
}

fn media_key(blob: &DiffBlob) -> Option<&String> {
    blob.working.as_ref().map(|working| &working.path).or(blob.oid.as_ref())
}

fn kept_sound(held: &HashMap<String, SoundPreview>, key: &str, blob: &DiffBlob) -> SoundPreview {
    match held.get(key) {
        Some(ready @ SoundPreview::Ready(_)) if blob.working.is_none() => ready.clone(),
        _ => SoundPreview::Loading,
    }
}

pub fn media_row_key(before: Option<&String>, after: Option<&String>) -> String {
    let keys: Vec<&str> = [before, after].into_iter().flatten().map(String::as_str).collect();
    keys.join(symbols::IMAGE_KEY_SEPARATOR)
}

fn sound_versions(files: &[Arc<DiffFile>]) -> HashMap<String, SoundVersions> {
    let version = |blob: &Option<DiffBlob>| blob.clone().map(|blob| DiffBlob { lfs: None, ..blob });
    files
        .iter()
        .filter(|file| shown_as(file, Media::Sound))
        .map(|file| {
            let old = file.old_blob.as_ref().and_then(media_key);
            let new = file.new_blob.as_ref().and_then(media_key);
            (media_row_key(old, new), [version(&file.old_blob), version(&file.new_blob)])
        })
        .collect()
}

fn apply_blob_preview<T, P, K>(
    gate: (&LoadGate, u64),
    store: &mut HashMap<K, P>,
    key: &K,
    outcome: Result<T>,
    convert: impl FnOnce(T) -> (P, Option<Error>),
    unavailable: P,
    absence: impl FnOnce(&P) -> Option<String>,
) -> DiffEffect
where
    K: Clone + Eq + std::hash::Hash,
{
    if !gate.0.admits(gate.1) {
        return DiffEffect::Stale;
    }
    match outcome {
        Ok(read) => {
            let (preview, unreadable) = convert(read);
            let failed = absence(&preview);
            store.insert(key.clone(), preview);
            match unreadable {
                Some(error) => DiffEffect::Failed(error.to_string()),
                None => failed.map_or(DiffEffect::Applied, DiffEffect::Failed),
            }
        }
        Err(error) => {
            store.insert(key.clone(), unavailable);
            DiffEffect::Failed(error.to_string())
        }
    }
}

fn picture_ids(file: &DiffFile) -> [Option<PictureId>; 2] {
    match previewable(file) {
        true => [&file.old_blob, &file.new_blob].map(|blob| picture_id(file, blob)),
        false => [None, None],
    }
}

fn line_view(
    file: usize,
    line: &DiffLine,
    anchor: Option<LineAnchor>,
    emphasis: &Emphasis,
) -> DiffLineView {
    DiffLineView {
        file,
        emphasis: emphasis.clone(),
        anchor,
        old_lineno: line.old_lineno,
        new_lineno: line.new_lineno,
        origin: line.origin,
        text: SharedString::from(line_text(line).to_owned()),
        run_head: false,
        clipped: false,
    }
}

fn split_context(view: DiffLineView) -> DiffRow {
    let old = DiffLineView { emphasis: view.emphasis.on_old_side(), ..view.clone() };
    DiffRow::Split { old: Some(old), new: Some(view) }
}

fn flush_pairs(
    rows: &mut Vec<DiffRow>,
    removed: &mut Vec<DiffLineView>,
    added: &mut Vec<DiffLineView>,
) {
    for slot in 0..removed.len().max(added.len()) {
        rows.push(DiffRow::Split {
            old: removed.get(slot).cloned(),
            new: added.get(slot).cloned(),
        });
    }
    removed.clear();
    added.clear();
}

fn anchors(
    file: usize,
    hunk: usize,
    body: &DiffHunk,
    anchoring: Anchoring,
) -> Vec<Option<LineAnchor>> {
    (0u32..)
        .zip(&body.lines)
        .map(|(index, line)| {
            let anchored = match anchoring {
                Anchoring::Staging => {
                    body.selection.is_some() && line.origin != DiffLineOrigin::Context
                }
                Anchoring::Commenting => comment_line(line).is_some(),
            };
            anchored.then_some(LineAnchor { file, hunk, index })
        })
        .collect()
}

pub(super) fn comment_line(line: &DiffLine) -> Option<(shared_types::DiffSide, u32)> {
    match line.origin {
        DiffLineOrigin::Deletion => {
            line.old_lineno.map(|number| (shared_types::DiffSide::Old, number))
        }
        DiffLineOrigin::Addition | DiffLineOrigin::Context => {
            line.new_lineno.map(|number| (shared_types::DiffSide::New, number))
        }
    }
}

fn language(file: &DiffFile) -> Option<SyntaxLanguage> {
    [&file.new_path, &file.old_path].into_iter().flatten().find_map(|path| syntax_language(path))
}

fn emphases(file: &DiffFile, body: &DiffHunk) -> Vec<Emphasis> {
    syntax_emphases(language(file), &body.lines, |line| Cow::Borrowed(line_text(line)))
        .into_iter()
        .zip(word_emphasis(body))
        .map(|(emphasis, changed)| emphasis.with_changed(changed))
        .collect()
}

pub type TokenCache = RecencyCache<Arc<DiffFile>, Arc<[Vec<Emphasis>]>>;

fn push_split(
    rows: &mut Vec<DiffRow>,
    file: usize,
    body: &DiffHunk,
    anchors: &[Option<LineAnchor>],
    emphases: &[Emphasis],
) {
    let mut removed = Vec::new();
    let mut added = Vec::new();
    for ((entry, anchor), emphasis) in body.lines.iter().zip(anchors).zip(emphases) {
        let view = line_view(file, entry, *anchor, emphasis);
        match entry.origin {
            DiffLineOrigin::Context => {
                flush_pairs(rows, &mut removed, &mut added);
                rows.push(split_context(view));
            }
            DiffLineOrigin::Deletion => removed.push(view),
            DiffLineOrigin::Addition => added.push(view),
        }
    }
    flush_pairs(rows, &mut removed, &mut added);
}

fn push_context(
    rows: &mut Vec<DiffRow>,
    file: usize,
    lines: &[DiffLine],
    language: Option<SyntaxLanguage>,
    layout: DiffLayout,
) {
    rows.extend(
        lines
            .iter()
            .zip(syntax_emphases(language, lines, |line| Cow::Borrowed(line_text(line))))
            .map(|(line, emphasis)| {
                let view = line_view(file, line, None, &emphasis);
                match layout {
                    DiffLayout::Unified => DiffRow::Unified(view),
                    DiffLayout::Split => split_context(view),
                }
            }),
    );
}

fn push_gap(
    rows: &mut Vec<DiffRow>,
    file: &DiffFile,
    position: (usize, usize),
    gap: &ContextGap,
    layout: DiffLayout,
) {
    if !gap.visible() {
        return;
    }
    let language = language(file);
    push_context(rows, position.0, &gap.head, language, layout);
    rows.push(DiffRow::Gap(GapRow {
        file: position.0,
        gap: position.1,
        count: gap.count,
        allow_up: gap.allow_up,
        allow_down: gap.allow_down,
        loading: gap.is_loading(),
        expanded: gap.expanded(),
    }));
    push_context(rows, position.0, &gap.tail, language, layout);
}

fn encoding_label(encoding: DiffEncoding) -> ::texts::Text {
    match encoding {
        DiffEncoding::Utf8 => copy::ENCODING_UTF8,
        DiffEncoding::Utf8Bom => copy::ENCODING_UTF8_BOM,
        DiffEncoding::Utf16Le => copy::ENCODING_UTF16_LE,
        DiffEncoding::Utf16Be => copy::ENCODING_UTF16_BE,
        DiffEncoding::Unknown => copy::ENCODING_UNKNOWN,
    }
}

pub fn flatten(
    files: &[Arc<DiffFile>],
    contexts: &[Option<Vec<ContextGap>>],
    layout: DiffLayout,
    anchoring: Anchoring,
    tokens: &mut TokenCache,
    tables: &TextTables,
) -> Vec<DiffRow> {
    let mut rows = Vec::new();
    for (file, entry) in files.iter().enumerate() {
        let file_emphases = match tokens.get(entry) {
            Some(held) => held,
            None => {
                let built: Arc<[Vec<Emphasis>]> =
                    entry.hunks.iter().map(|body| emphases(entry, body)).collect();
                tokens.admit(Arc::clone(entry), Arc::clone(&built));
                built
            }
        };
        rows.push(DiffRow::File(FileHeader {
            revert_file: reverts_whole(entry)
                .then(|| (file, revert_blocked(entry).map(|text| text.as_str()))),
            title: SharedString::from(file_title(entry)),
            status: StatusCode::from(entry.status).label(),
            encoding: entry.encoding.map(encoding_label).map(|text| text.as_str()),
            comment_hint: (anchoring == Anchoring::Commenting
                && lfs_status(entry).is_some()
                && !entry.binary)
                .then_some(copy::LFS_FILE_COMMENTS_ONLY.as_str()),
        }));
        if let Some(table) = tables.rows(file, entry) {
            rows.extend(table);
            continue;
        }
        if entry.content_unchanged {
            rows.push(DiffRow::ContentUnchanged);
        } else {
            let [before, after] = picture_ids(entry);
            if before.is_some() || after.is_some() {
                rows.extend((0..theme::DIFF_IMAGE_BLOCK_ROWS).map(|slice| DiffRow::ImageSlice {
                    slice,
                    before: before.clone(),
                    after: after.clone(),
                }));
            } else if let Some(media) = [Media::Uasset, Media::Sound]
                .into_iter()
                .find(|media| media_blobs(entry, *media).next().is_some())
            {
                let before_target = lfs_download_target(&entry.old_blob, media.preview_use());
                let after_target = lfs_download_target(&entry.new_blob, media.preview_use());
                rows.extend((0..media.block_rows()).map(|slice| DiffRow::MediaSlice {
                    media,
                    slice,
                    before: entry.old_blob.as_ref().and_then(media_key).cloned(),
                    after: entry.new_blob.as_ref().and_then(media_key).cloned(),
                    before_target: before_target.clone(),
                    after_target: after_target.clone(),
                }));
            } else if entry.binary || entry.unread_reason().is_some() {
                let notice = binary_row(entry);
                rows.extend(
                    (0..binary_block_rows(entry))
                        .map(|slice| DiffRow::Binary { slice, notice: notice.clone() }),
                );
            }
        }
        let gaps = contexts.get(file).and_then(Option::as_ref);
        let push_gap_at = |rows: &mut Vec<DiffRow>, index: usize| {
            if let Some(gap) = gaps.and_then(|gaps| gaps.get(index)) {
                push_gap(rows, entry, (file, index), gap, layout);
            }
        };
        for ((hunk, body), emphases) in entry.hunks.iter().enumerate().zip(file_emphases.iter()) {
            push_gap_at(&mut rows, hunk);
            rows.push(DiffRow::Hunk {
                file,
                hunk,
                header: SharedString::from(body.header.trim_end().to_owned()),
            });
            let anchors = if !entry.has_provider_line_numbers() {
                vec![None; body.lines.len()]
            } else {
                anchors(file, hunk, body, anchoring)
            };
            match layout {
                DiffLayout::Unified => rows.extend(
                    body.lines.iter().zip(&anchors).zip(emphases).map(|((line, anchor), shown)| {
                        DiffRow::Unified(line_view(file, line, *anchor, shown))
                    }),
                ),
                DiffLayout::Split => push_split(&mut rows, file, body, &anchors, emphases),
            }
        }
        push_gap_at(&mut rows, entry.hunks.len());
    }
    mark_runs(&mut rows);
    rows
}

fn mark_runs(rows: &mut [DiffRow]) {
    let mut prior = None;
    for row in rows {
        prior = match row {
            DiffRow::Unified(view) | DiffRow::Split { new: Some(view), .. } => {
                view.run_head = prior != Some(view.origin);
                Some(view.origin).filter(|origin| *origin != DiffLineOrigin::Deletion)
            }
            _ => None,
        };
    }
}

fn hide_folded(rows: &mut Vec<DiffRow>, folded: &BTreeSet<(usize, usize)>) {
    let mut hidden = false;
    rows.retain(|row| match row {
        DiffRow::Hunk { file, hunk, .. } => {
            hidden = folded.contains(&(*file, *hunk));
            true
        }
        DiffRow::File(_) | DiffRow::Gap(_) | DiffRow::OutdatedHeading { .. } => {
            hidden = false;
            true
        }
        _ => !hidden,
    });
}

fn line_hunk(
    files: &[Arc<DiffFile>],
    path: &str,
    side: DiffSide,
    line: u32,
) -> Option<(usize, usize)> {
    let (file, entry) =
        files.iter().enumerate().find(|(_, entry)| file_path(entry) == Some(path))?;
    if !entry.has_provider_line_numbers() {
        return None;
    }
    let hunk = entry.hunks.iter().position(|hunk| {
        hunk.lines.iter().any(|candidate| {
            let number = match side {
                DiffSide::Old => candidate.old_lineno,
                DiffSide::New => candidate.new_lineno,
            };
            number == Some(line)
        })
    })?;
    Some((file, hunk))
}

pub struct DiffModel {
    gate: LoadGate,
    layout: DiffLayout,
    pub mode: DiffMode,
    ignore_whitespace: bool,
    anchoring: Anchoring,
    status: DiffStatus,
    scope: DiffScope,
    focus: Option<SharedString>,
    loaded: Vec<Arc<DiffFile>>,
    files: Vec<Arc<DiffFile>>,
    entries: Vec<FileEntry>,
    rows: Vec<DiffRow>,
    images: HashMap<PictureId, ImagePreview>,
    uassets: HashMap<String, UassetPreview>,
    sounds: HashMap<String, SoundPreview>,
    sound_decks: SoundDecks,
    downloading_lfs: HashSet<String>,
    tables: TextTables,
    table_extent: Option<(usize, usize)>,
    wanted: Arc<()>,
    subject: Option<String>,
    checkout: Option<PathBuf>,
    chosen: HashMap<(usize, usize), BTreeSet<u32>>,
    folded: BTreeSet<(usize, usize)>,
    whole_lines: BTreeSet<(usize, bool, Option<u32>)>,
    contexts: Vec<Option<Vec<ContextGap>>>,
    context_token: u64,
    threads: Vec<Arc<ReviewThread>>,
    composer: Option<ThreadAnchor>,
    draft_marks: Vec<ThreadAnchor>,
    revealed: Option<ThreadAnchor>,
    marked: HashSet<LineKey>,
    thread_ui: ThreadUi,
    flow: TextFlow,
    gutter_px: Cell<f32>,
    header_bounds: CanvasBounds,
    header_menu: Rc<Cell<bool>>,
    range: LineRange,
    tokens: TokenCache,
    sources: SourceColors,
    source_revision: u64,
}

impl Default for DiffModel {
    fn default() -> Self {
        Self {
            gate: LoadGate::default(),
            layout: DiffLayout::default(),
            mode: DiffMode::default(),
            ignore_whitespace: false,
            anchoring: Anchoring::default(),
            status: DiffStatus::Idle,
            scope: DiffScope::default(),
            focus: None,
            loaded: Vec::new(),
            files: Vec::new(),
            entries: Vec::new(),
            rows: Vec::new(),
            images: HashMap::new(),
            uassets: HashMap::new(),
            sounds: HashMap::new(),
            sound_decks: SoundDecks::default(),
            downloading_lfs: HashSet::new(),
            tables: TextTables::default(),
            table_extent: None,
            wanted: Arc::default(),
            subject: None,
            checkout: None,
            chosen: HashMap::new(),
            folded: BTreeSet::new(),
            whole_lines: BTreeSet::new(),
            contexts: Vec::new(),
            context_token: 0,
            threads: Vec::new(),
            composer: None,
            draft_marks: Vec::new(),
            revealed: None,
            marked: HashSet::new(),
            thread_ui: ThreadUi::default(),
            flow: TextFlow::default(),
            gutter_px: Cell::new(0.0),
            header_bounds: CanvasBounds::default(),
            header_menu: Rc::default(),
            range: LineRange::default(),
            tokens: TokenCache::new(theme::REVIEW_PARSED_FILES_CAPACITY),
            sources: SourceColors::default(),
            source_revision: 0,
        }
    }
}

impl RangeSource for DiffModel {
    fn range_lines(&self, anchor: LineAnchor) -> Option<(&str, Cow<'_, [DiffLine]>)> {
        let file = self.files.get(anchor.file)?;
        if !file.has_provider_line_numbers() {
            return None;
        }
        let path = file.new_path.as_ref().or(file.old_path.as_ref())?;
        Some((path.as_str(), Cow::Borrowed(file.hunks.get(anchor.hunk)?.lines.as_slice())))
    }
}

impl DiffModel {
    pub fn new_side_lines(&self, path: &str, first: u32, last: u32) -> Option<Vec<String>> {
        let file = self.files.iter().find(|file| file.new_path.as_deref() == Some(path))?;
        if !file.has_provider_line_numbers() {
            return None;
        }
        file.hunks.iter().find_map(|hunk| {
            let lines: Vec<HunkLine> = hunk.lines.iter().map(HunkLine::from_diff).collect();
            let end = lines.iter().position(|line| {
                line.origin != DiffLineOrigin::Deletion && line.new_lineno == Some(last)
            })?;
            let anchored = anchored_lines(DiffSide::New, (first, last), lines.get(..=end)?, last)?;
            Some(anchored.into_iter().map(|line| line.raw.to_string()).collect())
        })
    }

    pub fn hunk_selection(&self, file: usize, hunk: usize) -> Option<HunkSelection> {
        let selection = self.files.get(file)?.hunks.get(hunk)?.selection.clone()?;
        match self.chosen.get(&(file, hunk)) {
            Some(indices) if !indices.is_empty() => Some(HunkSelection {
                id: selection.id,
                lines: HunkLineSelection::Lines { line_indices: indices.iter().copied().collect() },
            }),
            _ => Some(selection),
        }
    }

    pub fn revert_change_operation(
        &self,
        target: &DiffTarget,
        file: usize,
        hunk: Option<usize>,
    ) -> Option<MutationOperation> {
        if let Some(hunk) = hunk {
            return self.revert_operation(target, file, hunk);
        }
        let entry = self.files.get(file)?;
        if !reverts_whole(entry) || revert_blocked(entry).is_some() {
            return None;
        }
        let (path, source_path) = entry.path_and_source()?;
        Some(MutationOperation::RevertFile {
            target: target.clone(),
            path: path.to_owned(),
            source_path: source_path.to_owned(),
        })
    }

    pub fn revert_operation(
        &self,
        target: &DiffTarget,
        file: usize,
        hunk: usize,
    ) -> Option<MutationOperation> {
        let entry = self.files.get(file)?;
        if !entry.has_provider_line_numbers() {
            return None;
        }
        let path = entry.new_path.as_ref().or(entry.old_path.as_ref())?.clone();
        let range = entry.hunks.get(hunk)?;
        Some(MutationOperation::RevertHunk {
            target: target.clone(),
            path,
            old_start: range.old_start,
            old_lines: range.old_lines,
            new_start: range.new_start,
            new_lines: range.new_lines,
        })
    }

    pub fn set_anchoring(&mut self, anchoring: Anchoring) {
        self.anchoring = anchoring;
    }

    pub fn range_gesture(&mut self, gesture: RangeGesture) -> Option<CommentTarget> {
        self.with_range(|range, source| range.apply(source, gesture))
    }

    fn with_range<T>(&mut self, act: impl FnOnce(&mut LineRange, &Self) -> T) -> T {
        let mut range = self.range;
        let out = act(&mut range, &*self);
        self.range = range;
        out
    }

    pub fn range_held(&self) -> bool {
        self.range.held()
    }

    pub fn extend_range_to_row(&mut self, row: usize) -> bool {
        self.range_anchor_at(row)
            .is_some_and(|anchor| self.with_range(|range, source| range.extend(source, anchor)))
    }

    pub fn finish_range_at_row(&mut self, row: usize) -> Option<CommentTarget> {
        let anchor = self.range_anchor_at(row)?;
        self.with_range(|range, source| range.finish(source, anchor))
    }

    fn range_anchor_at(&self, row: usize) -> Option<LineAnchor> {
        let side = self.range.side()?;
        let line_anchor = |row: &DiffRow| match row {
            DiffRow::Unified(view) => view.anchor,
            DiffRow::Split { old, new } => {
                let (first, second) = match side {
                    shared_types::DiffSide::Old => (old, new),
                    shared_types::DiffSide::New => (new, old),
                };
                first.as_ref().or(second.as_ref()).and_then(|view| view.anchor)
            }
            _ => None,
        };
        let last = row.min(self.rows.len().checked_sub(1)?);
        self.rows[..=last]
            .iter()
            .rev()
            .find_map(line_anchor)
            .or_else(|| self.rows[last..].iter().find_map(line_anchor))
    }

    pub fn clear_range(&mut self) {
        self.range.clear();
    }

    pub fn abandon_range(&mut self) {
        self.range.abandon();
    }

    pub fn range_marked(&self, view: &DiffLineView, cell: Option<shared_types::DiffSide>) -> bool {
        view.anchor.is_some_and(|anchor| {
            self.range.marks(anchor, view.origin, view.old_lineno, view.new_lineno, cell)
        })
    }

    pub fn draft_marked(&self, view: &DiffLineView, cell: Option<shared_types::DiffSide>) -> bool {
        [
            (shared_types::DiffSide::Old, view.old_lineno),
            (shared_types::DiffSide::New, view.new_lineno),
        ]
        .into_iter()
        .filter(|(side, _)| cell.is_none_or(|cell| cell == *side))
        .any(|(side, number)| {
            number.is_some_and(|number| {
                self.marked.contains(&(view.file, side == shared_types::DiffSide::Old, number))
            })
        })
    }

    pub fn toggle_line(&mut self, anchor: LineAnchor) {
        let selectable = self
            .files
            .get(anchor.file)
            .and_then(|file| file.hunks.get(anchor.hunk))
            .filter(|hunk| hunk.selection.is_some())
            .and_then(|hunk| hunk.lines.get(anchor.index as usize))
            .is_some_and(|line| line.origin != DiffLineOrigin::Context);
        if !selectable {
            return;
        }
        let indices = self.chosen.entry((anchor.file, anchor.hunk)).or_default();
        if !indices.remove(&anchor.index) {
            indices.insert(anchor.index);
        }
    }

    pub fn clear_lines(&mut self, file: usize, hunk: usize) {
        self.chosen.remove(&(file, hunk));
    }

    pub fn is_chosen(&self, anchor: LineAnchor) -> bool {
        self.chosen
            .get(&(anchor.file, anchor.hunk))
            .is_some_and(|indices| indices.contains(&anchor.index))
    }

    pub fn chosen_count(&self, file: usize, hunk: usize) -> usize {
        self.chosen.get(&(file, hunk)).into_iter().map(BTreeSet::len).sum()
    }

    pub fn discard_target(&self, file: usize, hunk: usize) -> Option<DiscardTarget> {
        let selection = self.hunk_selection(file, hunk)?;
        let entry = self.files.get(file)?;
        let header = entry.hunks.get(hunk)?.header.trim_end().to_owned();
        Some(DiscardTarget { subject: file_title(entry), header, selection })
    }

    pub fn begin(&mut self, subject: &str) -> u64 {
        let generation = self.clear(DiffStatus::Loading);
        self.subject = Some(subject.to_owned());
        generation
    }

    pub fn bind_checkout(&mut self, checkout: PathBuf) {
        self.checkout = Some(checkout);
    }

    pub fn checkout(&self) -> Option<&Path> {
        self.checkout.as_deref()
    }

    pub fn reset(&mut self) {
        self.tokens.clear();
        self.clear(DiffStatus::Idle);
    }

    pub fn fail(&mut self) {
        self.status = DiffStatus::Failed;
    }

    pub fn mark_unavailable(&mut self) {
        self.status = DiffStatus::Unavailable;
    }

    fn clear(&mut self, status: DiffStatus) -> u64 {
        self.status = status;
        self.subject = None;
        self.checkout = None;
        self.focus = None;
        self.loaded.clear();
        self.files.clear();
        self.entries.clear();
        self.set_rows(Vec::new());
        self.revealed = None;
        self.refresh_marked();
        self.flow.reset_scroll();
        self.images.clear();
        self.uassets.clear();
        self.sounds.clear();
        self.sound_decks.show(HashMap::new());
        self.downloading_lfs.clear();
        self.tables = TextTables::default();
        self.chosen.clear();
        self.folded.clear();
        self.whole_lines.clear();
        self.range.clear();
        self.contexts.clear();
        self.supersede()
    }

    pub fn apply(
        &mut self,
        generation: u64,
        outcome: Result<Vec<impl Into<Arc<DiffFile>>>>,
    ) -> DiffEffect {
        if !self.gate.admits(generation) {
            return DiffEffect::Stale;
        }
        match outcome {
            Ok(files) => {
                self.loaded = files.into_iter().map(Into::into).collect();
                self.images = self
                    .loaded
                    .iter()
                    .flat_map(|file| picture_ids(file))
                    .flatten()
                    .map(|picture| (picture, ImagePreview::Notice(ImageNotice::Loading)))
                    .collect();
                self.uassets = self
                    .loaded
                    .iter()
                    .flat_map(|file| media_blobs(file, Media::Uasset))
                    .map(|(key, _)| (key.clone(), UassetPreview::Loading))
                    .collect();
                self.sounds = self
                    .loaded
                    .iter()
                    .flat_map(|file| media_blobs(file, Media::Sound))
                    .map(|(key, blob)| (key.clone(), kept_sound(&self.sounds, key, blob)))
                    .collect();
                self.entries = self.loaded.iter().map(|file| file_entry(file)).collect();
                self.tables = TextTables::default();
                self.present();
                self.status = DiffStatus::Ready;
                DiffEffect::Applied
            }
            Err(Error::OutputLimitExceeded { .. }) => {
                self.status = DiffStatus::TooLarge;
                DiffEffect::TooLarge
            }
            Err(error) => {
                self.status = DiffStatus::Failed;
                DiffEffect::Failed(error.to_string())
            }
        }
    }

    fn selected_files(&self) -> Vec<Arc<DiffFile>> {
        match self.scope {
            DiffScope::Scrolling => self.loaded.clone(),
            DiffScope::PerFile => {
                let focused = self.focused().and_then(|index| self.loaded.get(index));
                focused.cloned().into_iter().collect()
            }
        }
    }

    fn present(&mut self) {
        self.files = self.selected_files();
        self.sound_decks.show(sound_versions(&self.files));
        self.folded.clear();
        self.whole_lines.clear();
        self.chosen.clear();
        self.range.clear();
        self.less_all_context();
    }

    pub fn reset_image(&mut self, picture: &PictureId) {
        if self.images.contains_key(picture) {
            self.images.insert(picture.clone(), ImagePreview::Notice(ImageNotice::Loading));
        }
    }

    pub fn reset_uasset(&mut self, key: &str) {
        if self.uassets.contains_key(key) {
            self.uassets.insert(key.to_owned(), UassetPreview::Loading);
        }
    }

    pub fn is_downloading_lfs(&self, oid: &str) -> bool {
        self.downloading_lfs.contains(oid)
    }

    pub fn set_downloading_lfs(&mut self, oid: String, downloading: bool) {
        if downloading {
            self.downloading_lfs.insert(oid);
        } else {
            self.downloading_lfs.remove(&oid);
        }
    }

    pub fn mark_lfs_found(&mut self, oid: &str, bytes: u64) -> bool {
        let mut changed = false;
        for file in &mut self.loaded {
            let file = Arc::make_mut(file);
            for blob in [&mut file.old_blob, &mut file.new_blob].into_iter().flatten() {
                if blob.oid.as_deref() == Some(oid)
                    && matches!(blob.lfs, Some(LfsBlobStatus::NotDownloaded { .. }))
                {
                    blob.lfs = Some(LfsBlobStatus::Found { size: bytes });
                    changed = true;
                }
            }
        }
        if changed {
            self.files = self.selected_files();
            self.reflow();
        }
        changed
    }

    pub fn scope(&self) -> DiffScope {
        self.scope
    }

    pub fn set_scope(&mut self, scope: DiffScope) {
        if self.scope != scope {
            self.scope = scope;
            self.present();
        }
    }

    pub fn focused(&self) -> Option<usize> {
        match (self.scope, &self.focus) {
            (DiffScope::Scrolling, _) => None,
            (DiffScope::PerFile, None) => (!self.loaded.is_empty()).then_some(0),
            (DiffScope::PerFile, Some(path)) => {
                self.entries.iter().position(|entry| entry.path == *path).or_else(|| {
                    self.loaded
                        .iter()
                        .position(|file| file.old_path.as_deref() == Some(path.as_ref()))
                })
            }
        }
    }

    pub fn focused_path(&self) -> Option<&str> {
        Some(self.entries.get(self.focused()?)?.path.as_ref())
    }

    pub fn refresh(&mut self, generation: u64, outcome: Result<Vec<DiffFile>>) -> DiffEffect {
        if !self.gate.admits(generation) {
            return DiffEffect::Stale;
        }
        if self.status == DiffStatus::Ready
            && outcome
                .as_ref()
                .is_ok_and(|files| files.iter().eq(self.loaded.iter().map(Arc::as_ref)))
        {
            return DiffEffect::Unchanged;
        }
        let generation = self.supersede();
        self.apply(generation, outcome)
    }

    pub fn reloads_in_place(&self) -> bool {
        self.subject.as_deref() == Some(copy::WORKING_DIFF_SUBJECT.as_str())
    }

    pub fn apply_image(
        &mut self,
        generation: u64,
        picture: &PictureId,
        outcome: Result<LoadedImage>,
    ) -> DiffEffect {
        apply_blob_preview(
            (&self.gate, generation),
            &mut self.images,
            picture,
            outcome,
            |read| read,
            ImagePreview::Notice(ImageNotice::Unavailable),
            |preview| {
                matches!(preview, ImagePreview::Notice(ImageNotice::Unavailable))
                    .then(|| picture.oid.clone())
            },
        )
    }

    pub fn pending_images(&self) -> Vec<PictureId> {
        self.images.keys().cloned().collect()
    }

    pub fn apply_uasset(
        &mut self,
        generation: u64,
        oid: &str,
        outcome: Result<LoadedUasset>,
    ) -> DiffEffect {
        apply_blob_preview(
            (&self.gate, generation),
            &mut self.uassets,
            &oid.to_owned(),
            outcome,
            |loaded| loaded,
            UassetPreview::Notice(UassetSummaryRead::Unavailable {
                reason: UassetAbsence::ReadFailed,
            }),
            |preview| match preview {
                UassetPreview::Notice(notice @ UassetSummaryRead::Unavailable { .. }) => {
                    Some(format!("{oid}: {}", uasset_notice_line(notice)))
                }
                _ => None,
            },
        )
    }

    pub fn pending_uassets(&self) -> Vec<(String, DiffBlob)> {
        self.pending_media(Media::Uasset)
    }

    pub fn pending_sounds(&self) -> Vec<(String, DiffBlob)> {
        let mut pending = self.pending_media(Media::Sound);
        pending.retain(|(key, _)| matches!(self.sounds.get(key), Some(SoundPreview::Loading)));
        pending
    }

    pub fn sound_decks(&self) -> SoundDecks {
        self.sound_decks.clone()
    }

    fn pending_media(&self, media: Media) -> Vec<(String, DiffBlob)> {
        self.loaded
            .iter()
            .flat_map(|file| media_blobs(file, media))
            .map(|(key, blob)| (key.clone(), blob.clone()))
            .collect()
    }

    pub fn reset_sound(&mut self, key: &str) {
        if self.sounds.contains_key(key) {
            self.sounds.insert(key.to_owned(), SoundPreview::Loading);
        }
    }

    pub fn apply_sound(
        &mut self,
        generation: u64,
        key: &str,
        outcome: Result<LoadedSound>,
    ) -> DiffEffect {
        apply_blob_preview(
            (&self.gate, generation),
            &mut self.sounds,
            &key.to_owned(),
            outcome,
            |loaded| loaded,
            SoundPreview::Notice(SoundNotice::ReadFailed),
            |preview| match preview {
                SoundPreview::Notice(
                    notice @ SoundNotice::Refused(BlobRefusal::Unavailable { .. }),
                ) => Some(format!("{key}: {}", notice.line())),
                _ => None,
            },
        )
    }

    pub fn wanted(&self) -> Weak<()> {
        Arc::downgrade(&self.wanted)
    }

    fn supersede(&mut self) -> u64 {
        self.wanted = Arc::default();
        self.gate.begin()
    }

    pub fn generation(&self) -> u64 {
        self.gate.current()
    }

    pub fn layout(&self) -> DiffLayout {
        self.layout
    }

    pub fn set_layout(&mut self, layout: DiffLayout) {
        self.layout = layout;
        self.reflow();
    }

    pub fn ignore_whitespace(&self) -> bool {
        self.ignore_whitespace
    }

    pub fn toggle_ignore_whitespace(&mut self) {
        self.ignore_whitespace = !self.ignore_whitespace;
    }

    fn set_rows(&mut self, rows: Vec<DiffRow>) {
        self.flow.set_lines(rows.iter().map(row_chars).collect());
        self.table_extent = rows
            .iter()
            .filter_map(|row| match row {
                DiffRow::Table { line: TableLine::Head, sheet, .. } => {
                    Some((sheet.chars.iter().sum(), sheet.chars.len()))
                }
                _ => None,
            })
            .max_by(|left, right| {
                table_width_px(left.0, left.1).total_cmp(&table_width_px(right.0, right.1))
            });
        self.rows = rows;
    }

    pub fn flow(&self) -> &TextFlow {
        &self.flow
    }

    pub fn toggle_wrap(&mut self) {
        self.flow.toggle_wrap();
    }

    pub fn set_gutter_px(&self, gutter_px: f32) {
        self.gutter_px.set(gutter_px);
    }

    pub fn header_bounds(&self) -> &CanvasBounds {
        &self.header_bounds
    }

    pub fn header_menu(&self) -> Rc<Cell<bool>> {
        Rc::clone(&self.header_menu)
    }

    pub fn text_width_px(&self, list_px: f32) -> f32 {
        let fixed = theme::DIFF_BAR_WIDTH_PX
            + theme::DIFF_GUTTER_WIDTH_PX
            + theme::DIFF_MARKER_WIDTH_PX
            + self.gutter_px.get();
        match self.layout {
            DiffLayout::Unified => list_px - fixed - theme::DIFF_GUTTER_WIDTH_PX,
            DiffLayout::Split => list_px / 2.0 - fixed,
        }
    }

    pub fn wrap_columns(&self, list_px: f32) -> Option<usize> {
        self.flow.columns(self.text_width_px(list_px), theme::sized(theme::TYPE_ROW_SECONDARY_PX))
    }

    pub fn file_row(&self, file: usize) -> Option<usize> {
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, row)| matches!(row, DiffRow::File(_)))
            .nth(file)
            .map(|(row, _)| row)
    }

    pub fn row_heights(&self, list_px: f32) -> Rc<RowHeights> {
        self.flow.heights(theme::sized(theme::ROW_H_DENSE_PX), self.wrap_columns(list_px))
    }

    pub fn max_hscroll(&self, list_px: f32) -> f32 {
        let font_px = theme::sized(theme::TYPE_ROW_SECONDARY_PX);
        let text = self.flow.max_scroll(font_px, self.text_width_px(list_px));
        let table = self.table_extent.map(|(chars, columns)| {
            table_width_px(chars, columns) + theme::DIFF_MARKER_WIDTH_PX - list_px
        });
        table.into_iter().fold(text, f32::max)
    }

    pub fn has_tables(&self) -> bool {
        self.table_extent.is_some()
    }

    pub fn table_request(&self, file: usize) -> Option<TableRequest> {
        self.tables.request(self.files.get(file)?)
    }

    pub fn apply_table(
        &mut self,
        generation: u64,
        path: &str,
        sheet: Result<Arc<TableSheet>>,
    ) -> DiffEffect {
        if !self.gate.admits(generation) {
            return DiffEffect::Stale;
        }
        let settled = self.tables.admit(path, sheet);
        self.reflow();
        match settled {
            Ok(()) => DiffEffect::Applied,
            Err(error) => DiffEffect::Failed(error.to_string()),
        }
    }

    pub fn table_switch(&self, top: usize) -> Option<TableSwitch> {
        let index = self.file_index_at(top)?;
        self.tables.switch(index, self.files.get(index)?)
    }

    pub fn pinned_table(&self, top: usize) -> Option<(usize, &Arc<TableSheet>)> {
        match self.rows.get(top)? {
            DiffRow::Table { file, line: TableLine::Body(_) | TableLine::Gap { .. }, sheet } => {
                Some((*file, sheet))
            }
            _ => None,
        }
    }

    fn show_table(&mut self, file: usize, shown: bool) {
        if let Some(entry) = self.files.get(file) {
            self.tables.show(entry, shown);
            self.reflow();
        }
    }

    fn show_text(&mut self, path: &str) {
        if self.tables.hide(path) {
            self.reflow();
        }
    }

    fn composer_hunk(&self, files: &[Arc<DiffFile>]) -> Option<(usize, usize)> {
        let anchor = self.composer.as_ref()?;
        let ThreadSlot::Line { side, line, .. } = anchor.slot else {
            return None;
        };
        line_hunk(files, &anchor.path, side, line)
    }

    fn laid_out(&mut self, files: &[Arc<DiffFile>]) -> Vec<DiffRow> {
        if let Some(composing) = self.composer_hunk(files) {
            self.folded.remove(&composing);
        }
        let mut rows = flatten(
            files,
            &self.contexts,
            self.layout,
            self.anchoring,
            &mut self.tokens,
            &self.tables,
        );
        self.sources.recolor(&mut rows, files, self.gate.current());
        let mut rows =
            weave_threads(rows, files, &self.threads, &self.thread_ui, self.composer.as_ref());
        hide_folded(&mut rows, &self.folded);
        clip_long_lines(&mut rows, &self.whole_lines);
        rows
    }

    pub fn hunk_folded(&self, file: usize, hunk: usize) -> bool {
        self.folded.contains(&(file, hunk))
    }

    fn toggle_hunk_fold(&mut self, file: usize, hunk: usize) {
        if !self.folded.remove(&(file, hunk)) {
            self.folded.insert((file, hunk));
        }
        self.reflow();
    }

    pub fn fold(&mut self, file: usize, hunk: usize, intent: ContextIntent) {
        match intent {
            ContextIntent::Fold => self.toggle_hunk_fold(file, hunk),
            ContextIntent::FoldAll => self.toggle_all_folds(),
            ContextIntent::WholeLine { old } => {
                if let Ok(line) = u32::try_from(hunk) {
                    self.whole_lines.insert((file, old, Some(line)));
                    self.reflow();
                }
            }
            ContextIntent::ShowTable(shown) => self.show_table(file, shown),
            ContextIntent::TableRows => {
                if let Some(entry) = self.files.get(file) {
                    self.tables.open(entry, hunk);
                    self.reflow();
                }
            }
            ContextIntent::Expand(_) | ContextIntent::Less => {}
        }
    }

    pub fn has_hunks(&self) -> bool {
        self.files.iter().any(|file| !file.hunks.is_empty())
    }

    pub fn all_folded(&self) -> bool {
        let composing = self.composer_hunk(&self.files);
        let mut foldable = self.hunk_keys().filter(|key| Some(*key) != composing).peekable();
        foldable.peek().is_some() && foldable.all(|key| self.folded.contains(&key))
    }

    fn toggle_all_folds(&mut self) {
        self.folded = match self.all_folded() {
            true => BTreeSet::new(),
            false => self.hunk_keys().collect(),
        };
        self.reflow();
    }

    fn hunk_keys(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.files
            .iter()
            .enumerate()
            .flat_map(|(file, entry)| (0..entry.hunks.len()).map(move |hunk| (file, hunk)))
    }

    pub fn reveal_line(&mut self, path: &str, side: DiffSide, line: u32) -> Option<usize> {
        let file = self.files.iter().position(|file| file_path(file) == Some(path))?;
        self.show_text(path);
        if !self.files[file].has_provider_line_numbers() {
            return self.file_row(file);
        }
        let hunk = line_hunk(&self.files, path, side, line)?;
        if self.folded.remove(&hunk) {
            self.reflow();
        }
        self.rows.iter().position(|row| {
            let view = match (side, row) {
                (_, DiffRow::Unified(view)) => view,
                (DiffSide::Old, DiffRow::Split { old: Some(view), .. }) => view,
                (DiffSide::New, DiffRow::Split { new: Some(view), .. }) => view,
                _ => return false,
            };
            let number = match side {
                DiffSide::Old => view.old_lineno,
                DiffSide::New => view.new_lineno,
            };
            view.file == file && number == Some(line)
        })
    }

    pub fn set_review(&mut self, review: ReviewRevisions) {
        self.sources.set_review(review);
        self.source_revision += 1;
    }

    pub fn cached_source(
        &self,
        language: SyntaxLanguage,
        path: &str,
        side: DiffSide,
    ) -> Option<SourceSyntax> {
        let lookup = match side {
            DiffSide::Old => self.old_path_of(path)?,
            DiffSide::New => path,
        };
        self.sources.cached(language, lookup, side)
    }

    fn old_path_of(&self, new_path: &str) -> Option<&str> {
        self.loaded
            .iter()
            .find(|file| file.new_path.as_deref() == Some(new_path))?
            .old_path
            .as_deref()
    }

    pub fn source_revision(&self) -> u64 {
        self.source_revision
    }

    pub fn source_requests(&mut self) -> Vec<SourceRequest> {
        self.sources.pending(&self.files, self.gate.current())
    }

    pub fn apply_sources(&mut self, outcome: Result<ParsedSources>) -> DiffEffect {
        let admitted = outcome.and_then(|parsed| self.sources.admit(parsed));
        self.source_revision += 1;
        self.reflow();
        match admitted {
            Ok(()) => DiffEffect::Applied,
            Err(error) => DiffEffect::Failed(error.to_string()),
        }
    }

    pub fn set_threads(&mut self, threads: Vec<Arc<ReviewThread>>) {
        self.thread_ui = self.thread_ui.carried_over(&self.threads, &threads);
        self.threads = threads;
        self.revealed = None;
        self.reflow();
    }

    pub fn recolor_threads(&mut self, threads: Vec<Arc<ReviewThread>>) {
        self.threads = threads;
        self.reflow();
    }

    pub fn set_composer(&mut self, composer: Option<ThreadAnchor>) {
        if let Some(anchor) = &composer {
            self.show_text(&anchor.path);
        }
        if self.composer != composer {
            self.composer = composer;
            self.reflow();
        }
    }

    pub fn set_draft_marks(&mut self, marks: Vec<ThreadAnchor>) {
        self.draft_marks = marks;
        self.refresh_marked();
    }

    pub fn set_revealed(&mut self, anchor: Option<ThreadAnchor>) {
        if let Some(anchor) = &anchor {
            self.show_text(&anchor.path);
        }
        self.revealed = anchor;
        self.refresh_marked();
    }

    fn refresh_marked(&mut self) {
        let marks = self.draft_marks.iter().chain(self.revealed.iter());
        self.marked = marked_lines(&self.rows, &self.files, marks);
    }

    pub fn thread_ui(&self) -> &ThreadUi {
        &self.thread_ui
    }

    pub fn bridge_comment(&mut self, id: String, bridge: shared_types::agent_bus::BusReviewBridge) {
        self.thread_ui.bridge_comment(id, bridge);
        self.reflow();
    }

    pub fn expand_thread(&mut self, thread: usize) {
        let open = self
            .threads
            .get(thread)
            .is_some_and(|candidate| self.thread_ui.is_open(candidate, thread));
        if !open {
            self.toggle_thread(thread);
        }
    }

    pub fn toggle_thread(&mut self, thread: usize) {
        self.thread_ui.flip(thread);
        self.reflow();
    }

    pub fn set_viewer(&mut self, login: Option<String>) {
        self.thread_ui.set_viewer(login);
        self.reflow();
    }

    pub fn list_threads(&mut self, intent: ThreadListIntent) {
        self.thread_ui.apply(intent, &self.threads);
        self.reflow();
    }

    pub fn toggle_minimized(&mut self, thread: usize, comment: usize) {
        self.thread_ui.toggle_expanded(thread, comment);
        self.reflow();
    }

    pub fn ask_comment(&mut self, thread: usize, prompt: CommentPrompt) {
        self.thread_ui.ask(thread, prompt);
        self.reflow();
    }

    pub fn dismiss_prompt(&mut self) {
        self.thread_ui.dismiss();
        self.reflow();
    }

    fn reflow(&mut self) {
        let files = std::mem::take(&mut self.files);
        let rows = self.laid_out(&files);
        self.files = files;
        self.set_rows(rows);
        self.refresh_marked();
    }

    fn gap_mut(&mut self, file: usize, gap: usize) -> Option<&mut ContextGap> {
        self.contexts.get_mut(file)?.as_mut()?.get_mut(gap)
    }

    pub fn begin_context(
        &mut self,
        file: usize,
        gap: usize,
        direction: ContextDirection,
    ) -> Result<ContextLoad> {
        let context =
            self.files.get(file).and_then(|entry| entry.context.clone()).ok_or_else(refusal)?;
        let request = self.gap_mut(file, gap).ok_or_else(refusal)?.request(&context, direction)?;
        if direction == ContextDirection::Down {
            self.folded.remove(&(file, gap.saturating_sub(1)));
        }
        self.context_token += 1;
        let token = self.context_token;
        self.gap_mut(file, gap).ok_or_else(refusal)?.loading = Some(token);
        self.reflow();
        Ok(ContextLoad { generation: self.gate.current(), token, file, gap, direction, request })
    }

    pub fn apply_context(
        &mut self,
        load: &ContextLoad,
        outcome: Result<Vec<DiffLine>>,
    ) -> DiffEffect {
        if !self.gate.admits(load.generation) {
            return DiffEffect::Stale;
        }
        let Some(gap) =
            self.gap_mut(load.file, load.gap).filter(|gap| gap.loading == Some(load.token))
        else {
            return DiffEffect::Stale;
        };
        gap.loading = None;
        let settled =
            match outcome.and_then(|lines| gap.extend(&load.request, load.direction, lines)) {
                Ok(()) => DiffEffect::Applied,
                Err(error) => DiffEffect::Failed(error.to_string()),
            };
        self.reflow();
        settled
    }

    pub fn less_context(&mut self, file: usize, gap: usize) -> Result<()> {
        let original = self
            .files
            .get(file)
            .and_then(|file| initial_gaps(file))
            .and_then(|mut gaps| (gap < gaps.len()).then(|| gaps.swap_remove(gap)))
            .ok_or_else(refusal)?;
        *self.gap_mut(file, gap).ok_or_else(refusal)? = original;
        self.reflow();
        Ok(())
    }

    pub fn less_all_context(&mut self) {
        self.contexts = self.files.iter().map(|file| initial_gaps(file)).collect();
        self.reflow();
    }

    pub fn has_expanded_context(&self) -> bool {
        self.contexts.iter().flatten().flatten().any(ContextGap::expanded)
    }

    pub fn status(&self) -> DiffStatus {
        self.status
    }

    pub fn subject(&self) -> Option<&str> {
        self.subject.as_deref()
    }

    pub fn old_path(&self, file: usize) -> Option<&str> {
        self.files.get(file)?.old_path.as_deref()
    }

    pub fn new_path(&self, file: usize) -> Option<&str> {
        self.files.get(file)?.new_path.as_deref()
    }

    pub fn new_blob_oid(&self, file: usize) -> Option<&str> {
        self.files.get(file)?.new_blob.as_ref()?.oid.as_deref()
    }

    pub fn listed_path(&self, index: usize) -> Option<&str> {
        self.loaded.get(index)?.new_path.as_deref()
    }

    pub fn new_paths(&self) -> Vec<String> {
        self.loaded.iter().filter_map(|file| file.new_path.clone()).collect()
    }

    pub fn file_titles(&self) -> impl Iterator<Item = &SharedString> {
        self.entries.iter().map(|entry| &entry.title)
    }

    pub fn stored_with_lfs(&self, file: usize) -> bool {
        self.files.get(file).is_some_and(|file| lfs_status(file).is_some())
    }

    pub fn file_entries(&self) -> &[FileEntry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn pinned_header(&self, top: usize) -> Option<&SharedString> {
        if matches!(self.rows.get(top)?, DiffRow::Hunk { .. }) {
            return None;
        }
        for row in self.rows.get(..=top)?.iter().rev() {
            match row {
                DiffRow::Hunk { file, header, .. } => {
                    let hunks = self.files.get(*file)?.hunks.len();
                    return (hunks >= theme::DIFF_STICKY_MIN_HUNKS).then_some(header);
                }
                DiffRow::File(_) => return None,
                _ => {}
            }
        }
        None
    }

    fn hunk_rows(&self) -> impl Iterator<Item = usize> + '_ {
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, row)| matches!(row, DiffRow::Hunk { .. }))
            .map(|(index, _)| index)
    }

    fn file_index_at(&self, top: usize) -> Option<usize> {
        let end = top.min(self.rows.len().checked_sub(1)?);
        let file =
            self.rows.get(..=end)?.iter().filter(|row| matches!(row, DiffRow::File(_))).count();
        file.checked_sub(1)
    }

    pub fn file_stats_at(&self, top: usize) -> Option<FileStats> {
        let shown = self.file_index_at(top)?;
        Some(self.entries.get(self.focused().or(Some(shown))?)?.stats)
    }

    pub fn file_paths_at(&self, top: usize) -> Option<FilePaths<'_>> {
        let index = self.file_index_at(top)?;
        let (old, new) = (self.old_path(index), self.new_path(index));
        let current = new.or(old)?;
        let name_start = current.rfind(PATH_SEPARATOR).map_or(0, |at| at + PATH_SEPARATOR.len());
        let (directory, name) = current.split_at(name_start);
        Some(FilePaths {
            directory,
            name,
            renamed_from: old.filter(|old| new.is_some_and(|new| new != *old)),
        })
    }

    pub fn hunk_step(&self, top: usize, forward: bool) -> Option<usize> {
        let mut rows = self.hunk_rows();
        if forward { rows.find(|row| *row > top) } else { rows.take_while(|row| *row < top).last() }
    }

    pub fn hunk_position(&self, top: usize) -> Option<(usize, usize)> {
        let total = self.hunk_rows().count();
        if total == 0 {
            return None;
        }
        Some((self.hunk_rows().take_while(|row| *row <= top).count().max(1), total))
    }

    pub fn thread_row(&self, thread: usize) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| matches!(row, DiffRow::Thread { block, .. } if block.id == thread))
    }

    pub fn reveal_file(&mut self, path: &str) -> FileLocation {
        let named = |shown: &str| shown == path || (path.ends_with('/') && shown.starts_with(path));
        let listed = self.entries.iter().find(|entry| named(entry.path.as_ref()));
        if let Some(listed) = listed.map(|entry| entry.path.clone()) {
            let before = self.focused();
            self.focus = Some(listed);
            if self.focused() != before {
                self.present();
            }
        }
        let file =
            self.files.iter().position(|file| named(&current_path(&file.old_path, &file.new_path)));
        let row = file.and_then(|file| self.file_row(file));
        match (row, self.status) {
            (Some(row), _) => FileLocation::Row(row),
            (None, DiffStatus::Loading | DiffStatus::TooLarge) => FileLocation::Pending,
            (None, _) => FileLocation::Missing,
        }
    }

    pub fn visible(&self, window: Range<usize>) -> &[DiffRow] {
        let end = window.end.min(self.rows.len());
        let start = window.start.min(end);
        &self.rows[start..end]
    }

    pub fn preview(&self, picture: Option<&PictureId>) -> Option<&ImagePreview> {
        self.images.get(picture?)
    }

    pub fn uasset_preview(&self, oid: Option<&str>) -> Option<&UassetPreview> {
        self.uassets.get(oid?)
    }

    pub fn sound_preview(&self, key: Option<&str>) -> Option<&SoundPreview> {
        self.sounds.get(key?)
    }
}
