use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use gpui::{Image, ImageFormat};
use shared_errors::Result;
use shared_types::{
    DiffBlob, DiffFile, DiffFileStatus, DiffHunk, DiffLine, DiffLineOrigin, ImageBlobRead,
};

use crate::copy;
use crate::model::LoadGate;
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiffLayout {
    #[default]
    Unified,
    Split,
}

impl DiffLayout {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unified => copy::DIFF_LAYOUT_UNIFIED,
            Self::Split => copy::DIFF_LAYOUT_SPLIT,
        }
    }

    pub fn other(self) -> Self {
        match self {
            Self::Unified => Self::Split,
            Self::Split => Self::Unified,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffStatus {
    Idle,
    Loading,
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffRow {
    File(usize),
    Hunk { file: usize, hunk: usize },
    Unified { file: usize, hunk: usize, line: usize },
    Split { file: usize, hunk: usize, old: Option<usize>, new: Option<usize> },
    Binary(usize),
    ImageSlice { file: usize, slice: usize },
}

#[derive(Clone, Copy)]
pub enum SplitSide<'a> {
    Empty,
    Line(&'a DiffLine),
    Missing,
}

#[derive(Clone, Copy)]
pub enum DiffRowView<'a> {
    File(&'a DiffFile),
    Hunk { file: usize, hunk: usize, header: &'a str },
    Unified(&'a DiffLine),
    Split { old: SplitSide<'a>, new: SplitSide<'a> },
    Binary,
    ImageSlice { slice: usize, before: Option<&'a ImagePreview>, after: Option<&'a ImagePreview> },
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffEffect {
    Stale,
    Applied,
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageNotice {
    Loading,
    TooLarge,
    Unsupported,
    Unavailable,
}

impl ImageNotice {
    pub fn line(self) -> &'static str {
        match self {
            Self::Loading => copy::IMAGE_LOADING,
            Self::TooLarge => copy::IMAGE_TOO_LARGE,
            Self::Unsupported => copy::IMAGE_UNSUPPORTED,
            Self::Unavailable => copy::IMAGE_UNAVAILABLE,
        }
    }
}

#[derive(Clone)]
pub enum ImagePreview {
    Ready(Arc<Image>),
    Notice(ImageNotice),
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

pub fn image_preview(read: ImageBlobRead) -> ImagePreview {
    match read {
        ImageBlobRead::Ready { mime_type, bytes, .. } => match image_format(&mime_type) {
            Some(format) => ImagePreview::Ready(Arc::new(Image::from_bytes(format, bytes))),
            None => ImagePreview::Notice(ImageNotice::Unsupported),
        },
        ImageBlobRead::TooLarge { .. } => ImagePreview::Notice(ImageNotice::TooLarge),
        ImageBlobRead::Unsupported { .. } => ImagePreview::Notice(ImageNotice::Unsupported),
        ImageBlobRead::Unavailable => ImagePreview::Notice(ImageNotice::Unavailable),
    }
}

pub fn status_label(status: DiffFileStatus) -> &'static str {
    match status {
        DiffFileStatus::Added => copy::STATUS_ADDED,
        DiffFileStatus::Modified => copy::STATUS_MODIFIED,
        DiffFileStatus::Deleted => copy::STATUS_DELETED,
        DiffFileStatus::Renamed => copy::STATUS_RENAMED,
        DiffFileStatus::Copied => copy::STATUS_COPIED,
    }
}

pub fn file_title(file: &DiffFile) -> String {
    match (&file.old_path, &file.new_path) {
        (Some(old), Some(new)) if old != new => format!("{old}{}{new}", copy::RENAME_ARROW),
        (_, Some(path)) | (Some(path), None) => path.clone(),
        (None, None) => String::new(),
    }
}

pub fn line_text(line: &DiffLine) -> &str {
    line.content.trim_end_matches(['\r', '\n'])
}

fn blob_oids(file: &DiffFile) -> impl Iterator<Item = &String> {
    [&file.old_blob, &file.new_blob]
        .into_iter()
        .flatten()
        .filter_map(|blob: &DiffBlob| blob.oid.as_ref())
}

fn flush_pairs(
    rows: &mut Vec<DiffRow>,
    file: usize,
    hunk: usize,
    removed: &mut Vec<usize>,
    added: &mut Vec<usize>,
) {
    for slot in 0..removed.len().max(added.len()) {
        rows.push(DiffRow::Split {
            file,
            hunk,
            old: removed.get(slot).copied(),
            new: added.get(slot).copied(),
        });
    }
    removed.clear();
    added.clear();
}

fn push_split(rows: &mut Vec<DiffRow>, file: usize, hunk: usize, body: &DiffHunk) {
    let mut removed = Vec::new();
    let mut added = Vec::new();
    for (line, entry) in body.lines.iter().enumerate() {
        match entry.origin {
            DiffLineOrigin::Context => {
                flush_pairs(rows, file, hunk, &mut removed, &mut added);
                rows.push(DiffRow::Split { file, hunk, old: Some(line), new: Some(line) });
            }
            DiffLineOrigin::Deletion => removed.push(line),
            DiffLineOrigin::Addition => added.push(line),
        }
    }
    flush_pairs(rows, file, hunk, &mut removed, &mut added);
}

pub fn flatten(files: &[DiffFile], layout: DiffLayout) -> Vec<DiffRow> {
    let mut rows = Vec::new();
    for (file, entry) in files.iter().enumerate() {
        rows.push(DiffRow::File(file));
        if entry.binary {
            if blob_oids(entry).next().is_some() {
                rows.extend(
                    (0..theme::DIFF_IMAGE_BLOCK_ROWS)
                        .map(|slice| DiffRow::ImageSlice { file, slice }),
                );
            } else {
                rows.push(DiffRow::Binary(file));
            }
        }
        for (hunk, body) in entry.hunks.iter().enumerate() {
            rows.push(DiffRow::Hunk { file, hunk });
            match layout {
                DiffLayout::Unified => {
                    rows.extend((0..body.lines.len()).map(|line| DiffRow::Unified {
                        file,
                        hunk,
                        line,
                    }))
                }
                DiffLayout::Split => push_split(&mut rows, file, hunk, body),
            }
        }
    }
    rows
}

pub struct DiffModel {
    gate: LoadGate,
    layout: DiffLayout,
    status: DiffStatus,
    files: Vec<DiffFile>,
    rows: Vec<DiffRow>,
    images: HashMap<String, ImagePreview>,
    subject: Option<String>,
}

impl Default for DiffModel {
    fn default() -> Self {
        Self {
            gate: LoadGate::default(),
            layout: DiffLayout::default(),
            status: DiffStatus::Idle,
            files: Vec::new(),
            rows: Vec::new(),
            images: HashMap::new(),
            subject: None,
        }
    }
}

impl DiffModel {
    pub fn begin(&mut self, subject: &str) -> u64 {
        self.status = DiffStatus::Loading;
        self.subject = Some(subject.to_owned());
        self.files.clear();
        self.rows.clear();
        self.images.clear();
        self.gate.begin()
    }

    pub fn apply(&mut self, generation: u64, outcome: Result<Vec<DiffFile>>) -> DiffEffect {
        if !self.gate.admits(generation) {
            return DiffEffect::Stale;
        }
        match outcome {
            Ok(files) => {
                self.images = files
                    .iter()
                    .flat_map(blob_oids)
                    .map(|oid| (oid.clone(), ImagePreview::Notice(ImageNotice::Loading)))
                    .collect();
                self.rows = flatten(&files, self.layout);
                self.files = files;
                self.status = DiffStatus::Ready;
                DiffEffect::Applied
            }
            Err(error) => {
                self.status = DiffStatus::Idle;
                DiffEffect::Failed(error.to_string())
            }
        }
    }

    pub fn apply_image(
        &mut self,
        generation: u64,
        oid: &str,
        outcome: Result<ImageBlobRead>,
    ) -> DiffEffect {
        if !self.gate.admits(generation) {
            return DiffEffect::Stale;
        }
        match outcome {
            Ok(read) => {
                self.images.insert(oid.to_owned(), image_preview(read));
                DiffEffect::Applied
            }
            Err(error) => {
                self.images.insert(oid.to_owned(), ImagePreview::Notice(ImageNotice::Unavailable));
                DiffEffect::Failed(error.to_string())
            }
        }
    }

    pub fn pending_images(&self) -> Vec<String> {
        self.images.keys().cloned().collect()
    }

    pub fn generation(&self) -> u64 {
        self.gate.current()
    }

    pub fn layout(&self) -> DiffLayout {
        self.layout
    }

    pub fn set_layout(&mut self, layout: DiffLayout) {
        self.layout = layout;
        self.rows = flatten(&self.files, layout);
    }

    pub fn status(&self) -> DiffStatus {
        self.status
    }

    pub fn subject(&self) -> Option<&str> {
        self.subject.as_deref()
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn visible(&self, window: Range<usize>) -> Vec<DiffRowView<'_>> {
        let end = window.end.min(self.rows.len());
        let start = window.start.min(end);
        self.rows[start..end].iter().map(|row| self.view(*row)).collect()
    }

    fn view(&self, row: DiffRow) -> DiffRowView<'_> {
        match row {
            DiffRow::File(file) => {
                self.files.get(file).map_or(DiffRowView::Missing, DiffRowView::File)
            }
            DiffRow::Hunk { file, hunk } => {
                self.hunk(file, hunk).map_or(DiffRowView::Missing, |body| DiffRowView::Hunk {
                    file,
                    hunk,
                    header: body.header.trim_end(),
                })
            }
            DiffRow::Unified { file, hunk, line } => {
                self.line(file, hunk, line).map_or(DiffRowView::Missing, DiffRowView::Unified)
            }
            DiffRow::Split { file, hunk, old, new } => DiffRowView::Split {
                old: self.side(file, hunk, old),
                new: self.side(file, hunk, new),
            },
            DiffRow::Binary(_) => DiffRowView::Binary,
            DiffRow::ImageSlice { file, slice } => match self.files.get(file) {
                Some(entry) => DiffRowView::ImageSlice {
                    slice,
                    before: self.preview(entry.old_blob.as_ref()),
                    after: self.preview(entry.new_blob.as_ref()),
                },
                None => DiffRowView::Missing,
            },
        }
    }

    fn side(&self, file: usize, hunk: usize, index: Option<usize>) -> SplitSide<'_> {
        match index {
            None => SplitSide::Empty,
            Some(line) => self.line(file, hunk, line).map_or(SplitSide::Missing, SplitSide::Line),
        }
    }

    fn hunk(&self, file: usize, hunk: usize) -> Option<&DiffHunk> {
        self.files.get(file)?.hunks.get(hunk)
    }

    fn line(&self, file: usize, hunk: usize, line: usize) -> Option<&DiffLine> {
        self.hunk(file, hunk)?.lines.get(line)
    }

    fn preview(&self, blob: Option<&DiffBlob>) -> Option<&ImagePreview> {
        self.images.get(blob?.oid.as_ref()?)
    }
}
