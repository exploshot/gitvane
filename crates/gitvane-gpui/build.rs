const FEATURE_VARIABLE: &str = "CARGO_FEATURE_QA_BRIDGE";
const PROFILE_VARIABLE: &str = "PROFILE";
const RELEASE_PROFILE: &str = "release";
const EXIT_REFUSED: i32 = 1;

fn main() {
    let bridge = std::env::var_os(FEATURE_VARIABLE).is_some();
    let release = std::env::var(PROFILE_VARIABLE).is_ok_and(|profile| profile == RELEASE_PROFILE);
    if bridge && release {
        eprintln!("the qa-bridge feature is development-only and refuses the release profile");
        std::process::exit(EXIT_REFUSED);
    }
}
