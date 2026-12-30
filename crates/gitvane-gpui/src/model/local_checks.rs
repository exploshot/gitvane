use shared_types::LocalCheckDefinition;
use workspace_runtime::local_checks::GUEST_SHELL_NAME;

use crate::copy;
use crate::messages::escape_control;

pub const DEFAULT_CHECK_MINUTES: u64 = 5;
const SHELL_COMMAND_FLAG: &str = "-c";
const SECONDS_PER_MINUTE: u64 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChecksField {
    Name,
    Command,
    Minutes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChecksAction {
    Type(ChecksField, String),
    Save,
    Remove(String),
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChecksForm {
    pub repository: String,
    pub name: String,
    pub command: String,
    pub minutes: String,
    pub checks: Option<Vec<LocalCheckDefinition>>,
    pub pending: bool,
}

impl ChecksForm {
    pub fn new(repository: String) -> Self {
        Self {
            repository,
            name: String::new(),
            command: String::new(),
            minutes: DEFAULT_CHECK_MINUTES.to_string(),
            checks: None,
            pending: false,
        }
    }

    pub fn type_text(&mut self, field: ChecksField, text: String) {
        match field {
            ChecksField::Name => self.name = text,
            ChecksField::Command => self.command = text,
            ChecksField::Minutes => self.minutes = text,
        }
    }

    pub fn definition(&self) -> Option<LocalCheckDefinition> {
        let name = self.name.trim();
        let command = self.command.trim();
        let minutes = self.minutes.trim().parse::<u64>().ok()?;
        let timeout_secs = minutes.checked_mul(SECONDS_PER_MINUTE).filter(|secs| *secs > 0)?;
        let filled = !name.is_empty() && !command.is_empty() && !command.contains('\n');
        filled.then(|| LocalCheckDefinition {
            name: name.to_owned(),
            program: GUEST_SHELL_NAME.to_owned(),
            args: vec![SHELL_COMMAND_FLAG.to_owned(), command.to_owned()],
            timeout_secs,
        })
    }

    pub fn saved(&mut self) {
        let cleared = Self::new(std::mem::take(&mut self.repository));
        *self = Self { checks: self.checks.take(), ..cleared };
    }
}

pub fn check_line(definition: &LocalCheckDefinition) -> String {
    let command = match definition.args.as_slice() {
        [flag, command] if definition.program == GUEST_SHELL_NAME && flag == SHELL_COMMAND_FLAG => {
            command.clone()
        }
        args => [std::slice::from_ref(&definition.program), args].concat().join(" "),
    };
    let secs = definition.timeout_secs;
    let limit = match secs % SECONDS_PER_MINUTE {
        0 => copy::check_minutes(secs / SECONDS_PER_MINUTE),
        _ => copy::check_seconds(secs),
    };
    copy::check_detail(&escape_control(&command), &limit)
}
