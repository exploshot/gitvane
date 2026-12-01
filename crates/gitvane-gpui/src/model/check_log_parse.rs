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
const BRIGHT_FIRST_INDEX: u16 = 8;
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
const GROUP_MARKER: &str = "##[group]";
const END_GROUP_MARKER: &str = "##[endgroup]";
const ERROR_MARKER: &str = "##[error]";
const WARNING_MARKER: &str = "##[warning]";
const COMMAND_MARKERS: [(&str, CheckLogTone); 3] = [
    ("##[command]", CheckLogTone::Blue),
    ("##[debug]", CheckLogTone::Dim),
    ("##[notice]", CheckLogTone::Cyan),
];
const BYTE_ORDER_MARK: char = '\u{feff}';
const ERROR_WORD: &str = "error";
const WARNING_WORD: &str = "warning";
const RUNNER_MARKER: &str = "Runner name: '";
const RUNNER_END: char = '\'';
const TIMESTAMP_TIME_START: usize = 11;
const TIMESTAMP_SHOWN_CHARS: usize = 12;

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
    pub header: usize,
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
        let codes: Vec<Option<u16>> = params
            .split([';', ':'])
            .map(|code| if code.is_empty() { Some(SGR_RESET) } else { code.parse().ok() })
            .collect();
        let mut index = 0;
        while index < codes.len() {
            let code = codes[index];
            index += 1;
            match code {
                Some(SGR_RESET) => {
                    self.tone = None;
                    self.bold = false;
                }
                Some(SGR_BOLD) => self.bold = true,
                Some(SGR_DIM) => self.tone = Some(CheckLogTone::Dim),
                Some(SGR_NORMAL_INTENSITY) => self.bold = false,
                Some(SGR_DEFAULT_FOREGROUND) => self.tone = None,
                Some(extended @ (SGR_EXTENDED_FOREGROUND | SGR_EXTENDED_BACKGROUND)) => {
                    let (tone, consumed) = extended_color(&codes[index..]);
                    index += consumed;
                    if extended == SGR_EXTENDED_FOREGROUND {
                        self.tone = tone.or(self.tone);
                    }
                }
                Some(code) => {
                    self.tone = foreground_tone(code).or(self.tone);
                }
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

fn rgb_tone(red: u16, green: u16, blue: u16) -> Option<CheckLogTone> {
    let (red, green, blue) = (red.min(CHANNEL_MAX), green.min(CHANNEL_MAX), blue.min(CHANNEL_MAX));
    let top = red.max(green).max(blue);
    let bottom = red.min(green).min(blue);
    if top - bottom < RGB_SATURATION_MIN {
        let grey = if top < RGB_GREY_SPLIT { CheckLogTone::Dim } else { CheckLogTone::White };
        return Some(grey);
    }
    let lit = |channel: u16| usize::from(channel * 100 >= top * RGB_LIT_PERCENT);
    ANSI_TONES.get(lit(red) | lit(green) << 1 | lit(blue) << 2).copied()
}

fn indexed_tone(index: u16) -> Option<CheckLogTone> {
    match index {
        0..BRIGHT_FIRST_INDEX => ANSI_TONES.get(usize::from(index)).copied(),
        BRIGHT_FIRST_INDEX..CUBE_FIRST_INDEX => {
            ANSI_TONES.get(usize::from(index - BRIGHT_FIRST_INDEX)).copied()
        }
        CUBE_FIRST_INDEX..GREY_FIRST_INDEX => {
            let cube = index - CUBE_FIRST_INDEX;
            let level =
                |step: u16| if step == 0 { 0 } else { CUBE_LEVEL_BASE + step * CUBE_LEVEL_STEP };
            rgb_tone(
                level(cube / (CUBE_SIDE * CUBE_SIDE)),
                level(cube / CUBE_SIDE % CUBE_SIDE),
                level(cube % CUBE_SIDE),
            )
        }
        GREY_FIRST_INDEX..=INDEXED_LAST => {
            let grey = GREY_BASE + (index - GREY_FIRST_INDEX) * GREY_STEP;
            rgb_tone(grey, grey, grey)
        }
        _ => None,
    }
}

fn extended_color(rest: &[Option<u16>]) -> (Option<CheckLogTone>, usize) {
    let argument = |at: usize| rest.get(at).copied().flatten();
    match argument(0) {
        Some(SGR_EXTENDED_INDEXED) => {
            (argument(1).and_then(indexed_tone), SGR_EXTENDED_INDEXED_PARAMS)
        }
        Some(SGR_EXTENDED_RGB) => {
            let tone = match (argument(1), argument(2), argument(3)) {
                (Some(red), Some(green), Some(blue)) => rgb_tone(red, green, blue),
                _ => None,
            };
            (tone, SGR_EXTENDED_RGB_PARAMS)
        }
        Some(_) => (None, SGR_EXTENDED_RGB_PARAMS),
        None => (None, 0),
    }
}

fn split_command(body: &str) -> (Option<CheckLogTone>, &str) {
    let trimmed = body.trim_start();
    for (marker, tone) in COMMAND_MARKERS {
        if let Some(rest) = trimmed.strip_prefix(marker) {
            return (Some(tone), rest.trim_start());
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
            let params: String =
                characters.by_ref().take_while(|next| *next != SGR_FINAL).collect();
            styler.select_graphic_rendition(&params);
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

fn classify(plain: &str) -> CheckLogLineKind {
    if plain.contains(ERROR_MARKER) || leads_with_word(plain, ERROR_WORD) {
        CheckLogLineKind::Error
    } else if plain.contains(WARNING_MARKER) || leads_with_word(plain, WARNING_WORD) {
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
            let (timestamp, body) = split_timestamp(line.text.trim_start_matches(BYTE_ORDER_MARK));
            let (command_tone, body) = split_command(body);
            let styler = style(body, command_tone);
            if styler.plain.trim_start().starts_with(END_GROUP_MARKER) {
                current = None;
                parsed.row_of.push(parsed.lines.len().saturating_sub(1));
                continue;
            }
            parsed.row_of.push(parsed.lines.len());
            if parsed.runner.is_none() {
                parsed.runner = runner_name(&styler.plain);
            }
            match styler.plain.trim_start().strip_prefix(GROUP_MARKER) {
                Some(name) => {
                    let name = SharedString::from(name.trim().to_owned());
                    parsed.groups.push(CheckLogGroup {
                        name: name.clone(),
                        header: parsed.lines.len(),
                        errors: 0,
                        lines: 0,
                    });
                    current = Some(parsed.groups.len() - 1);
                    parsed.lines.push(CheckLogLine {
                        number: line.number,
                        timestamp,
                        kind: CheckLogLineKind::GroupStart,
                        group: current,
                        spans: vec![CheckLogSpan { text: name, tone: None, bold: true }],
                    });
                }
                None => {
                    let kind = classify(&styler.plain);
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
