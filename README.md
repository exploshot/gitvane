# GitVane

<picture>
  <source srcset="docs/brand/assets/gitvane-lockup-on-dark.svg" media="(prefers-color-scheme: dark)" />
  <img src="docs/brand/assets/gitvane-lockup-on-light.svg" alt="GitVane" width="265" height="88" />
</picture>

GitVane is a desktop Git client with built-in pull request review and a path toward multi-agent development. The repository is named **NGG**. It brings local Git work, review, and workspace management into one macOS or Linux app, with a standalone `gv` command-line interface.

## What works today

- **Git client:** Browse a virtualized commit graph; inspect status and diffs; stage files and hunks; create and amend commits; manage branches, tags, stashes, remotes, and worktrees; and run merge, rebase, conflict-resolution, and recovery workflows. The graph uses Canvas 2D.
- **Review:** View a pull request inbox and review workspace, inspect file diffs, save review drafts, and submit reviews through the GitHub and GitLab provider adapters. Local pull requests and review threads are also implemented. Provider sign-in and live cloud access require configured credentials; see the [OAuth guide](docs/provider-oauth-onboarding.md).
- **Workspaces and automation:** Manage local worktrees, connect to remote repositories over SSH, and use `gv` for repository operations. `gv mcp` serves CLI commands as MCP tools over stdio. The desktop Agents view currently shows an unavailable dispatch card; autonomous agent dispatch and the full MCP agent runtime are **planned**.

Also **planned**: a `gix` Git backend, WebGL graph rendering, and cloud-hosted agents. The current Git engine uses `git2`. GitVane targets **macOS and Linux**; there is **no Windows release**.

## Getting started

### Desktop app

Use a macOS or Linux desktop bundle from the [desktop bundle workflow](.github/workflows/desktop-bundles.yml), or build one from a clean checkout with `make tauri-bundle TAURI_BUNDLE_TARGET=<target>`. The [desktop bundles guide](tools/ci/desktop-bundles.md) lists supported targets, output paths, macOS SDK requirements, signing, and CI artifacts. On launch, open a local repository from the app.

### `gv` CLI

From the repository root, build the standalone executable with Dagger:

```sh
make build-cli
./dist/cli/$(make --no-print-directory -s print-cli-target)/gv --help
```

`gv` includes status, log and graph, diff, staging, commit, branch, worktree, stash, merge, rebase, PR, review, and MCP commands. Run `gv --help` for the command list and `gv <command> --help` for its options. The [CLI guide](crates/cli/README.md) covers output formats, exit codes and repository scope. The build exports to `dist/cli/<target>/gv`; `CLI_TARGET` selects `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`, or `aarch64-unknown-linux-gnu`. It defaults to `aarch64-apple-darwin` on every macOS host, including Intel Macs, and to the matching architecture on supported Linux hosts. Commands print human-readable output by default; add `--json` for versioned machine-readable output.

## Development

Enter the [Nix development shell](flake.nix) with `nix develop`, or enable [direnv](.envrc). From the repository root:

| Command | Purpose |
| --- | --- |
| `TE_GATE_LOCK_WAIT=90 make verify-fast` | Rust formatting, Clippy and `tools/ci/tests` Python tests |
| `make verify` | Full verification gate |
| `make generate-types` | Generate local TypeScript IPC bindings |
| `make build-cli` | Build and export `gv` |
| `make tauri-bundle TAURI_BUNDLE_TARGET=<target>` | Build a desktop bundle for a supported target |
| `pnpm dev` | Start the Vite development server for UI work |

Make routes builds and tests through the configured Dagger engine; do not run Cargo or pnpm build/test/check commands on the host. `pnpm dev` is the permitted local development server. The [desktop bundles guide](tools/ci/desktop-bundles.md) covers target-specific prerequisites.

### IPC bindings

Rust commands registered in [src-tauri/src/lib.rs](src-tauri/src/lib.rs) are the source of truth. `src/types/generated/` is ignored; never edit generated bindings. Run `make generate-types` for editor bindings. Dagger generates them for frontend checks and builds. The full `make verify` gate runs `src/tests/bindings-coverage.spec.ts` to compare registered commands and generated signatures; `verify-fast` checks only Rust formatting and Clippy.

### Repository layout

The Rust rows match the workspace members in [Cargo.toml](Cargo.toml).

| Path | Role |
| --- | --- |
| `src/` | Vue desktop interface, stores, composables, and views |
| `src-tauri/` | Tauri app shell and typed IPC commands |
| `crates/shared-errors/` | Shared typed errors |
| `crates/shared-types/` | Shared DTOs and IPC types |
| `crates/git-engine/` | Git operations, graph, diffs, staging, and worktrees |
| `crates/gitvane-core/` | Shared application operations |
| `crates/review-analysis/` | Pull request review analysis |
| `crates/dependency-insights/` | Dependency analysis |
| `crates/store/` | Local cache and durable storage |
| `crates/workspace-runtime/` | Repository operations, jobs, and leases |
| `crates/agents/` | Worker process and lease primitives |
| `crates/providers/` | Provider APIs, OAuth, and credentials |
| `crates/providers/remote/` | Remote provider transport |
| `crates/daemon-binding/` | Daemon transport binding |
| `crates/daemon/` | Standalone daemon process |
| `crates/cli/` | Standalone `gv` command-line interface |

## Guides

- [Provider OAuth onboarding](docs/provider-oauth-onboarding.md)
- [Remote host transport](docs/remote-host-transport.md)
- [Rebase recovery](docs/rebase-recovery.md)
- [Worktree WIP comparison](docs/worktree-wip-diff.md)
- [Proposed architecture and roadmap](docs/architecture-plan.md)
