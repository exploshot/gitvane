# GitVane

GitVane is a desktop Git client and pull request review suite, with workspace tools and a standalone command-line client. Its three pillars are local Git workflows, integrated pull request review, and multi-agent development. The Git client, review surfaces, workspace runtime, daemon, and `gv` CLI are implemented. Phase 4 is in progress: the agent runtime, MCP tool execution for agents, and multi-agent orchestration remain planned; the existing `gv mcp` command does not provide that runtime.

## Features

- **Git client:** browse commit history, inspect repository status and diffs, stage files and hunks, manage branches, tags, remotes and stashes, and perform commits, merges, rebases, conflict recovery, and worktree operations. The graph uses a fixed-row virtualizer drawn natively in GPUI.
- **Pull request review:** browse pull requests and review workspaces, inspect diffs, save review drafts, and submit reviews through GitHub and GitLab provider integrations. Provider access requires configured credentials.
- **Stacks:** create and inspect branch stacks, preview and apply restacks, and manage stack submission, import, recovery, and restore points.
- Structural merge resolution is enabled by default for merge and restack conflicts. The repository setting is saved in GitVane's SQLite store and appears in the repository settings panel. Use `gv --repo PATH repo settings show` to see application and repository settings, or `gv --repo PATH repo settings set repository.structuralMergeEnabled false` to disable it for one repository.
- **Worktrees and remote repositories:** manage local worktrees and connect to remote repositories using the SSH transport. Desktop commands include remote worker and routing operations.
- **Daemon and CLI:** `gitvane-daemon` serves authenticated repository operations over a same-user Unix socket. The standalone `gv` CLI provides Git, stack, PR, review, lease, schema, and MCP commands; see [`gv --help`](crates/cli/README.md).
- **Agent foundation:** worker and lease isolation primitives exist. Agent lifecycle, model adapters, the agent MCP runtime, and the observability panel are planned as part of Phase 4.

## Architecture

The Rust workspace contains these 17 members, listed from the workspace manifest:

| Workspace member | Role |
| --- | --- |
| `crates/gitvane-gpui` | Native desktop application built on GPUI |
| `crates/shared-errors` | Shared typed errors |
| `crates/shared-types` | Shared data transfer types |
| `crates/git-engine` | Git graph, repository operations, diffs, stacks, and worktrees |
| `crates/gitvane-core` | Shared provider, pull request, review, stack, and branch workflows |
| `crates/companion-client` | Client half of the phone companion protocol |
| `crates/review-analysis` | Review graph analysis and stack reconciliation |
| `crates/dependency-insights` | Dependency manifest and version analysis |
| `crates/store` | Local caches and durable application data |
| `crates/workspace-runtime` | Shared repository operations, jobs, leases, and watches |
| `crates/agents` | Worker and lease isolation primitives |
| `crates/agent-mcp` | MCP tool server, broker, relay and run host for agent runs |
| `crates/providers` | Provider APIs, credentials, and OAuth sessions |
| `crates/providers/remote` | SSH remote transport |
| `crates/daemon-binding` | Client binding for daemon operations and watch streams |
| `crates/daemon` | Headless repository daemon executable |
| `crates/cli` | Standalone `gv` command-line executable |

The desktop app is native Rust on GPUI with no webview. It calls `workspace-runtime` and `gitvane-core` directly; there is no IPC layer.

## Getting started

Testers: build the GPUI app with [`docs/install-testers.md`](docs/install-testers.md). The rest of this section is the developer path.

Enter the Nix development shell with `nix develop`, or enable direnv with `direnv allow` in a checkout with direnv installed. The flake provides the pinned Rust, Dagger, and desktop development dependencies for macOS and Linux.

Build the desktop app through Dagger with one of these Make targets:

```sh
make gpui-macos-binary
make gpui-linux-binary
```

Output goes to `dist/gpui-macos/` and `dist/gpui-linux/`. Signed, installable bundles are tracked in NGG-3645.

Build the remote daemon bundle with `make build-daemon`; it goes to `dist/daemon-bundles/<target>/`.

Build the standalone `gv` executable and its structural merge helper with the Make target, which runs the build through Dagger and exports both to `dist/cli/<target>/`:

```sh
make build-cli
```

Run `make install-cli` to install both executables into `../ngg-tools` for development. Set `CLI_INSTALL_DIR` to select another tool directory. After `make gpui-macos-binary`, `make install-cli-from-app` installs the `gv` of that build without a second build.

`CLI_TARGET` can select `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`, or `aarch64-unknown-linux-gnu`. GitVane targets macOS and Linux; Windows is not a supported platform.

## Verification

Both verification targets run through the configured Dagger engine; Rust build and test steps are not run directly on the host.

```sh
make verify-fast
make verify
```

`verify-fast` runs the fast verification lanes without the full test suite. `verify` runs the full verification gate, including tests.

`make verify-fast` also runs the test targets of every workspace package the range since `origin/main` touches, in the same Dagger call and 15-minute budget. `tools/ci/touched_lanes.py` derives them and the run writes `.gate.fast.lanes` naming the covered packages and targets. An unknown package or target fails the Rust lane before fmt, clippy and any build, naming the valid ones. A target is one of:

- a `[[test]]` or `tests/*.rs` target name (`gitvane-core` + `issue_tracker_origin`);
- a module of a consolidated integration binary, by module name (`gitvane-cli` + `accounts_issues`);
- a module pulled in with `#[path] mod`, by the test file that includes it: `gitvane-core` `gitlab_token_scope_map` runs under `issue_tracker_origin`;
- `lib`, the unit tests of the package library: the `gitvane-cli` unit tests in `crates/cli/tests/unit` (`review_local`) run as `gitvane-cli:lib`.

## Repository layout and guides

- [`crates/gitvane-gpui/`](crates/gitvane-gpui/) — GPUI desktop app
- [`crates/`](crates/) — Rust workspace crates
- [`ci/`](ci/) — Dagger CI module
- [`docs/install-testers.md`](docs/install-testers.md) — build and install the GPUI app for testing
- [`crates/cli/README.md`](crates/cli/README.md) — CLI usage and output
- [`crates/daemon/README.md`](crates/daemon/README.md) — daemon setup and transport
- Provider OAuth onboarding — provider authentication
- Remote host transport — remote host transport
- Rebase recovery — rebase recovery
- Worktree WIP diff — worktree WIP comparison
- Proposed architecture plan — proposed architecture
- NGG-A-1 master plan
- Phase 4 implementation plan — Phase 4 status and plan
- Phase 4 design notes and specifications: NGG-A-56 to NGG-A-71
- Phase 4.5 native UI plan — native GPUI frontend (Tauri and Vue are removed)
- Storage engine plan — one GitVane store on redb 4.5 `MultiWriter`, replacing SQLite
