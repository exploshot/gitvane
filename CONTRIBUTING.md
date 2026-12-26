# Contributing to GitVane

## Report a problem or an idea

Open a [GitHub issue](https://github.com/exploshot/gitvane/issues), or choose **Send feedback** in the app, which reaches our help desk and can attach a screenshot and logs. Logs are redacted and previewed before sending. Use the help desk when the report holds something you do not want to be public. For a security problem follow [`SECURITY.md`](SECURITY.md).

For a larger change, open an issue before you write code.

## Send a change

1. Fork the repository and make a branch from `main`.
2. Keep the change small and give each user-visible bug fix a test that fails without it.
3. Run `make verify-fast`. It checks format and lints and runs the tests of the crates you touched. The [README](README.md#getting-started) explains the setup.
4. Sign off every commit with `git commit -s` and open a pull request against `main`.

A check with lints and tests, without any secret, runs on GitHub's runners after the owner approves it. It can take up to 90 minutes and is not the final verification. That one runs on our own machines: a maintainer reads the change and then starts it for the exact commit, and again after every new push. It stops at a commit without a sign-off and says in a comment which one. Changes to `.github/`, `ci/`, `tools/`, `nix/`, `flake.nix`, `Makefile`, a `build.rs` or a `Cargo.toml` take longer to review, so keep them out of a change that does not need them.

## Rules for the code

- Errors are typed and come from `shared-errors`. `unwrap`, `expect`, `panic!` and silent defaults are not used outside tests.
- Tests live in files under `tests/`.
- Git access goes through `git-engine`, network access through `providers`, stored data through `store`.
- Everything from a provider, a repository or an agent is untrusted input and is validated.
- Names explain the code; comments are rare and short.

## Developer Certificate of Origin

Contributions are accepted under the [Developer Certificate of Origin 1.1](https://developercertificate.org/) and the project's Apache-2.0 license. The `Signed-off-by` line certifies that you have the right to submit the work. Its address must be the author address of the commit.
