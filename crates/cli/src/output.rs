use shared_errors::Error;
use std::io::Write;

const OUTPUT_OPERATION: &str = "cli_output_write";
const SIGPIPE_EXIT_CODE: i32 = 141;

pub fn write_output(mut writer: impl Write, output: impl AsRef<[u8]>) -> Result<(), Error> {
    writer.write_all(output.as_ref()).and_then(|()| writer.flush()).map_err(|error| {
        if error.kind() == std::io::ErrorKind::BrokenPipe {
            std::process::exit(SIGPIPE_EXIT_CODE);
        }
        Error::Repo { operation: OUTPUT_OPERATION, path: None, detail: error.to_string() }
    })
}
