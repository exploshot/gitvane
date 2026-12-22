use std::path::Path;

pub fn git(directory: &Path, args: &[&str]) -> String {
    let output = test_support::isolated_git_command(directory).args(args).output().expect("git");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).expect("utf8").trim().to_owned()
}
