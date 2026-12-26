use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};

use crate::hidden_terminal::HiddenTerminal;

pub(crate) const CONTROLLING_TERMINAL: &str = "/dev/tty";
const SHELL: &str = "/bin/sh";
const SHELL_COMMAND_FLAG: &str = "-c";
const PRINT_WORDS: &str =
    r#"p() { a=$1; shift; printf '%s\0' "$@"; w=; for w; do :; done; [ "$w" = "$a" ]; }; p"#;
const FOUND_PROGRAM: &str = "\"$0\"";
const SHELL_HELPER_PREFIX: char = '!';
const SHELL_HELPER_NAME: &str = "shell command from the Git configuration";
const PROGRAM_PREFIX: &str = "git-credential-";
const PATH_SEPARATOR: char = '/';
const PATH_VARIABLE: &str = "PATH";
const EXEC_PATH_VARIABLE: &str = "GIT_EXEC_PATH";
const HELPER_DIRECTORIES_NEAR_PROGRAMS: [&str; 2] = ["libexec/git-core", "lib/git-core"];
const KNOWN_HELPER_DIRECTORIES: [&str; 11] = [
    "/opt/homebrew/bin",
    "/usr/local/bin",
    "/opt/homebrew/opt/git/libexec/git-core",
    "/usr/local/opt/git/libexec/git-core",
    "/usr/local/git/libexec/git-core",
    "/Library/Developer/CommandLineTools/usr/libexec/git-core",
    "/Applications/Xcode.app/Contents/Developer/usr/libexec/git-core",
    "/run/current-system/sw/bin",
    "/run/current-system/sw/libexec/git-core",
    "/usr/lib/git-core",
    "/usr/libexec/git-core",
];
const MAX_TERMINAL_LINE_BYTES: usize = 4096;
const TERMINAL_POLL_INTERVAL: Duration = Duration::from_millis(50);
const LINE_ENDINGS: [u8; 2] = *b"\r\n";

pub(crate) fn helper_name(helper: &str) -> String {
    match helper.split_whitespace().next() {
        Some(program) if program.starts_with(SHELL_HELPER_PREFIX) => SHELL_HELPER_NAME.to_owned(),
        Some(program) if program.starts_with(PATH_SEPARATOR) => program.to_owned(),
        Some(program) => format!("{PROGRAM_PREFIX}{program}"),
        None => helper.to_owned(),
    }
}

pub(crate) fn helper_command(helper: &str, action: &str) -> Option<Command> {
    if let Some(line) = helper.strip_prefix(SHELL_HELPER_PREFIX) {
        return Some(shell(&format!("{line} {action}")));
    }
    if helper.starts_with(PATH_SEPARATOR) {
        return Some(shell(&format!("{helper} {action}")));
    }
    let mut words = helper.splitn(2, char::is_whitespace);
    let program = find_program(words.next()?)?;
    let mut line = FOUND_PROGRAM.to_owned();
    for word in words.chain([action]) {
        line.push(' ');
        line.push_str(word);
    }
    let mut command = shell(&line);
    command.arg(program);
    Some(command)
}

pub(crate) fn split_command(options: &str, action: &str) -> Command {
    let mut command = shell(&format!("{PRINT_WORDS} {action} {options} {action}"));
    command.stdout(Stdio::piped());
    command
}

fn shell(line: &str) -> Command {
    let mut command = shared_types::child_environment::command(SHELL);
    command.arg(SHELL_COMMAND_FLAG).arg(line);
    command
}

fn find_program(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.contains(PATH_SEPARATOR) {
        return None;
    }
    let paths = |variable: &str| {
        std::env::var_os(variable)
            .map(|value| std::env::split_paths(&value).collect::<Vec<_>>())
            .into_iter()
            .flatten()
            .filter(|path| path.is_absolute())
    };
    let program_directories: Vec<PathBuf> = paths(PATH_VARIABLE).collect();
    let beside =
        program_directories.iter().filter_map(|directory| directory.parent()).flat_map(|prefix| {
            HELPER_DIRECTORIES_NEAR_PROGRAMS.map(|directory| prefix.join(directory))
        });
    let program = format!("{PROGRAM_PREFIX}{name}");
    paths(EXEC_PATH_VARIABLE)
        .chain(program_directories.iter().cloned())
        .chain(beside)
        .chain(KNOWN_HELPER_DIRECTORIES.map(PathBuf::from))
        .map(|directory| directory.join(&program))
        .find(|candidate| candidate.is_file())
}

pub(crate) fn ask_terminal(
    prompt: &str,
    hidden: bool,
    cancelled: &AtomicBool,
) -> std::io::Result<Vec<u8>> {
    let mut terminal =
        std::fs::File::options().read(true).write(true).open(Path::new(CONTROLLING_TERMINAL))?;
    terminal.write_all(prompt.as_bytes())?;
    fcntl_setfl(&terminal, fcntl_getfl(&terminal)? | OFlags::NONBLOCK)?;
    let reader = terminal.try_clone()?;
    let _hidden = hidden.then(|| HiddenTerminal::conceal(terminal.as_fd())).transpose()?;
    read_terminal_line(reader, cancelled)
}

fn read_terminal_line(
    mut terminal: std::fs::File,
    cancelled: &AtomicBool,
) -> std::io::Result<Vec<u8>> {
    let mut buffer = [0_u8; MAX_TERMINAL_LINE_BYTES];
    loop {
        if cancelled.load(Ordering::Acquire) {
            return Err(ErrorKind::ConnectionAborted.into());
        }
        match terminal.read(&mut buffer) {
            Ok(count) => {
                let line = first_line(&buffer[..count]).to_vec();
                buffer.fill(0);
                return Ok(line);
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) =>
            {
                std::thread::sleep(TERMINAL_POLL_INTERVAL);
            }
            Err(error) => return Err(error),
        }
    }
}

pub(crate) fn first_line(output: &[u8]) -> &[u8] {
    match output.iter().position(|byte| LINE_ENDINGS.contains(byte)) {
        Some(end) => &output[..end],
        None => output,
    }
}
