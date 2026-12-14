use gitvane_core::gitvane_account::resolve_account_relay_url;

const BAKED: &str = "https://baked.example/";
const RUNTIME: &str = "https://runtime.example/";

#[test]
fn runtime_value_wins_over_baked() {
    assert_eq!(
        resolve_account_relay_url(Some(RUNTIME.to_owned()), Some(BAKED)),
        Some(RUNTIME.to_owned())
    );
}

#[test]
fn empty_runtime_value_switches_the_relay_off() {
    assert_eq!(resolve_account_relay_url(Some(String::new()), Some(BAKED)), None);
}

#[test]
fn baked_value_is_used_without_runtime_and_absence_is_unconfigured() {
    assert_eq!(resolve_account_relay_url(None, Some(BAKED)), Some(BAKED.to_owned()));
    assert_eq!(resolve_account_relay_url(None, Some("")), None);
    assert_eq!(resolve_account_relay_url(None, None), None);
}
