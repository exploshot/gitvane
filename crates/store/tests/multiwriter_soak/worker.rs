use std::fmt::Display;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use redb::{Database, ReadableDatabase, ReadableTable, Table};
use rustix::process::{Signal, getpid, kill_process};
use shared_errors::Error;

mod protocol;
use protocol::{
    BLIND_TABLE, COUNTER_TABLE, SHARED_COUNTER_KEY, STOP_FILE, ack_path, blind_value,
    database_path, open_multi_writer, pause_path, stats_path, worker_counter_key,
};

const SOAK_SUBJECT: &str = "multiwriter_soak";
const ARGUMENT_COUNT: usize = 4;

struct Arguments {
    directory: PathBuf,
    id: u32,
    batch: u64,
    quota: u64,
}

fn failure(operation: &'static str, detail: impl Display) -> Error {
    Error::Store { operation, table: SOAK_SUBJECT.to_string(), detail: detail.to_string() }
}

fn parse_number<T: std::str::FromStr>(text: &str, operation: &'static str) -> Result<T, Error>
where
    T::Err: Display,
{
    text.parse::<T>().map_err(|error| failure(operation, error))
}

fn parse_arguments() -> Result<Arguments, Error> {
    let values: Vec<String> = std::env::args().skip(1).collect();
    let [directory, id, batch, quota] = <[String; ARGUMENT_COUNT]>::try_from(values)
        .map_err(|values| failure("arguments", format!("expected 4, got {}", values.len())))?;
    Ok(Arguments {
        directory: PathBuf::from(directory),
        id: parse_number(&id, "id")?,
        batch: parse_number(&batch, "batch")?,
        quota: parse_number(&quota, "quota")?,
    })
}

fn add_to_counter(table: &mut Table<&str, u64>, key: &str, amount: u64) -> Result<(), Error> {
    let current = table
        .get(key)
        .map_err(|error| failure("counter_get", error))?
        .ok_or_else(|| failure("counter_missing", key))?
        .value();
    table.insert(key, current + amount).map_err(|error| failure("counter_insert", error))?;
    Ok(())
}

fn observe_shared_counter(database: &Database, previous: u64) -> Result<u64, Error> {
    let read = database.begin_read().map_err(|error| failure("begin_read", error))?;
    let table = read.open_table(COUNTER_TABLE).map_err(|error| failure("open_counter", error))?;
    let observed = table
        .get(SHARED_COUNTER_KEY)
        .map_err(|error| failure("counter_get", error))?
        .ok_or_else(|| failure("counter_missing", SHARED_COUNTER_KEY))?
        .value();
    if observed < previous {
        return Err(failure("counter_regressed", format!("{observed} < {previous}")));
    }
    Ok(observed)
}

fn write_batch(
    transaction: &redb::WriteTransaction,
    arguments: &Arguments,
    first_sequence: u64,
) -> Result<(), Error> {
    let mut blind =
        transaction.open_table(BLIND_TABLE).map_err(|error| failure("open_blind", error))?;
    for sequence in first_sequence..first_sequence + arguments.batch {
        blind
            .insert((arguments.id, sequence), blind_value(arguments.id, sequence))
            .map_err(|error| failure("blind_insert", error))?;
    }
    let mut counters =
        transaction.open_table(COUNTER_TABLE).map_err(|error| failure("open_counter", error))?;
    add_to_counter(&mut counters, SHARED_COUNTER_KEY, arguments.batch)?;
    add_to_counter(&mut counters, &worker_counter_key(arguments.id), arguments.batch)
}

fn append_file(path: &std::path::Path) -> Result<std::fs::File, Error> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| failure("open_append", error))
}

fn nanoseconds(duration: std::time::Duration) -> Result<u64, Error> {
    u64::try_from(duration.as_nanos()).map_err(|error| failure("duration", error))
}

fn pause_between_commits(arguments: &Arguments) -> Result<(), Error> {
    let path = pause_path(&arguments.directory, arguments.id);
    if path.exists() {
        std::fs::remove_file(&path).map_err(|error| failure("pause_clear", error))?;
        kill_process(getpid(), Signal::STOP).map_err(|error| failure("pause", error))?;
    }
    Ok(())
}

fn run(arguments: &Arguments) -> Result<(), Error> {
    let database = open_multi_writer(&database_path(&arguments.directory))
        .map_err(|error| failure("open", error))?;
    let mut acknowledgements = append_file(&ack_path(&arguments.directory, arguments.id))?;
    let mut samples = append_file(&stats_path(&arguments.directory, arguments.id))?;
    let stop = arguments.directory.join(STOP_FILE);
    let mut next_sequence = 0u64;
    let mut observed = 0u64;
    let mut committed = 0u64;
    while committed < arguments.quota && !stop.exists() {
        pause_between_commits(arguments)?;
        observed = observe_shared_counter(&database, observed)?;
        let started = Instant::now();
        let transaction = database.begin_write().map_err(|error| failure("begin_write", error))?;
        let lock_wait = started.elapsed();
        write_batch(&transaction, arguments, next_sequence)?;
        transaction.commit().map_err(|error| failure("commit", error))?;
        let durable = started.elapsed();
        next_sequence += arguments.batch;
        committed += 1;
        acknowledgements
            .write_all(&next_sequence.to_le_bytes())
            .map_err(|error| failure("acknowledge", error))?;
        let mut sample = nanoseconds(lock_wait)?.to_le_bytes().to_vec();
        sample.extend_from_slice(&nanoseconds(durable)?.to_le_bytes());
        samples.write_all(&sample).map_err(|error| failure("sample", error))?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let outcome = parse_arguments().and_then(|arguments| run(&arguments));
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
