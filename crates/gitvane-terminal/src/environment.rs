const GITVANE_PREFIX: &str = "GITVANE_";
const WINDOW_VARIABLES: [&str; 6] = [
    "XDG_ACTIVATION_TOKEN",
    "DESKTOP_STARTUP_ID",
    "WINDOWID",
    "TERM_SESSION_ID",
    "COLUMNS",
    "LINES",
];
const PATH_VARIABLE: &str = "PATH";
const PATH_SEPARATOR: char = ':';
const TERM_VARIABLE: &str = "TERM";
const TERM_VALUE: &str = "xterm-256color";
const COLORTERM_VARIABLE: &str = "COLORTERM";
const COLORTERM_VALUE: &str = "truecolor";
const TERM_PROGRAM_VARIABLE: &str = "TERM_PROGRAM";
const TERM_PROGRAM_VALUE: &str = "GitVane";
const TERM_PROGRAM_VERSION_VARIABLE: &str = "TERM_PROGRAM_VERSION";
const TERM_PROGRAM_VERSION_VALUE: &str = env!("CARGO_PKG_VERSION");

fn is_removed_name(name: &str) -> bool {
    name.starts_with(GITVANE_PREFIX) || WINDOW_VARIABLES.contains(&name)
}

fn filtered_path(value: &str) -> String {
    value
        .split(PATH_SEPARATOR)
        .filter(|part| !part.is_empty() && std::path::Path::new(part).is_absolute())
        .collect::<Vec<_>>()
        .join(&PATH_SEPARATOR.to_string())
}

pub(crate) fn build_environment(
    inherited: impl Iterator<Item = (String, String)>,
) -> Vec<(String, String)> {
    let mut variables: Vec<(String, String)> = inherited
        .filter(|(name, _)| !is_removed_name(name))
        .map(
            |(name, value)| {
                if name == PATH_VARIABLE { (name, filtered_path(&value)) } else { (name, value) }
            },
        )
        .collect();
    variables.retain(|(name, _)| name != TERM_VARIABLE && name != COLORTERM_VARIABLE);
    variables
        .retain(|(name, _)| name != TERM_PROGRAM_VARIABLE && name != TERM_PROGRAM_VERSION_VARIABLE);
    variables.push((TERM_VARIABLE.to_owned(), TERM_VALUE.to_owned()));
    variables.push((COLORTERM_VARIABLE.to_owned(), COLORTERM_VALUE.to_owned()));
    variables.push((TERM_PROGRAM_VARIABLE.to_owned(), TERM_PROGRAM_VALUE.to_owned()));
    variables
        .push((TERM_PROGRAM_VERSION_VARIABLE.to_owned(), TERM_PROGRAM_VERSION_VALUE.to_owned()));
    variables
}
