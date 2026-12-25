use std::process::Command;
use std::sync::OnceLock;

pub type Version = (u32, u32, u32);

fn parse_version(output: &str) -> Option<Version> {
    let numbers = output.split_whitespace().last()?;
    let mut parts = numbers.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next().and_then(|value| value.parse().ok()).unwrap_or(0);
    Some((major, minor, patch))
}

pub fn running_git_version() -> Version {
    static VERSION: OnceLock<Version> = OnceLock::new();
    *VERSION.get_or_init(|| {
        let output = Command::new("git").arg("--version").output().expect("git --version");
        let text = String::from_utf8_lossy(&output.stdout);
        parse_version(&text).unwrap_or_else(|| panic!("unparsed git --version: {text}"))
    })
}

pub fn case_runs_on_this_git(case: &str, required: &[(&str, Version)]) -> bool {
    let Some((_, floor)) = required.iter().find(|(name, _)| *name == case) else {
        return true;
    };
    let running = running_git_version();
    if running < *floor {
        eprintln!(
            "skipping case {case}: needs git >= {}.{}.{}, running git {}.{}.{}",
            floor.0, floor.1, floor.2, running.0, running.1, running.2
        );
        return false;
    }
    true
}
