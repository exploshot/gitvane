use std::cmp::Ordering;
use std::env::VarError;

use git2::{Config, ErrorCode};
use shared_errors::Error;

use crate::repository::git_err;

const LIST_TAGS: &str = "list_tags";
const TAG_SORT_KEY: &str = "tag.sort";
const REVERSE_PREFIX: char = '-';
const REFNAME_KEY: &str = "refname";
const VERSION_KEYS: [&str; 2] = ["version:refname", "v:refname"];
const CONFIG_COUNT_VARIABLE: &str = "GIT_CONFIG_COUNT";
const CONFIG_KEY_PREFIX: &str = "GIT_CONFIG_KEY_";
const CONFIG_VALUE_PREFIX: &str = "GIT_CONFIG_VALUE_";
const INVALID_CONFIG_COUNT: &str = "GIT_CONFIG_COUNT is not a valid count";
const INVALID_CONFIG_ENVIRONMENT: &str = "git config environment variable is not valid unicode";
const UNSUPPORTED_SORT_KEY: &str = "tag.sort names an unsupported sort key";

#[derive(Clone, Copy)]
enum SortField {
    Refname,
    Version,
}

pub(crate) struct TagSort {
    field: SortField,
    reversed: bool,
}

impl TagSort {
    pub(crate) fn configured(config: &Config) -> Result<Self, Error> {
        match command_scope_value()? {
            Some(value) => Self::parse(&value),
            None => match config.get_string(TAG_SORT_KEY) {
                Ok(value) => Self::parse(&value),
                Err(err) if err.code() == ErrorCode::NotFound => Ok(Self::default()),
                Err(err) => Err(git_err(LIST_TAGS, err)),
            },
        }
    }

    pub(crate) fn sort(&self, tags: &mut [String]) {
        tags.sort_by(|left, right| {
            let ordering = match self.field {
                SortField::Refname => left.as_bytes().cmp(right.as_bytes()),
                SortField::Version => version_order(left.as_bytes(), right.as_bytes()),
            };
            if self.reversed { ordering.reverse() } else { ordering }
        });
    }

    fn parse(value: &str) -> Result<Self, Error> {
        let (reversed, key) = match value.strip_prefix(REVERSE_PREFIX) {
            Some(key) => (true, key),
            None => (false, value),
        };
        let field = if key == REFNAME_KEY {
            SortField::Refname
        } else if VERSION_KEYS.contains(&key) {
            SortField::Version
        } else {
            return Err(Error::Validation { reason: UNSUPPORTED_SORT_KEY.to_owned() });
        };
        Ok(Self { field, reversed })
    }
}

impl Default for TagSort {
    fn default() -> Self {
        Self { field: SortField::Refname, reversed: false }
    }
}

fn environment_value(name: &str) -> Result<Option<String>, Error> {
    match std::env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(VarError::NotPresent) => Ok(None),
        Err(VarError::NotUnicode(_)) => {
            Err(Error::Validation { reason: INVALID_CONFIG_ENVIRONMENT.to_owned() })
        }
    }
}

fn command_scope_value() -> Result<Option<String>, Error> {
    let Some(count) = environment_value(CONFIG_COUNT_VARIABLE)? else {
        return Ok(None);
    };
    let count: usize =
        count.parse().map_err(|_| Error::Validation { reason: INVALID_CONFIG_COUNT.to_owned() })?;
    let mut found = None;
    for index in 0..count {
        let key = environment_value(&format!("{CONFIG_KEY_PREFIX}{index}"))?;
        if key.is_some_and(|key| key.eq_ignore_ascii_case(TAG_SORT_KEY)) {
            found = environment_value(&format!("{CONFIG_VALUE_PREFIX}{index}"))?;
        }
    }
    Ok(found)
}

fn version_order(left: &[u8], right: &[u8]) -> Ordering {
    let (mut left_index, mut right_index) = (0, 0);
    while left_index < left.len() && right_index < right.len() {
        if left[left_index].is_ascii_digit() && right[right_index].is_ascii_digit() {
            let left_end = digit_run_end(left, left_index);
            let right_end = digit_run_end(right, right_index);
            let left_digits = trimmed(&left[left_index..left_end]);
            let right_digits = trimmed(&right[right_index..right_end]);
            let ordering = left_digits
                .len()
                .cmp(&right_digits.len())
                .then_with(|| left_digits.cmp(right_digits));
            if ordering != Ordering::Equal {
                return ordering;
            }
            left_index = left_end;
            right_index = right_end;
        } else {
            let ordering = left[left_index].cmp(&right[right_index]);
            if ordering != Ordering::Equal {
                return ordering;
            }
            left_index += 1;
            right_index += 1;
        }
    }
    (left.len() - left_index).cmp(&(right.len() - right_index))
}

fn digit_run_end(bytes: &[u8], start: usize) -> usize {
    start + bytes[start..].iter().take_while(|byte| byte.is_ascii_digit()).count()
}

fn trimmed(digits: &[u8]) -> &[u8] {
    let zeros = digits.iter().take_while(|byte| **byte == b'0').count();
    &digits[zeros..]
}
