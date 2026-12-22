# GitVane

GitVane is a native desktop Git client with pull request review built in. It is written in Rust on GPUI, works on your local repositories, and comes with `gv`, a command-line client on the same core.

GitVane is in early development. There is no signed or downloadable installer yet, so you build it from source. macOS on Apple silicon and Linux on x86_64 are supported; Windows is not planned.

## What it does

- **Git client:** commit graph and history search, file, hunk and line staging, branches, tags, stashes, remotes, submodules, worktrees, interactive rebase, conflict resolution and recovery after an interrupted operation.
- **Pull request review:** GitHub and GitLab pull requests with diffs, threads, checks and drafts that are kept on your machine until you submit them. Sign in with an account first.
- **Stacks:** build, restack, submit and merge stacked branches, and import stacks made with other tools.
- **Remote repositories:** work on a repository on another machine through SSH and the `gitvane-daemon` service.
- **Agents (experimental):** run coding agents in their own worktree inside a virtual machine and review what they did. This part changes often.

Provider tokens are stored in the keychain of the operating system.

## Getting started

To install the app for testing, follow [`docs/install-testers.md`](docs/install-testers.md). The rest of this section is for developers.

Enter the Nix development shell with `nix develop`, or run `direnv allow` once. It provides the pinned Rust toolchain and Dagger. Builds and tests run in Dagger, so Docker must be running; copy `.env.dagger.example` to `.env.dagger` to use another engine.

```sh
make gpui-macos-binary   # desktop app, into dist/gpui-macos/
make gpui-linux-binary   # desktop app, into dist/gpui-linux/
make build-cli           # gv, into dist/cli/<target>/
make build-daemon        # gitvane-daemon, into dist/daemon-bundles/<target>/
```

The macOS build needs the macOS SDK, which comes with the Xcode command line tools.

## Repository layout

| Path | Content |
| --- | --- |
| `crates/gitvane-gpui` | Desktop app |
| `crates/cli`, `crates/daemon`, `crates/daemon-binding` | `gv`, the headless daemon and its client |
| `crates/workspace-runtime`, `crates/gitvane-core` | Operations shared by the app, `gv` and the daemon |
| `crates/git-engine` | All Git reads and writes |
| `crates/providers` | GitHub, GitLab and issue tracker access, sign-in, SSH transport |
| `crates/store` | Local caches and durable data |
| `crates/agents`, `crates/agent-mcp` | Agent isolation, leases and the MCP tool server |
| `crates/review-analysis`, `crates/dependency-insights`, `crates/team-docs` | Review order, dependency analysis, shared documents |
| `crates/shared-types`, `crates/shared-errors`, `crates/test-support` | Shared types, errors and test helpers |
| `ci`, `tools`, `nix`, `packaging` | Build, checks and packaging |

More: [`gv`](crates/cli/README.md), [`gitvane-daemon`](crates/daemon/README.md), [contributing](CONTRIBUTING.md), [maintaining](docs/maintaining.md), [security](SECURITY.md).

## License

Apache-2.0, see [`LICENSE`](LICENSE). Licenses of the dependencies are in [`THIRD_PARTY_NOTICES.txt`](THIRD_PARTY_NOTICES.txt).
