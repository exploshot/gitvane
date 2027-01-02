use std::io::{BufReader, Write};
use std::process::ExitCode;

use engine_lore_helper::{Session, answer, finish, tell_what_arrives};
use engine_lore_wire::{LoreReply, LoreRequest, refused, require_environment};
use shared_errors::{LoreRefusal, Result};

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
    let request = LoreRequest::read(&mut input);
    let session = Session::start()?;
    let token = session.token();
    std::thread::spawn(move || {
        drop(std::io::copy(&mut input, &mut std::io::sink()));
        lore::cancel::cancel(token);
    });
    std::thread::spawn(tell_what_arrives);
    let answer = request.and_then(|request| answer(&session, request));
    let reply = LoreReply::of(answer).line()?;
    finish();
    let mut output = std::io::stdout();
    output.write_all(&reply).and_then(|()| output.flush()).map_err(failed)
}

fn failed(error: std::io::Error) -> shared_errors::Error {
    refused(LoreRefusal::Failed, error.to_string())
}
