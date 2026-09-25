# Standalone CLI (NGG-476)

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

The configured Dagger engine builds only `gv`, with one Cargo build job, then
downloads the finished executable to `dist/cli/<target>/gv`. No local Cargo build
or GUI process runs. The command shares the gate lock and preserves the previous
exported executable if building or exporting fails.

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

The explicit repository argument authorizes only an ephemeral, process-local
repository scope. The command does not open GUI durable stores, restore GUI
grants, contact providers, start watchers, or perform Git mutations.

Human `status` and `conflicts list` paths are relative to the invocation
directory when `status.relativePaths` is true (the Git default). Setting it to
false prints repository-root-relative paths. Their `--json` paths always stay
repository-root-relative.

For operations and errors requested with `--json`, standard output contains one
JSON document and a newline. Success has
`schemaVersion: 1`, `status: "success"`, and the shared runtime `result`
(`operation: "worktrees"`, `data: Worktree[]`). Failure has `schemaVersion: 1`,
`status: "failure"`, `code`, `class`, and diagnostic `message`. The `gv schema`
command lists the current error codes and exit classes; messages are not stable
codes. Exit status is 0 for success/help/version, 1 for internal errors, 2 for
invalid input, 3 for not found, 4 for refusal, 5 for conflict, 6 for busy,
7 for credentials, and 8 for transport errors. An unknown revision returns
`revision_not_found` with exit 3; a malformed revision returns `invalid_input`
with exit 2. The JSON envelope remains at schema version 1. Argument errors
without `--json` use conventional Clap diagnostics on stderr; help/version use
plain text on stdout. Output-channel failures are propagated as typed errors on
stderr because stdout cannot be relied on.

This is the initial read-only Tier-B slice, not completion of NGG-476. Tier-A
stack/review/inbox commands, detailed refusal taxonomy, command schemas,
remote-daemon parity, shared grants/durable state, and mutations remain open.
NGG-472–475 are prerequisites for those shared-state/domain operations.

Orchestrator validation on the sanctioned remote gate:

```sh
cargo test --locked -p gitvane-cli
cargo clippy --locked -p gitvane-cli --all-targets -- -D warnings
```

The binary integration test creates a disposable real linked worktree, checks
runtime-derived population and commit identities, and compares recursive file
inventory, bytes, and modification times before/after the read.
