# Standalone CLI (NGG-476)

`gv worktree list --repo <directory> --json` lists the main and linked local
worktrees through the same `workspace-runtime::reads::execute_read` operation
used by the application. No GUI process is needed. `gv --help` lists the
implemented syntax; `gv --version` prints the package version. Clap derive owns
the typed command/option grammar, help, version, and validation; unsupported
commands, duplicate options, and extra arguments are rejected.

The explicit repository argument authorizes only an ephemeral, process-local
repository scope. The command does not open GUI durable stores, restore GUI
grants, contact providers, start watchers, or perform Git mutations.

For operations and errors requested with `--json`, standard output contains one
JSON document and a newline. Success has
`schemaVersion: 1`, `status: "success"`, and the shared runtime `result`
(`operation: "worktrees"`, `data: Worktree[]`). Failure has `schemaVersion: 1`,
`status: "failure"`, `code`, and diagnostic `message`. Codes are
`invalidArguments` or `repositoryReadFailed`; messages are not stable codes.
Exit status is zero for success/help/version, one for repository refusal, and
two for invalid arguments. Argument errors without `--json` use conventional
Clap diagnostics on stderr; help/version use plain text on stdout. Output-channel failures
are propagated as typed errors on stderr because stdout cannot be relied on.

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
