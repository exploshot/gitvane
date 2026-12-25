use std::os::unix::process::CommandExt;
use std::process::Command;

use super::*;

const SLOW_FILTER: &str = "sleep 60";
const SOON: Duration = Duration::from_millis(200);
const LONG_BEFORE_THE_FILTER_ENDS: Duration = Duration::from_secs(20);

fn stopped() -> Error {
    Error::Validation { reason: "stopped by the test".to_owned() }
}

fn wait_for_slow_filter(checkpoint: Checkpoint<'_>, idle: Duration) -> Result<(), Failure> {
    let mut child = Command::new("sh").args(["-c", SLOW_FILTER]).process_group(0).spawn().unwrap();
    let limits = Limits { checkpoint, stopped: Cell::new(None), progress: Arc::default(), idle };
    let outcome = within_limit(Pid::from_child(&child), &limits, || child.wait().map(|_| ()));
    outcome.map(|ended| ended.unwrap())
}

#[test]
fn a_filter_without_progress_is_stopped() {
    let started = Instant::now();
    let failure = wait_for_slow_filter(&|| Ok(()), SOON).unwrap_err();
    assert!(matches!(failure, Failure::TimedOut));
    assert!(started.elapsed() < LONG_BEFORE_THE_FILTER_ENDS);
}

#[test]
fn a_cancelled_filter_ends_with_the_reason_of_the_caller() {
    test_support::isolate_ambient_git_config();
    let (directory, repo) = test_support::repository();
    let mut config = repo.config().unwrap();
    config.set_str("filter.slow.clean", SLOW_FILTER).unwrap();
    test_support::write_file(directory.path(), ".gitattributes", "*.txt filter=slow\n");
    let started = Instant::now();
    let checkpoint = || if started.elapsed() < SOON { Ok(()) } else { Err(stopped()) };
    let outcome = with_filters(
        &repo,
        GitEnvironmentPolicy::ScrubInherited,
        FilterUse::Add,
        &checkpoint,
        || {
            repo.filter_to_odb(Path::new("a.txt"), b"content")
                .map_err(|error| git_err(OPERATION, error))
        },
    );
    assert!(matches!(outcome, Err(Error::Validation { .. })));
    assert!(started.elapsed() < LONG_BEFORE_THE_FILTER_ENDS);
}
