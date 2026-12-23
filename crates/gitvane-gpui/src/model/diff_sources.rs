use shared_errors::Result;
use shared_types::{DiffEncoding, DiffFile, DiffFileStatus, DiffLineOrigin, DiffSide, DiffTarget};

use crate::model::diff::DiffRow;
use crate::model::diff_syntax::{SourceSyntax, SyntaxLanguage, syntax_language};
use crate::model::recency_cache::RecencyCache;
use crate::theme;

const SIDES: [DiffSide; 2] = [DiffSide::Old, DiffSide::New];

pub type ParsedSources = Vec<(String, Result<Option<SourceSyntax>>)>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceOrigin {
    Blob(String),
    WorkingFile(String),
    Revision { revision: String, path: String },
    ForkPoint { base: String, head: String, path: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewRevisions {
    pub base: Option<String>,
    pub head: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRequest {
    pub key: String,
    pub language: SyntaxLanguage,
    pub origin: SourceOrigin,
}

impl ReviewRevisions {
    fn origin(&self, file: &DiffFile, side: DiffSide) -> Option<(String, SourceOrigin)> {
        let head = &self.head;
        Some(match side {
            DiffSide::Old => {
                let (base, path) = (self.base.clone()?, file.old_path.clone()?);
                let key = format!("{base}...{head}:{path}");
                (key, SourceOrigin::ForkPoint { base, head: head.clone(), path })
            }
            DiffSide::New => {
                let path = file.new_path.clone()?;
                (format!("{head}:{path}"), SourceOrigin::Revision { revision: head.clone(), path })
            }
        })
    }
}

fn request(
    file: &DiffFile,
    side: DiffSide,
    generation: u64,
    review: Option<&ReviewRevisions>,
) -> Option<SourceRequest> {
    let partial = !matches!(file.status, DiffFileStatus::Added | DiffFileStatus::Deleted);
    let textual = matches!(file.encoding, None | Some(DiffEncoding::Utf8 | DiffEncoding::Utf8Bom));
    if file.binary || !partial || !textual {
        return None;
    }
    let language = [&file.new_path, &file.old_path]
        .into_iter()
        .flatten()
        .find_map(|path| syntax_language(path))?;
    let Some(context) = &file.context else {
        let (identity, origin) = review?.origin(file, side)?;
        return Some(SourceRequest { key: format!("{language}:{identity}"), language, origin });
    };
    let blob = match side {
        DiffSide::Old => file.old_blob.as_ref(),
        DiffSide::New => file.new_blob.as_ref(),
    }?;
    if usize::try_from(blob.bytes).ok()? > theme::SYNTAX_SIDE_BYTES_LIMIT {
        return None;
    }
    let working = side == DiffSide::New
        && matches!(context.target, DiffTarget::WorkdirToIndex | DiffTarget::TreeToWorkdir { .. });
    let (identity, origin) = if working {
        let path = file.new_path.clone()?;
        (format!("{generation}:{path}"), SourceOrigin::WorkingFile(path))
    } else {
        let oid = blob.oid.clone()?;
        (oid.clone(), SourceOrigin::Blob(oid))
    };
    Some(SourceRequest { key: format!("{language}:{identity}"), language, origin })
}

pub struct SourceColors {
    held: RecencyCache<String, Option<SourceSyntax>>,
    review: Option<ReviewRevisions>,
}

impl Default for SourceColors {
    fn default() -> Self {
        Self { held: RecencyCache::new(theme::SYNTAX_SOURCES_CAPACITY), review: None }
    }
}

impl SourceColors {
    pub(super) fn set_review(&mut self, review: ReviewRevisions) {
        self.review = Some(review);
    }

    pub(super) fn cached(
        &self,
        language: SyntaxLanguage,
        path: &str,
        side: DiffSide,
    ) -> Option<SourceSyntax> {
        let review = self.review.as_ref()?;
        let identity = match side {
            DiffSide::Old => format!("{}...{}:{path}", review.base.as_ref()?, review.head),
            DiffSide::New => format!("{}:{path}", review.head),
        };
        self.held.peek(&format!("{language}:{identity}")).flatten()
    }

    pub(super) fn pending(
        &mut self,
        files: &[impl AsRef<DiffFile>],
        generation: u64,
    ) -> Vec<SourceRequest> {
        let wanted: Vec<SourceRequest> = files
            .iter()
            .flat_map(|file| {
                SIDES.map(|side| request(file.as_ref(), side, generation, self.review.as_ref()))
            })
            .flatten()
            .take(theme::SYNTAX_SOURCES_CAPACITY)
            .collect();
        self.held.protect(wanted.iter().map(|entry| entry.key.clone()).collect());
        wanted.into_iter().filter(|entry| self.held.get(&entry.key).is_none()).collect()
    }

    pub(super) fn admit(&mut self, parsed: ParsedSources) -> Result<()> {
        let mut outcome = Ok(());
        for (key, source) in parsed {
            match source {
                Ok(source) => self.held.admit(key, source),
                Err(error) => outcome = Err(error),
            }
        }
        outcome
    }

    pub(super) fn recolor(
        &mut self,
        rows: &mut [DiffRow],
        files: &[impl AsRef<DiffFile>],
        generation: u64,
    ) {
        let sources: Vec<[Option<SourceSyntax>; 2]> = files
            .iter()
            .map(|file| {
                SIDES.map(|side| {
                    let wanted = request(file.as_ref(), side, generation, self.review.as_ref())?;
                    self.held.get(&wanted.key).flatten()
                })
            })
            .collect();
        for row in rows {
            let views = match row {
                DiffRow::Unified(view) => {
                    let side = usize::from(view.origin != DiffLineOrigin::Deletion);
                    [Some((view, side)), None]
                }
                DiffRow::Split { old, new } => {
                    [old.as_mut().map(|view| (view, 0)), new.as_mut().map(|view| (view, 1))]
                }
                _ => [None, None],
            };
            for (view, side) in views.into_iter().flatten() {
                let source = sources.get(view.file).and_then(|sides| sides[side].as_ref());
                let line = [view.old_lineno, view.new_lineno][side];
                if let Some((source, line)) = source.zip(line)
                    && let Some(emphasis) = view.emphasis.sourced(source, line, &view.text)
                {
                    view.emphasis = emphasis;
                }
            }
        }
    }
}
