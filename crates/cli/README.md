# Standalone CLI

`gv worktree list --repo <directory>` lists the main and linked local
worktrees through the same `workspace-runtime::reads::execute_read` operation
used by the application. No GUI process is needed. `gv --help` lists the
implemented syntax; `gv --version` prints the package version. Clap derive owns
the typed command/option grammar, help, version, and validation; unsupported
commands, duplicate options, and extra arguments are rejected.

## Build with Dagger

From the repository root:

```sh
make build-cli
./dist/cli/$(make --no-print-directory -s print-cli-target)/gv --help
```

`CLI_TARGET` selects what is built and defaults to the host:
`x86_64-unknown-linux-gnu` or `aarch64-unknown-linux-gnu` on Linux, and
`aarch64-apple-darwin` on macOS. Any other value is refused. Pass it explicitly
to cross-build, for example `make build-cli CLI_TARGET=aarch64-apple-darwin`.

The configured Dagger engine builds `gv` and `gitvane-structural-helper`, then
downloads both executables to `dist/cli/<target>/`. No local Cargo build or GUI
process runs. The command shares the gate lock and preserves the previous
exported pair if building or exporting fails. Run `make install-cli` to install
both beside each other in `../ngg-tools`, or set `CLI_INSTALL_DIR` to choose
another development tool directory. For the host target it starts the new `gv`
once before it switches to it; if that fails, the installed `gv` stays.

A Linux target builds natively: the engine's own Rust host must equal the
requested target, so an `aarch64-unknown-linux-gnu` build needs an arm64 engine.
The export checks the ELF architecture. This lane needs no SDK and never
consults `xcrun`.

A Darwin target cross-compiles, and the macOS SDK is supplied as a Dagger
directory from `xcrun --sdk macosx --show-sdk-path`. To select another installed SDK, use
`make build-cli MACOS_SDK=/absolute/path/to/MacOSX.sdk`. The SDK is uploaded to
the configured engine; it is not downloaded from a third party. The builder uses
Rust 1.98, cargo-zigbuild 0.23.3, Zig 0.16.0, and the CLI-only `macos-cross`
feature for vendored OpenSSL. The deployment target is macOS 11.0.

The Darwin export checks Mach-O ARM64 format. Native smoke testing of the exported
binary is still required to establish SDK/toolchain compatibility and runtime
linking; this development artifact is not signed distribution packaging.

Human output is the default: a titled table with branch, full HEAD, status, and
complete path. The runtime’s first worktree stays first; remaining rows sort by
branch and path. No row is guessed to be the main worktree. Unicode display
widths align columns; controls are escaped. Output is plain text, including when
piped. Empty results are explicit; human errors go to stderr. `--json` opts into
the unchanged versioned machine response.

Command-owned view layout and typed row projection live in `src/views/worktrees.rs`;
shared pure table/error rendering lives in `src/views/mod.rs`. This is normal
command output, with no interactive terminal mode or background refresh.

The explicit repository argument authorizes an ephemeral, process-local
repository scope. Agent bus, tooling, and conflict commands use a peer
connection to the app data store. Bus commands address the registered human
principal; conflict acceptance uses the repository mutation gate and applies
validated resolutions to the paused worktree.

`gv --repo PATH repo settings show` displays application settings under `app`
and the selected repository's settings under `repository`. Structural merge
resolution is enabled when a repository has no saved settings row. Use
`gv --repo PATH repo settings set repository.structuralMergeEnabled false` to
disable it for that repository. Application keys use the `app.` prefix, such as
`app.appearance.fontSizePx`, `app.appearance.scalePercent`, and
`app.branchIntegration.defaultOperation`. `gv settings get
app.appearance.scalePercent` reads the shared appearance scale; `set` accepts
one typed key and value at a time.

Human `status` and `conflicts list` paths are relative to the invocation
directory when `status.relativePaths` is true (the Git default). Setting it to
false prints repository-root-relative paths. Their `--json` paths always stay
repository-root-relative. `conflicts resolve` accepts the path printed by the
human `conflicts list`, including a leading `./`. The resolutions passed to
`git conflicts resolve-plan` and `branch integrate resolve` carry the
`workdirOid` of the listed conflict; both refuse a file that changed since.

For operations and errors requested with `--json`, standard output contains one
JSON document and a newline. Success has
`schemaVersion: 1`, `status: "success"`, and the shared runtime `result`
(`operation: "worktrees"`, `data: Worktree[]`). Failure has `schemaVersion: 1`,
`status: "failure"`, `code`, `class`, and diagnostic `message`. The `gv schema`
command lists the current error codes and exit classes; messages are not stable
codes. Exit status is 0 for success/help/version, 2 for invalid input, 3 for not
found, 4 for refusal, 5 for conflict, 6 for busy, 7 for credentials, 8 for
transport errors, 9 for unavailable, 10 for partial busy, and 11 for internal
errors. Git-compatible pathspec and missing-mainline refusals can exit 128; a
closed output pipe exits 141. `gv merge-base --is-ancestor` exits 1 for a false answer only. An
unknown revision returns `revision_not_found` with exit 3; a malformed
revision returns `invalid_input` with exit 2. The JSON envelope remains at schema version 1. Argument errors
without `--json` use conventional Clap diagnostics on stderr; help/version use
plain text on stdout. Output-channel failures are propagated as typed errors on
stderr because stdout cannot be relied on.

Beyond these reads, `gv` provides stack, review, PR, schema and MCP commands,
and Git mutations (stage, commit, reset, revert, branch, tag, remote, stash,
checkout, merge, rebase, fetch, pull, push, lease) through `workspace-runtime`.
Run `gv --help` for the current command surface.

`gv agent bus`, `gv agent tool`, and `gv agent conflict` expose messaging,
tooling decisions, and conflict proposals through the same shared services as
the GUI. Standalone conflict dispatch discovers a running daemon for the selected
repository and returns the daemon-hosted run's typed state. `--remote` and
`--grant` select a daemon explicitly. Issue tracker bindings of a `--remote`
repository also need `--ssh-host [USER@]HOST[:PORT]`, the host as the app names it. An
authorized `gv mcp` session keeps a shared run host alive for conflict
availability and dispatch.
Automatic VM resource discovery uses only the bundle adjacent to `gv`. Local
review commands accept an explicit `--resource-dir`. The daemon accepts
`GITVANE_RESOURCE_DIR` for an explicitly configured guest bundle.
MCP advertises bus inbox/read/send/ack,
tooling reads, and conflict reads. Starting `gv mcp` with
`--authorize-conflict-operations` also advertises conflict dispatch and accept.
Tool grant approval, approval scope changes, and server activation changes are
CLI only, as are changes to settings and to the recent repository list. So is
every write to an outside service: push, remote branch deletion, stack submit
and land, pull request and issue changes, and account connections.

`gv log [OPTIONS] [REF]... -- <PATH>...` limits history to commits that changed
the selected paths, following the GUI file-history behavior across renames.
Path-filtered logs support `--oneline`, `--limit`, `--cursor`, refs, and `--json`.
The JSON data includes the request paths and refs, matching commits, and an
optional next cursor. `gv show <REV>:<PATH>` prints a text file from a revision;
binary files are refused and absent paths return a typed not-found error.

From the repository root, `make verify-fast` checks format and lints and runs
the selected tests for changed crates on the configured engine. `make verify`
runs the full gate.

The binary integration test creates a disposable real linked worktree, checks
runtime-derived population and commit identities, and compares recursive file
inventory, bytes, and modification times before/after the read.

`gv merge status` reads an interrupted merge from its worktree, including pending
conflict paths and a recovery session that survives CLI and daemon restarts.
After resolving and staging conflicts, use `gv merge resume --session-json JSON`
(`continue` is also accepted), or `gv merge abort --session-json JSON` to restore
the pre-merge state. Pass the `result.data.session` object from JSON status output
to bind recovery to that exact merge. Omitting `--session-json` reads the current
session before submitting the guarded operation. Recovery refuses replaced or
incompatible sessions and unrelated staged edits. Unrelated unstaged and untracked
changes remain in place. Autostash merges require their native recovery workflow.
