use crate::model::{Emphasis, SyntaxLanguage, diff_text, text_emphases};

const FENCE_MARK: char = '`';
const FENCE_MIN_LENGTH: usize = 3;
const FENCE_MAX_INDENT: usize = 3;
const SUGGESTION_INFO: &str = "suggestion";
const MERMAID_INFO: &str = "mermaid";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodySegment {
    Markdown(String),
    Suggestion {
        original: Vec<String>,
        suggested: Vec<String>,
        original_emphases: Vec<Emphasis>,
        suggested_emphases: Vec<Emphasis>,
    },
    Diagram {
        source: String,
    },
}

fn line_emphases(language: Option<SyntaxLanguage>, lines: &[String]) -> Vec<Emphasis> {
    let texts: Vec<_> = lines.iter().map(|line| diff_text(line)).collect();
    text_emphases(language, texts.iter().map(|text| text.as_ref()))
}

fn suggestion(
    original: Vec<String>,
    suggested: Vec<String>,
    language: Option<SyntaxLanguage>,
) -> BodySegment {
    BodySegment::Suggestion {
        original_emphases: line_emphases(language, &original),
        suggested_emphases: line_emphases(language, &suggested),
        original,
        suggested,
    }
}

fn fence_length(line: &str) -> usize {
    line.chars().take_while(|mark| *mark == FENCE_MARK).count()
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FenceKind {
    Suggestion,
    Diagram,
}

fn opening_fence(line: &str) -> Option<(usize, FenceKind)> {
    if indent(line) > FENCE_MAX_INDENT {
        return None;
    }
    let trimmed = line.trim();
    let length = fence_length(trimmed);
    let info = trimmed.get(length..)?;
    let kind = match info.trim() {
        SUGGESTION_INFO => FenceKind::Suggestion,
        MERMAID_INFO => FenceKind::Diagram,
        _ => return None,
    };
    (length >= FENCE_MIN_LENGTH).then_some((length, kind))
}

fn closes_fence(line: &str, opened: usize) -> bool {
    let trimmed = line.trim();
    let length = fence_length(trimmed);
    indent(line) <= FENCE_MAX_INDENT && length >= opened && length == trimmed.len()
}

fn flush_prose(segments: &mut Vec<BodySegment>, prose: &mut Vec<&str>) {
    if prose.iter().any(|line| !line.trim().is_empty()) {
        segments.push(BodySegment::Markdown(prose.join("\n")));
    }
    prose.clear();
}

struct OpenFence<'a> {
    length: usize,
    kind: FenceKind,
    opener: &'a str,
    content: Vec<&'a str>,
}

pub fn body_segments(body: &str) -> Vec<BodySegment> {
    let mut segments = Vec::new();
    let mut prose: Vec<&str> = Vec::new();
    let mut open: Option<OpenFence<'_>> = None;
    for line in body.lines() {
        match open.take() {
            None => match opening_fence(line) {
                Some((length, kind)) => {
                    open = Some(OpenFence { length, kind, opener: line, content: Vec::new() })
                }
                None => prose.push(line),
            },
            Some(mut fence) => {
                if closes_fence(line, fence.length) {
                    flush_prose(&mut segments, &mut prose);
                    segments.push(match fence.kind {
                        FenceKind::Suggestion => suggestion(
                            Vec::new(),
                            fence.content.into_iter().map(str::to_owned).collect(),
                            None,
                        ),
                        FenceKind::Diagram => {
                            BodySegment::Diagram { source: fence.content.join("\n") }
                        }
                    });
                } else {
                    fence.content.push(line);
                    open = Some(fence);
                }
            }
        }
    }
    if let Some(fence) = open {
        prose.push(fence.opener);
        prose.extend(fence.content);
    }
    flush_prose(&mut segments, &mut prose);
    segments
}

pub fn suggestion_block(lines: &[String]) -> String {
    let fence = FENCE_MARK.to_string().repeat(
        lines
            .iter()
            .map(|line| fence_length(line.trim()))
            .max()
            .map_or(FENCE_MIN_LENGTH, |longest| (longest + 1).max(FENCE_MIN_LENGTH)),
    );
    let mut block = format!("{fence}{SUGGESTION_INFO}\n");
    for line in lines {
        block.push_str(line);
        block.push('\n');
    }
    block.push_str(&fence);
    block
}

pub fn anchor_segments(
    segments: Vec<BodySegment>,
    anchored: Option<&[String]>,
    language: Option<SyntaxLanguage>,
) -> Vec<BodySegment> {
    if anchored.is_none() && language.is_none() {
        return segments;
    }
    segments
        .into_iter()
        .map(|segment| match segment {
            BodySegment::Suggestion { original, suggested, .. } => {
                suggestion(anchored.map_or(original, <[String]>::to_vec), suggested, language)
            }
            markdown => markdown,
        })
        .collect()
}
