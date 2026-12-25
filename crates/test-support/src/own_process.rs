use std::process::{Command, Output};

const EXACT: &str = "--exact";
const LIST: &str = "--list";
const LISTED_SUFFIX: &str = ": test";
const PATH_SEPARATOR: &str = "::";
const HARNESS_MAIN_THREAD: &str = "main";
const ONE_PASSED: &str = "test result: ok. 1 passed; 0 failed;";

pub fn this_test() -> String {
    let current = std::thread::current();
    let name = current.name().expect("the test thread has the name of the test");
    assert_ne!(name, HARNESS_MAIN_THREAD, "this must run on the thread of the test");
    name.to_owned()
}

pub fn sibling_test(function: &str) -> String {
    let name = this_test();
    let test = match name.rsplit_once(PATH_SEPARATOR) {
        Some((module, _)) => format!("{module}{PATH_SEPARATOR}{function}"),
        None => function.to_owned(),
    };
    let executable = std::env::current_exe().expect("test executable");
    let listing =
        Command::new(executable).args([EXACT, &test, LIST]).output().expect("test listing");
    let listed = String::from_utf8_lossy(&listing.stdout);
    let found = listed.lines().filter(|line| line.ends_with(LISTED_SUFFIX)).count();
    assert_eq!(found, 1, "{test} has to name one test: {listed}");
    test
}

pub fn test_process(test: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().expect("test executable"));
    command.args([EXACT, test]);
    command
}

pub fn assert_one_test_ran(output: &Output) {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}{stderr}");
    assert!(stdout.contains(ONE_PASSED), "not one test ran: {stdout}{stderr}");
}
