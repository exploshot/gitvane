use chrono::DateTime;
use gpui::SharedString;
use shared_types::provider::ProviderJobLogLine;

use crate::messages::needs_escape;
use crate::theme;

const ESCAPE: char = '\u{1b}';
const CSI_INTRODUCER: char = '[';
const SGR_FINAL: char = 'm';
const SGR_RESET: u16 = 0;
const SGR_BOLD: u16 = 1;
const SGR_DIM: u16 = 2;
const SGR_NORMAL_INTENSITY: u16 = 22;
const SGR_DEFAULT_FOREGROUND: u16 = 39;
const SGR_EXTENDED_FOREGROUND: u16 = 38;
const SGR_EXTENDED_BACKGROUND: u16 = 48;
const SGR_EXTENDED_INDEXED: u16 = 5;
const SGR_EXTENDED_RGB: u16 = 2;
const SGR_EXTENDED_INDEXED_PARAMS: usize = 2;
const SGR_EXTENDED_RGB_PARAMS: usize = 4;
const CHANNEL_MAX: u16 = 255;
const RGB_SATURATION_MIN: u16 = 48;
const RGB_GREY_SPLIT: u16 = 128;
const RGB_LIT_PERCENT: u16 = 60;
const CUBE_FIRST_INDEX: u16 = 16;
const CUBE_SIDE: u16 = 6;
const CUBE_LEVEL_BASE: u16 = 55;
const CUBE_LEVEL_STEP: u16 = 40;
const GREY_FIRST_INDEX: u16 = 232;
const GREY_BASE: u16 = 8;
const GREY_STEP: u16 = 10;
const INDEXED_LAST: u16 = 255;
const SGR_FOREGROUND_BASE: u16 = 30;
const SGR_BRIGHT_BASE: u16 = 90;
const SGR_BASE_COUNT: u16 = 8;
const ANSI_TONES: [CheckLogTone; 8] = [
    CheckLogTone::Dim,
    CheckLogTone::Red,
    CheckLogTone::Green,
    CheckLogTone::Yellow,
    CheckLogTone::Blue,
    CheckLogTone::Magenta,
    CheckLogTone::Cyan,
    CheckLogTone::White,
];
const MARKER_HASHES: &str = "##";
const MARKER_OPEN: char = '[';
const MARKER_CLOSE: char = ']';
const MARKERS: [(&str, Marker); 7] = [
    ("group", Marker::Group),
    ("endgroup", Marker::EndGroup),
    ("error", Marker::Error),
    ("warning", Marker::Warning),
    ("command", Marker::Toned(CheckLogTone::Blue)),
    ("debug", Marker::Toned(CheckLogTone::Dim)),
    ("notice", Marker::Toned(CheckLogTone::Cyan)),
];
const PERCENT: u16 = 100;
const BARE_MARKER: &str = "command";
const ERROR_MARKER: &str = "##[error]";
const WARNING_MARKER: &str = "##[warning]";
const SGR_PARAMS_MAX: usize = 32;
const SGR_PARAMETER_CHARS_MAX: usize = 64;
const BYTE_ORDER_MARK: char = '\u{feff}';
const ERROR_WORD: &str = "error";
const WARNING_WORD: &str = "warning";
const RUNNER_MARKER: &str = "Runner name: '";
const RUNNER_END: char = '\'';
const TIMESTAMP_TIME_START: usize = 11;
const TIMESTAMP_SHOWN_CHARS: usize = 12;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Marker {
    Group,
    EndGroup,
    Error,
    Warning,
    Toned(CheckLogTone),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckLogTone {
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
    White,
    Dim,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckLogSpan {
    pub text: SharedString,
    pub tone: Option<CheckLogTone>,
    pub bold: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckLogLineKind {
    Plain,
    Error,
    Warning,
    GroupStart,
}

#[derive(Debug, Clone)]
pub struct CheckLogLine {
    pub number: u64,
    pub timestamp: Option<SharedString>,
    pub kind: CheckLogLineKind,
    pub group: Option<usize>,
    pub spans: Vec<CheckLogSpan>,
}

#[derive(Debug, Clone)]
pub struct CheckLogGroup {
    pub name: SharedString,
    pub errors: usize,
    pub lines: usize,
}

#[derive(Debug, Default)]
pub struct ParsedCheckLog {
    lines: Vec<CheckLogLine>,
    groups: Vec<CheckLogGroup>,
    errors: Vec<usize>,
    row_of: Vec<usize>,
    runner: Option<SharedString>,
}

struct Styler {
    spans: Vec<CheckLogSpan>,
    run: String,
    plain: String,
    tone: Option<CheckLogTone>,
    bold: bool,
    taken: usize,
}

impl Styler {
    fn new(tone: Option<CheckLogTone>) -> Self {
        Self {
            spans: Vec::new(),
            run: String::new(),
            plain: String::new(),
            tone,
            bold: false,
            taken: 0,
        }
    }

    fn push(&mut self, character: char) {
        if self.taken >= theme::CHECK_LOG_LINE_MAX_CHARS {
            return;
        }
        self.taken += 1;
        self.run.push(character);
        self.plain.push(character);
    }

    fn flush(&mut self) {
        if self.run.is_empty() {
            return;
        }
        self.spans.push(CheckLogSpan {
            text: std::mem::take(&mut self.run).into(),
            tone: self.tone,
            bold: self.bold,
        });
    }

    fn select_graphic_rendition(&mut self, params: &str) {
        self.flush();
        if params.len() > SGR_PARAMETER_CHARS_MAX
            || params.split(';').count() > SGR_PARAMS_MAX
            || params.split(';').any(|group| group.split(':').count() > SGR_PARAMS_MAX)
        {
            self.tone = None;
            self.bold = false;
            return;
        }
        let groups: Vec<Vec<Option<u16>>> = params
            .split(';')
            .map(|group| {
                if group.is_empty() {
                    vec![Some(SGR_RESET)]
                } else {
                    group.split(':').map(|code| code.parse().ok()).collect()
                }
            })
            .collect();
        let mut index = 0;
        while index < groups.len() {
            let group = &groups[index];
            index += 1;
            match group.first().copied().flatten() {
                Some(SGR_RESET) => {
                    self.tone = None;
                    self.bold = false;
                }
                Some(SGR_BOLD) => self.bold = true,
                Some(SGR_DIM) => self.tone = Some(CheckLogTone::Dim),
                Some(SGR_NORMAL_INTENSITY) => self.bold = false,
                Some(SGR_DEFAULT_FOREGROUND) => self.tone = None,
                Some(extended @ (SGR_EXTENDED_FOREGROUND | SGR_EXTENDED_BACKGROUND)) => {
                    let colon = group.len() > 1;
                    let arguments: Vec<Option<u16>> = if colon {
                        group[1..].to_vec()
                    } else {
                        groups[index..]
                            .iter()
                            .take(SGR_EXTENDED_RGB_PARAMS)
                            .map(|next| next.first().copied().flatten())
                            .collect()
                    };
                    let (tone, consumed) = extended_color(&arguments, colon);
                    if !colon {
                        index += consumed;
                    }
                    if extended == SGR_EXTENDED_FOREGROUND {
                        self.tone = tone.or(self.tone);
                    }
                }
                Some(code) => self.tone = foreground_tone(code).or(self.tone),
                None => {}
            }
        }
    }
}

fn foreground_tone(code: u16) -> Option<CheckLogTone> {
    let offset = [SGR_FOREGROUND_BASE, SGR_BRIGHT_BASE]
        .into_iter()
        .find(|base| (*base..*base + SGR_BASE_COUNT).contains(&code))
        .map(|base| code - base)?;
    ANSI_TONES.get(usize::from(offset)).copied()
}

fn rgb_tone(red: u16, green: u16, blue: u16) -> CheckLogTone {
    let (red, green, blue) = (red.min(CHANNEL_MAX), green.min(CHANNEL_MAX), blue.min(CHANNEL_MAX));
    let top = red.max(green).max(blue);
    let bottom = red.min(green).min(blue);
    if top - bottom < RGB_SATURATION_MIN {
        let grey = if top < RGB_GREY_SPLIT { CheckLogTone::Dim } else { CheckLogTone::White };
        return grey;
    }
    let lit = |channel: u16| usize::from(channel * PERCENT >= top * RGB_LIT_PERCENT);
    ANSI_TONES[lit(red) | lit(green) << 1 | lit(blue) << 2]
}

fn indexed_tone(index: u16) -> Option<CheckLogTone> {
    match index {
        0..CUBE_FIRST_INDEX => ANSI_TONES.get(usize::from(index % SGR_BASE_COUNT)).copied(),
        CUBE_FIRST_INDEX..GREY_FIRST_INDEX => {
            let cube = index - CUBE_FIRST_INDEX;
            let level =
                |step: u16| if step == 0 { 0 } else { CUBE_LEVEL_BASE + step * CUBE_LEVEL_STEP };
            Some(rgb_tone(
                level(cube / (CUBE_SIDE * CUBE_SIDE)),
                level(cube / CUBE_SIDE % CUBE_SIDE),
                level(cube % CUBE_SIDE),
            ))
        }
        GREY_FIRST_INDEX..=INDEXED_LAST => {
            let grey = GREY_BASE + (index - GREY_FIRST_INDEX) * GREY_STEP;
            Some(rgb_tone(grey, grey, grey))
        }
        _ => None,
    }
}

fn extended_color(rest: &[Option<u16>], colon: bool) -> (Option<CheckLogTone>, usize) {
    let argument = |at: usize| rest.get(at).copied().flatten();
    match argument(0) {
        Some(SGR_EXTENDED_INDEXED) => {
            (argument(1).and_then(indexed_tone), SGR_EXTENDED_INDEXED_PARAMS)
        }
        Some(SGR_EXTENDED_RGB) => {
            let first = if colon { rest.len().saturating_sub(3).max(1) } else { 1 };
            let tone = match (argument(first), argument(first + 1), argument(first + 2)) {
                (Some(red), Some(green), Some(blue)) => Some(rgb_tone(red, green, blue)),
                _ => None,
            };
            (tone, SGR_EXTENDED_RGB_PARAMS)
        }
        Some(_) => (None, SGR_EXTENDED_RGB_PARAMS),
        None => (None, 0),
    }
}

fn split_marker(body: &str) -> (Option<Marker>, &str) {
    let trimmed = body.trim_start();
    let (hashed, candidate) = match trimmed.strip_prefix(MARKER_HASHES) {
        Some(rest) => (true, rest),
        None => (false, trimmed),
    };
    let named =
        candidate.strip_prefix(MARKER_OPEN).and_then(|inner| inner.split_once(MARKER_CLOSE));
    for (name, marker) in MARKERS {
        if let Some((found, rest)) = named
            && found == name
            && (hashed || name == BARE_MARKER)
        {
            return (Some(marker), rest.trim_start());
        }
    }
    (None, body)
}

fn style(body: &str, tone: Option<CheckLogTone>) -> Styler {
    let mut styler = Styler::new(tone);
    let mut characters = body.chars();
    while let Some(character) = characters.next() {
        if character != ESCAPE {
            styler.push(if needs_escape(character) { ' ' } else { character });
            continue;
        }
        if characters.next() == Some(CSI_INTRODUCER) {
            let mut params = String::new();
            for next in characters.by_ref() {
                if next == SGR_FINAL {
                    styler.select_graphic_rendition(&params);
                    break;
                }
                if !(next.is_ascii_digit() || next == ';' || next == ':') {
                    break;
                }
                if params.len() <= SGR_PARAMETER_CHARS_MAX {
                    params.push(next);
                }
            }
        }
    }
    styler.flush();
    styler
}

fn split_timestamp(text: &str) -> (Option<SharedString>, &str) {
    let Some((token, rest)) = text.split_once(' ') else {
        return (None, text);
    };
    if DateTime::parse_from_rfc3339(token).is_err() {
        return (None, text);
    }
    let shown = token.get(TIMESTAMP_TIME_START..).map(|time| {
        time.trim_end_matches('Z').chars().take(TIMESTAMP_SHOWN_CHARS).collect::<String>()
    });
    (shown.map(SharedString::from), rest)
}

fn leads_with_word(plain: &str, word: &str) -> bool {
    let trimmed = plain.trim_start();
    trimmed.get(..word.len()).is_some_and(|head| head.eq_ignore_ascii_case(word))
        && !trimmed[word.len()..].chars().next().is_some_and(char::is_alphanumeric)
}

fn classify(plain: &str, marker: Option<Marker>) -> CheckLogLineKind {
    if marker == Some(Marker::Error)
        || plain.contains(ERROR_MARKER)
        || leads_with_word(plain, ERROR_WORD)
    {
        CheckLogLineKind::Error
    } else if marker == Some(Marker::Warning)
        || plain.contains(WARNING_MARKER)
        || leads_with_word(plain, WARNING_WORD)
    {
        CheckLogLineKind::Warning
    } else {
        CheckLogLineKind::Plain
    }
}

fn runner_name(plain: &str) -> Option<SharedString> {
    let (_, after) = plain.split_once(RUNNER_MARKER)?;
    let (name, _) = after.split_once(RUNNER_END)?;
    (!name.is_empty()).then(|| SharedString::from(name.to_owned()))
}

impl ParsedCheckLog {
    pub fn parse(source: &[ProviderJobLogLine]) -> Self {
        let mut parsed = Self::default();
        let mut current: Option<usize> = None;
        for line in source {
            let text = line.text.as_str();
            let (timestamp, body) =
                split_timestamp(text.strip_prefix(BYTE_ORDER_MARK).map_or(text, |rest| rest));
            let (marker, body) = split_marker(body);
            let tone = match marker {
                Some(Marker::Toned(tone)) => Some(tone),
                _ => None,
            };
            let styler = style(body, tone);
            if marker == Some(Marker::EndGroup) {
                current = None;
                parsed.row_of.push(parsed.lines.len().saturating_sub(1));
                continue;
            }
            parsed.row_of.push(parsed.lines.len());
            if parsed.runner.is_none() {
                parsed.runner = runner_name(&styler.plain);
            }
            match marker {
                Some(Marker::Group) => {
                    let name = SharedString::from(styler.plain.trim().to_owned());
                    parsed.groups.push(CheckLogGroup { name: name.clone(), errors: 0, lines: 0 });
                    current = Some(parsed.groups.len() - 1);
                    parsed.lines.push(CheckLogLine {
                        number: line.number,
                        timestamp,
                        kind: CheckLogLineKind::GroupStart,
                        group: current,
                        spans: vec![CheckLogSpan { text: name, tone: None, bold: true }],
                    });
                }
                _ => {
                    let kind = classify(&styler.plain, marker);
                    if let Some(group) = current.and_then(|index| parsed.groups.get_mut(index)) {
                        group.lines += 1;
                        group.errors += usize::from(kind == CheckLogLineKind::Error);
                    }
                    if kind == CheckLogLineKind::Error {
                        parsed.errors.push(parsed.lines.len());
                    }
                    parsed.lines.push(CheckLogLine {
                        number: line.number,
                        timestamp,
                        kind,
                        group: current,
                        spans: styler.spans,
                    });
                }
            }
        }
        parsed
    }

    pub fn lines(&self) -> &[CheckLogLine] {
        &self.lines
    }

    pub fn groups(&self) -> &[CheckLogGroup] {
        &self.groups
    }

    pub fn errors(&self) -> &[usize] {
        &self.errors
    }

    pub fn runner(&self) -> Option<&SharedString> {
        self.runner.as_ref()
    }

    pub fn row_of(&self, original: u64) -> Option<usize> {
        self.row_of.get(usize::try_from(original).ok()?).copied()
    }
}
