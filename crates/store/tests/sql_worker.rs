use shared_errors::{Error, Result};
use store::contain_job_panic;

const PANIC_MESSAGE: &str = "sql store job failed catastrophically";
const RECOVERED_VALUE: u32 = 7;

fn panicking_job() -> Result<u32> {
    panic!("{PANIC_MESSAGE}")
}

#[test]
fn a_panicking_job_is_contained_as_a_typed_error() {
    match contain_job_panic(panicking_job) {
        Ok(value) => panic!("a panicking job produced a value: {value}"),
        Err(Error::Store { .. }) => (),
        Err(other) => panic!("a panicking job produced the wrong variant: {other:?}"),
    }
}

#[test]
fn a_contained_panic_leaves_the_next_job_runnable() {
    drop(contain_job_panic(panicking_job));

    let outcome = contain_job_panic(|| Ok(RECOVERED_VALUE)).expect("job after a contained panic");
    assert_eq!(outcome, RECOVERED_VALUE);
}
