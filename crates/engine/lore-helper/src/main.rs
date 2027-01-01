use std::io::{BufRead, BufReader, Read, Write};
use std::process::ExitCode;

use engine_lore_helper::{Session, answer, finish};
use engine_lore_wire::{
    LoreReply, LoreRequest, MAX_REQUEST_BYTES, decode, encode, refused, require_environment,
};
use shared_errors::{LoreRefusal, Result};

const LINE_END: u8 = b'\n';

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}: {error}", engine_lore_wire::HELPER_PROGRAM);
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    require_environment()?;
    let mut input = BufReader::new(std::io::stdin());
    let request = request(&mut input)?;
    let session = Session::start()?;
    let token = session.token();
    std::thread::spawn(move || {
        drop(std::io::copy(&mut input, &mut std::io::sink()));
        lore::cancel::cancel(token);
    });
    let reply = encode(&LoreReply::of(answer(&session, request)))?;
    finish();
    let mut output = std::io::stdout();
    output.write_all(&reply).and_then(|()| output.flush()).map_err(failed)
}

fn request(input: &mut impl BufRead) -> Result<LoreRequest> {
    let mut line = Vec::new();
    input.take(MAX_REQUEST_BYTES as u64).read_until(LINE_END, &mut line).map_err(failed)?;
    decode(&line)
}

fn failed(error: std::io::Error) -> shared_errors::Error {
    refused(LoreRefusal::Failed, error.to_string())
}
