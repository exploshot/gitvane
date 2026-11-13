# GitVane

GitVane is a desktop Git client and pull request review suite, with workspace tools and a standalone command-line client. Its three pillars are local Git workflows, integrated pull request review, and multi-agent development. The Git client, review surfaces, workspace runtime, daemon, and `gv` CLI are implemented. Phase 4 is in progress: the agent runtime, MCP tool execution for agents, and multi-agent orchestration remain planned; the existing `gv mcp` command and development MCP bridge do not provide that runtime.

## Features

- **Git client:** browse commit history, inspect repository status and diffs, stage files and hunks, manage branches, tags, remotes and stashes, and perform commits, merges, rebases, conflict recovery, and worktree operations. The graph uses a fixed-row virtualizer and Canvas 2D.
- **Pull request review:** browse pull requests and review workspaces, inspect diffs, save review drafts, and submit reviews through GitHub and GitLab provider integrations. Provider access requires configured credentials.
- **Stacks:** create and inspect branch stacks, preview and apply restacks, and manage stack submission, import, recovery, and restore points.
- Structural merge resolution is enabled by default for merge and restack conflicts. The repository setting is saved in GitVane's SQLite store and appears in the repository settings panel. Use `gv --repo PATH repo settings show` to see application and repository settings, or `gv --repo PATH repo settings set repository.structuralMergeEnabled false` to disable it for one repository.
- **Worktrees and remote repositories:** manage local worktrees and connect to remote repositories using the SSH transport. Desktop commands include remote worker and routing operations.
- **Daemon and CLI:** `gitvane-daemon` serves authenticated repository operations over a same-user Unix socket. The standalone `gv` CLI provides Git, stack, PR, review, lease, schema, and MCP commands; see [`gv --help`](crates/cli/README.md).
- **Agent foundation:** worker and lease isolation primitives exist. Agent lifecycle, model adapters, the agent MCP runtime, and the observability panel are planned as part of Phase 4.

## Architecture

The Rust workspace contains these 15 members, listed from the workspace manifest:

| Workspace member | Role |
| --- | --- |
| `src-tauri` | Desktop application shell and typed Tauri IPC commands |
| `crates/shared-errors` | Shared typed errors |
| `crates/shared-types` | Shared data transfer types |
| `crates/git-engine` | Git graph, repository operations, diffs, stacks, and worktrees |
| `crates/gitvane-core` | Shared provider, pull request, review, stack, and branch workflows |
| `crates/review-analysis` | Review graph analysis and stack reconciliation |
| `crates/dependency-insights` | Dependency manifest and version analysis |
| `crates/store` | Local caches and durable application data |
| `crates/workspace-runtime` | Shared repository operations, jobs, leases, and watches |
| `crates/agents` | Worker and lease isolation primitives |
| `crates/providers` | Provider APIs, credentials, and OAuth sessions |
| `crates/providers/remote` | SSH remote transport |
| `crates/daemon-binding` | Client binding for daemon operations and watch streams |
| `crates/daemon` | Headless repository daemon executable |
| `crates/cli` | Standalone `gv` command-line executable |

The desktop frontend uses Vue 3, Vite, Tailwind CSS, and Pinia. The frontend communicates with the Rust application through Tauri IPC.

## Getting started

Testers: install a CI-built bundle with [`docs/install-testers.md`](docs/install-testers.md). The rest of this section is the developer path.

Enter the Nix development shell with `nix develop`, or enable direnv with `direnv allow` in a checkout with direnv installed. The flake provides the pinned Rust, Node.js, pnpm, Dagger, and desktop development dependencies for macOS and Linux.

Start the desktop development environment and its MCP bridge from the repository root:

```sh
pnpm dev
pnpm dev:mcp
```

Build the desktop app, refresh `src/types/generated` and build the remote daemon bundle with one locked Make target:

```sh
make build
```

The target selects macOS arm64 or the host Linux architecture (`x86_64` or `aarch64`).
Set `TAURI_TARGET` to select another supported target; `TAURI_QA_MCP` defaults to `false`.
Linux output goes to `dist/tauri/<target>/release/`, and the experimental macOS
executable goes to `dist/tauri-experimental/aarch64-apple-darwin/release/`.
The daemon bundle for the same host (`x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`
or `aarch64-apple-darwin`) goes to `dist/daemon-bundles/<target>/`, where `pnpm dev` and
`pnpm dev:mcp` look it up; `DAEMON_TARGET` overrides it, and the macOS target needs `MACOS_SDK` or `xcrun`.

Build the standalone `gv` executable and its structural merge helper with the Make target, which runs the build through Dagger and exports both to `dist/cli/<target>/`:

```sh
make build-cli
```

Run `make install-cli` to install both executables into `../ngg-tools` for development. Set `CLI_INSTALL_DIR` to select another tool directory.

`CLI_TARGET` can select `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`, or `aarch64-unknown-linux-gnu`. GitVane targets macOS and Linux; Windows is not a supported platform.

## Verification

Both verification targets run through the configured Dagger engine; Rust and frontend build or test steps are not run directly on the host.

```sh
make verify-fast
make verify
```

`verify-fast` runs the fast verification lanes without the full test suite. `verify` runs the full verification gate, including tests.

`make verify-fast LANE_PACKAGE=<package> LANE_TESTS="<target> ..."` also runs the named test targets of one workspace package. Before any build the lane resolves both from `cargo metadata` and the consolidated `main.rs` module lists, and an unknown package or target fails the Rust lane before fmt, clippy and any build, naming the valid ones. A target is addressed as one of:

- a `[[test]]` or `tests/*.rs` target name (`gitvane-core` + `issue_tracker_origin`);
- a module of a consolidated integration binary, by module name (`ngg` + `agent_leases`);
- a module pulled in with `#[path] mod`, by the test file that includes it: `gitvane-core` `live_guest_layers` runs under `issue_tracker_origin`;
- `lib`, the unit tests of the package library: the `gitvane-cli` unit tests in `crates/cli/tests/unit` (`review_local`) run as `LANE_PACKAGE=gitvane-cli LANE_TESTS=lib`.

## Repository layout and guides

- [`src/`](src/) — Vue application, views, components, and stores
- [`src-tauri/`](src-tauri/) — Tauri shell and IPC commands
- [`crates/`](crates/) — Rust workspace crates
- [`ci/`](ci/) — Dagger CI module
- [`docs/install-testers.md`](docs/install-testers.md) — install CI-built bundles for testing
- [`tools/ci/desktop-bundles.md`](tools/ci/desktop-bundles.md) — desktop bundle targets and requirements
- [`crates/cli/README.md`](crates/cli/README.md) — CLI usage and output
- [`crates/daemon/README.md`](crates/daemon/README.md) — daemon setup and transport
- [`docs/provider-oauth-onboarding.md`](docs/provider-oauth-onboarding.md) — provider authentication
- [`docs/remote-host-transport.md`](docs/remote-host-transport.md) — remote host transport
- [`docs/rebase-recovery.md`](docs/rebase-recovery.md) — rebase recovery
- [`docs/worktree-wip-diff.md`](docs/worktree-wip-diff.md) — worktree WIP comparison
- [`docs/architecture-plan.md`](docs/architecture-plan.md) — proposed architecture
- NGG-A-1 master plan
- [`docs/plans/phase4-implementation.md`](docs/plans/phase4-implementation.md) — Phase 4 status and plan
- [`docs/plans/phase4/`](docs/plans/phase4/) — Phase 4 design notes and specifications
- [`docs/plans/phase4.5-native-ui.md`](docs/plans/phase4.5-native-ui.md) — Phase 4.5 plan: native GPUI frontend replacing Tauri
- [`docs/plans/storage-engine.md`](docs/plans/storage-engine.md) — storage engine plan: one GitVane store on redb 4.5 `MultiWriter`, replacing SQLite
