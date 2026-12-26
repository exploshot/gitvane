use shared_errors::Error;

use super::plan::NEW_ROOT;

const OPERATION: &str = "rebase_todo";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Command {
    Pick(String),
    NeedsEditor,
    Edit(String),
    Squash(String),
    Fixup { revision: String, replace_message: bool },
    Drop,
    Exec(String),
    Break,
    Noop,
    UpdateRef(String),
    Label(String),
    Reset(String),
    Merge { original: Option<String>, heads: Vec<String>, subject: Option<String> },
}

pub(crate) struct Line {
    pub raw: Vec<u8>,
    pub command: Option<Command>,
}

pub(crate) fn parse(bytes: &[u8], comment: &str) -> Result<Vec<Line>, Error> {
    let mut lines = Vec::new();
    for raw in bytes.split_inclusive(|byte| *byte == b'\n') {
        let text = String::from_utf8_lossy(raw);
        let text = text.trim();
        let command = if text.is_empty() || text.starts_with(comment) {
            None
        } else {
            Some(parse_command(text)?)
        };
        lines.push(Line { raw: raw.to_vec(), command });
    }
    Ok(lines)
}

fn parse_command(text: &str) -> Result<Command, Error> {
    let (name, rest) = match text.split_once(char::is_whitespace) {
        Some((name, rest)) => (name, rest.trim_start()),
        None => (text, ""),
    };
    let revision = || -> Result<String, Error> {
        let value = rest.split_whitespace().next().ok_or_else(|| invalid(text.to_owned()))?;
        if value.starts_with('-') || value.contains('\0') {
            return Err(invalid(text.to_owned()));
        }
        Ok(value.to_owned())
    };
    Ok(match name {
        "pick" | "p" => Command::Pick(revision()?),
        "reword" | "r" => {
            revision()?;
            Command::NeedsEditor
        }
        "edit" | "e" => Command::Edit(revision()?),
        "squash" | "s" => Command::Squash(revision()?),
        "fixup" | "f" => {
            let edited = rest.strip_prefix("-c ");
            let (rest, replace_message) = match rest.strip_prefix("-C ").or(edited) {
                Some(rest) => (rest, true),
                None => (rest, false),
            };
            let revision =
                rest.split_whitespace().next().ok_or_else(|| invalid(text.to_owned()))?;
            if revision.starts_with('-') || revision.contains('\0') {
                return Err(invalid(text.to_owned()));
            }
            if edited.is_some() {
                Command::NeedsEditor
            } else {
                Command::Fixup { revision: revision.to_owned(), replace_message }
            }
        }
        "drop" | "d" => {
            revision()?;
            Command::Drop
        }
        "exec" | "x" if !rest.is_empty() && !rest.contains('\0') => Command::Exec(rest.to_owned()),
        "break" | "b" if rest.is_empty() => Command::Break,
        "noop" if rest.is_empty() => Command::Noop,
        "update-ref" | "u" => Command::UpdateRef(one_argument(rest)?),
        "label" | "l" => Command::Label(one_argument(rest)?),
        "reset" | "t" => {
            Command::Reset(if rest == NEW_ROOT { rest.to_owned() } else { revision()? })
        }
        "merge" | "m" => parse_merge(rest)?,
        _ => return Err(invalid(text.to_owned())),
    })
}

fn parse_merge(rest: &str) -> Result<Command, Error> {
    let (command, subject) = match rest.split_once(" #") {
        Some((command, subject)) if subject.is_empty() || subject.starts_with(' ') => {
            (command, Some(subject.trim()).filter(|subject| !subject.is_empty()))
        }
        _ => (rest, None),
    };
    let mut words = command.split_whitespace().map(str::to_owned).peekable();
    let option = words.next_if(|word| matches!(word.as_str(), "-C" | "-c"));
    let original = match option {
        Some(_) => Some(words.next().ok_or_else(|| invalid(rest.to_owned()))?),
        None => None,
    };
    let heads: Vec<String> = words.collect();
    if heads.is_empty()
        || heads.iter().chain(&original).any(|head| head.starts_with('-') || head.contains('\0'))
    {
        return Err(invalid(rest.to_owned()));
    }
    if option.as_deref() == Some("-c") {
        return Ok(Command::NeedsEditor);
    }
    Ok(Command::Merge { original, heads, subject: subject.map(str::to_owned) })
}

fn one_argument(rest: &str) -> Result<String, Error> {
    let mut words = rest.split_whitespace();
    let word = words.next().ok_or_else(|| invalid(rest.to_owned()))?;
    if words.next().is_some() || word.is_empty() || word.contains('\0') {
        return Err(invalid(rest.to_owned()));
    }
    Ok(word.to_owned())
}

fn invalid(detail: String) -> Error {
    Error::Git { operation: OPERATION, detail: format!("invalid rebase todo: {detail}") }
}
