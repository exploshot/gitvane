use std::collections::BTreeMap;

use clap::{Arg, Command};
use shared_errors::Error;
use texts::{Part, Text, parse};

use crate::copy;

const GERMAN_HELP: &str = include_str!(concat!(env!("OUT_DIR"), "/help_de.ftl"));
const ABOUT_KEY: &str = "about";
const LONG_ABOUT_KEY: &str = "long-about";
const ARGUMENT_KEY: &str = "arg";
const AFTER_HELP_KEY: &str = "after-help";

pub fn german_texts() -> Result<BTreeMap<String, String>, Error> {
    Ok(parse(GERMAN_HELP)?
        .into_iter()
        .map(|(key, message)| {
            let text = message
                .into_iter()
                .filter_map(|part| match part {
                    Part::Literal(text) => Some(text),
                    Part::Variable(_) | Part::Plural { .. } => None,
                })
                .collect();
            (key, text)
        })
        .collect())
}

pub fn about_key(path: &str) -> String {
    format!("{ABOUT_KEY}{path}")
}

pub fn long_about_key(path: &str) -> String {
    format!("{LONG_ABOUT_KEY}{path}")
}

pub fn after_help_key(path: &str) -> String {
    format!("{AFTER_HELP_KEY}{path}")
}

pub fn argument_key(path: &str, argument: &Arg) -> String {
    let scope = if argument.is_global_set() { "-global" } else { path };
    format!("{ARGUMENT_KEY}{scope}-{}", argument_name(argument))
}

pub fn shared_argument_key(argument: &Arg) -> String {
    format!("{ARGUMENT_KEY}-{}", argument_name(argument))
}

fn argument_name(argument: &Arg) -> String {
    argument.get_id().as_str().replace('_', "-")
}

pub fn command_path(parent: &str, command: &Command) -> String {
    format!("{parent}-{}", command.get_name())
}

pub fn translated(command: Command, path: &str, texts: &BTreeMap<String, String>) -> Command {
    let mut command = command
        .mut_args(|argument| {
            let own = texts.get(&argument_key(path, &argument));
            match own.or_else(|| texts.get(&shared_argument_key(&argument))) {
                Some(text) => argument.help(text.clone()).long_help(None::<&'static str>),
                None => argument,
            }
        })
        .mut_subcommands(|subcommand| {
            let path = command_path(path, &subcommand);
            translated(subcommand, &path, texts)
        });
    if let Some(text) = texts.get(&about_key(path)) {
        command = command.about(text.clone());
    }
    if let Some(text) = texts.get(&long_about_key(path)) {
        command = command.long_about(text.clone());
    }
    if let Some(text) = texts.get(&after_help_key(path)) {
        command = command.after_help(text.clone());
    }
    command
}

const HEADINGS: [Text; 3] = [copy::HELP_COMMANDS, copy::HELP_OPTIONS, copy::HELP_ARGUMENTS];
const BRACKETS: [Text; 5] = [
    copy::HELP_DEFAULT,
    copy::HELP_POSSIBLE,
    copy::HELP_ALIASES,
    copy::HELP_ALIAS,
    copy::HELP_SUBCOMMANDS,
];
const AUTOMATIC: [Text; 3] =
    [copy::HELP_PRINT_SUBCOMMAND, copy::HELP_PRINT_VERSION, copy::HELP_PRINT_HELP];

const SLOT: char = '%';
const SENTENCES: [Text; 24] = [
    copy::HELP_USAGE_MULTIPLE,
    copy::HELP_USAGE_CONFLICT,
    copy::HELP_USAGE_CONFLICTS,
    copy::HELP_USAGE_SUBCOMMAND_CONFLICT,
    copy::HELP_USAGE_EQUALS,
    copy::HELP_USAGE_NO_VALUE,
    copy::HELP_USAGE_REJECTED,
    copy::HELP_USAGE_INVALID,
    copy::HELP_USAGE_UNKNOWN_COMMAND,
    copy::HELP_USAGE_MISSING,
    copy::HELP_USAGE_NO_SUBCOMMAND,
    copy::HELP_USAGE_EXTRA_VALUE,
    copy::HELP_USAGE_FEW_ONE,
    copy::HELP_USAGE_FEW,
    copy::HELP_USAGE_COUNT_ONE,
    copy::HELP_USAGE_COUNT,
    copy::HELP_USAGE_UNEXPECTED,
    copy::HELP_USAGE_TIP_ARGUMENT,
    copy::HELP_USAGE_TIP_ARGUMENTS,
    copy::HELP_USAGE_TIP_COMMAND,
    copy::HELP_USAGE_TIP_COMMANDS,
    copy::HELP_USAGE_TIP_VALUE,
    copy::HELP_USAGE_TIP_ESCAPE,
    copy::HELP_USAGE_MORE,
];

pub fn refusal(error: &str) -> String {
    framed(error).split_inclusive('\n').map(retold_line).collect()
}

fn retold_line(line: &str) -> String {
    let body = line.trim_end_matches('\n');
    let end = &line[body.len()..];
    let sentence = body.trim_start();
    let indent = &body[..body.len() - sentence.len()];
    let (prefix, sentence) = match sentence.strip_prefix(copy::COMMON_ERROR.english()) {
        Some(rest) => (format!("{} ", copy::COMMON_ERROR), rest.trim_start()),
        None => (String::new(), sentence),
    };
    let found = SENTENCES.iter().find_map(|known| retold(sentence, known.english(), known));
    match found {
        Some(found) => format!("{indent}{prefix}{found}{end}"),
        None => format!("{indent}{prefix}{sentence}{end}"),
    }
}

fn retold(sentence: &str, english: &str, translated: &str) -> Option<String> {
    let mut fixed = english.split(SLOT).peekable();
    let mut rest = sentence.strip_prefix(fixed.next()?)?;
    let mut values = Vec::new();
    while let Some(next) = fixed.next() {
        let at = match fixed.peek() {
            Some(_) => rest.find(next)?,
            None => rest.strip_suffix(next)?.len(),
        };
        values.push(&rest[..at]);
        rest = &rest[at + next.len()..];
    }
    if !rest.is_empty() {
        return None;
    }
    let mut parts = translated.split(SLOT);
    let mut retold = parts.next()?.to_owned();
    for (value, part) in values.into_iter().zip(parts) {
        retold.push_str(value);
        retold.push_str(part);
    }
    Some(retold)
}

pub fn framed(help: &str) -> String {
    help.split_inclusive('\n').map(framed_line).collect()
}

fn framed_line(line: &str) -> String {
    let body = line.trim_end_matches('\n');
    let end = &line[body.len()..];
    let mut framed = body.to_owned();
    if let Some(rest) = body.strip_prefix(copy::HELP_USAGE.english()) {
        framed = format!("{}{rest}", copy::HELP_USAGE);
    }
    for heading in HEADINGS {
        if body == heading.english() {
            framed = heading.to_owned();
        }
    }
    for bracket in BRACKETS {
        framed = framed.replace(bracket.english(), &bracket);
    }
    for automatic in AUTOMATIC {
        if let Some(start) = framed.strip_suffix(automatic.english())
            && start.ends_with("  ")
        {
            framed = format!("{start}{automatic}");
        }
    }
    format!("{framed}{end}")
}
