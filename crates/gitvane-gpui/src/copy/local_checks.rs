use super::About;
use crate::symbols::DOT_SEPARATOR;

pub const CHECK_ROW_ABOUT: About = [
    super::ABOUT_CHECK_ROW_ABOUT_WHAT,
    super::ABOUT_CHECK_ROW_ABOUT_CHANGE,
    super::ABOUT_CHECK_ROW_ABOUT_DEFAULT,
];

pub fn check_minutes(minutes: u64) -> String {
    super::check_limit_minutes(minutes)
}

pub fn check_detail(command: &str, limit: &str) -> String {
    format!("{command}{DOT_SEPARATOR}{limit}")
}
