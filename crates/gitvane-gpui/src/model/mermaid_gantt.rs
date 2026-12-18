use chrono::{Datelike, NaiveDate};

use crate::model::Vertex;
use crate::model::mermaid_flowchart::{
    DiagramShape, MermaidError, PlacedNode, content_lines, split_while,
};
use crate::model::mermaid_sequence::{DiagramLayout, checked_label, text_width};
use crate::theme;

const HEADER: &str = "gantt";
const TITLE_KEYWORD: &str = "title";
const SECTION_KEYWORD: &str = "section";
const DATE_FORMAT_KEYWORD: &str = "dateFormat";
const SUPPORTED_DATE_FORMAT: &str = "YYYY-MM-DD";
const PARSE_DATE_FORMAT: &str = "%Y-%m-%d";
const IGNORED_KEYWORDS: [&str; 3] = ["axisFormat", "todayMarker", "tickInterval"];
const TAGS: [&str; 4] = ["done", "active", "crit", "milestone"];
const AFTER_KEYWORD: &str = "after";
const TASK_SEPARATOR: char = ':';
const FIELD_SEPARATOR: char = ',';
const DAY_UNIT: &str = "d";
const WEEK_UNIT: &str = "w";
const DAYS_PER_WEEK: i64 = 7;
const DATE_SEPARATOR: char = '-';

enum Row {
    Section(String),
    Task { name: String, start: i64, end: i64 },
}

#[derive(Default)]
struct Chart {
    title: Option<String>,
    rows: Vec<Row>,
    ids: Vec<(String, i64)>,
    last_end: Option<i64>,
}

fn date(token: &str) -> Result<i64, MermaidError> {
    NaiveDate::parse_from_str(token, PARSE_DATE_FORMAT)
        .map(|day| i64::from(day.num_days_from_ce()))
        .map_err(|_| MermaidError::Malformed)
}

fn duration(token: &str) -> Result<Option<i64>, MermaidError> {
    let (digits, unit) = split_while(token, |character| character.is_ascii_digit());
    if digits.is_empty() || unit.starts_with(DATE_SEPARATOR) {
        return Ok(None);
    }
    let count = digits.parse::<i64>().map_err(|_| MermaidError::Malformed)?;
    match unit {
        DAY_UNIT => Ok(Some(count)),
        WEEK_UNIT => count.checked_mul(DAYS_PER_WEEK).map(Some).ok_or(MermaidError::TooLarge),
        _ => Err(MermaidError::Unsupported),
    }
}

impl Chart {
    fn start_of(&self, token: Option<&str>) -> Result<i64, MermaidError> {
        let Some(token) = token else {
            return self.last_end.ok_or(MermaidError::Malformed);
        };
        let Some(after) = token.strip_prefix(AFTER_KEYWORD).filter(|a| a.starts_with(' ')) else {
            return date(token);
        };
        let mut latest: Option<i64> = None;
        for wanted in after.split_whitespace() {
            let known = self.ids.iter().find(|(id, _)| id == wanted);
            let end = known.map(|(_, end)| *end).ok_or(MermaidError::Malformed)?;
            latest = latest.max(Some(end));
        }
        latest.ok_or(MermaidError::Malformed)
    }

    fn task(&mut self, line: &str) -> Result<(), MermaidError> {
        if self.rows.len() >= theme::DIAGRAM_MAX_NODES {
            return Err(MermaidError::TooLarge);
        }
        let (name, spec) = line.split_once(TASK_SEPARATOR).ok_or(MermaidError::Malformed)?;
        let fields: Vec<&str> =
            spec.split(FIELD_SEPARATOR).map(str::trim).filter(|f| !TAGS.contains(f)).collect();
        let (id, start, end) = match fields.as_slice() {
            [end] => (None, None, *end),
            [start, end] => (None, Some(*start), *end),
            [id, start, end] => (Some(*id), Some(*start), *end),
            _ => return Err(MermaidError::Malformed),
        };
        let start = self.start_of(start)?;
        let end = match duration(end)? {
            Some(days) => start.checked_add(days).ok_or(MermaidError::TooLarge)?,
            None => date(end)?,
        };
        if end < start {
            return Err(MermaidError::Malformed);
        }
        end.checked_sub(start).ok_or(MermaidError::TooLarge)?;
        if let Some(id) = id {
            if id.is_empty() || self.ids.iter().any(|(known, _)| known == id) {
                return Err(MermaidError::Malformed);
            }
            self.ids.push((id.to_owned(), end));
        }
        self.last_end = Some(end);
        self.rows.push(Row::Task { name: checked_label(name)?, start, end });
        Ok(())
    }

    fn statement(&mut self, line: &str) -> Result<(), MermaidError> {
        let (word, rest) = split_while(line, |character| !character.is_whitespace());
        match word {
            TITLE_KEYWORD => self.title = Some(checked_label(rest)?),
            SECTION_KEYWORD => self.rows.push(Row::Section(checked_label(rest)?)),
            DATE_FORMAT_KEYWORD if rest.trim() == SUPPORTED_DATE_FORMAT => {}
            DATE_FORMAT_KEYWORD => return Err(MermaidError::Unsupported),
            _ if IGNORED_KEYWORDS.contains(&word) => {}
            _ => return self.task(line),
        }
        Ok(())
    }
}

pub fn gantt_layout(source: &str) -> Result<DiagramLayout, MermaidError> {
    let mut lines = content_lines(source);
    if lines.next() != Some(HEADER) {
        return Err(MermaidError::WrongKind);
    }
    let mut chart = Chart::default();
    for line in lines {
        chart.statement(line)?;
    }
    let spans = chart.rows.iter().filter_map(|row| match row {
        Row::Task { start, end, .. } => Some((*start, *end)),
        Row::Section(_) => None,
    });
    let first = spans.clone().map(|(start, _)| start).min().ok_or(MermaidError::Malformed)?;
    let last = spans.map(|(_, end)| end).max().ok_or(MermaidError::Malformed)?;
    let span = last.checked_sub(first).ok_or(MermaidError::TooLarge)?;
    let scale = theme::GANTT_DAY_PX.min(theme::GANTT_MAX_WIDTH_PX / span.max(1) as f32);
    let margin = theme::DIAGRAM_MARGIN_PX;
    let height = theme::DIAGRAM_NODE_HEIGHT_PX;
    let pitch = height + theme::DIAGRAM_NODE_GAP_PX / 2.0;
    let names = chart.rows.iter().map(|row| match row {
        Row::Task { name, .. } | Row::Section(name) => text_width(name),
    });
    let origin = margin + names.fold(0.0, f32::max) + theme::DIAGRAM_NODE_PAD_PX * 2.0;
    let (mut nodes, mut labels): (Vec<PlacedNode>, Vec<(Vertex, String)>) =
        (Vec::new(), Vec::new());
    let mut y = margin;
    if let Some(title) = chart.title {
        labels.push(((margin, y), title));
        y += pitch;
    }
    for row in chart.rows {
        let text_at = (margin, y + theme::DIAGRAM_NODE_PAD_PX / 2.0);
        match row {
            Row::Section(name) => labels.push((text_at, name)),
            Row::Task { name, start, end } => {
                labels.push((text_at, name));
                let width = ((end - start) as f32 * scale).max(theme::GANTT_MIN_BAR_PX);
                nodes.push(PlacedNode {
                    label: String::new(),
                    shape: DiagramShape::Box,
                    center: (
                        origin + (start - first) as f32 * scale + width / 2.0,
                        y + height / 2.0,
                    ),
                    size: (width, height),
                });
            }
        }
        y += pitch;
    }
    let right = nodes.iter().map(|node| node.center.0 + node.size.0 / 2.0).fold(origin, f32::max);
    Ok(DiagramLayout {
        size: (right + margin, y - theme::DIAGRAM_NODE_GAP_PX / 2.0 + margin),
        nodes,
        strokes: Vec::new(),
        arrows: Vec::new(),
        labels,
    })
}
