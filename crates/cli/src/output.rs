use shared_errors::Error;
use std::io::{self, Write};

const OUTPUT_OPERATION: &str = "cli_output_write";
pub const CLOSED_OUTPUT_EXIT_CODE: u8 = 141;

pub fn terminal_safe(output: &str) -> String {
    let mut safe = String::new();
    for character in output.chars() {
        if character == '\n' || character == '\t' {
            safe.push(character);
        } else if character.is_control()
            || matches!(
                character,
                '\u{061c}'
                    | '\u{200e}'
                    | '\u{200f}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}'
            )
        {
            safe.extend(character.escape_default());
        } else {
            safe.push(character);
        }
    }
    safe
}

pub fn terminal_safe_field(value: &str) -> String {
    terminal_safe(value).replace('\n', "\\n").replace('\t', "\\t")
}

pub fn write_output(mut writer: impl Write, output: impl AsRef<[u8]>) -> Result<(), Error> {
    write(&mut writer, output).map_err(|error| match error.kind() {
        io::ErrorKind::BrokenPipe => Error::CliOutputClosed,
        _ => io_error(error),
    })
}

pub fn write_error(mut writer: impl Write, output: impl AsRef<[u8]>) -> Result<(), Error> {
    write(&mut writer, output).map_err(io_error)
}

fn write(writer: &mut impl Write, output: impl AsRef<[u8]>) -> io::Result<()> {
    writer.write_all(output.as_ref())?;
    writer.flush()
}

fn io_error(error: io::Error) -> Error {
    Error::Repo { operation: OUTPUT_OPERATION, path: None, detail: error.to_string() }
}
