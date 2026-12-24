# GitVane

GitVane is a native desktop Git client with pull request review built in. It is written in Rust on GPUI, works on your local repositories, and comes with `gv`, a command-line client on the same core.

GitVane is in early development. The build targets macOS on Apple silicon and Linux on x86_64. Packaging produces a Debian package and a macOS app archive, with optional signing and notarization. Test versions may come without Apple's signature; macOS then asks before the first start. See the [tester guide](docs/install-testers.md) for build and installation steps.

## What it does

- **Git client:** commit graph and history search, file, hunk and line staging, branches, tags, stashes, remotes, submodules, worktrees, interactive rebase, conflict resolution and recovery after an interrupted operation.
- **Pull request review:** GitHub, GitLab and Forgejo pull requests with diffs, threads, checks and local review drafts. Connect an account to use a host. Available actions depend on the host and server version.
- **Stacks:** build, restack, submit and merge stacked branches, and import stacks made with other tools.
- **Team spaces:** share branch reviews, local pull request reviews and, with your approval, programmes through an end-to-end encrypted space. Create or join a space, link repositories, admit or remove members and devices, and recover access with a recovery code. Spaces need a GitVane account and a configured relay. New devices can read the space's history; removing a device cannot erase what it already received.
- **Issue trackers:** connect YouTrack or Jira Cloud, browse issues and previews, add comments and change issue state. Repository issues also come from GitHub, GitLab and Forgejo.
- **Dependency insights:** inspect Cargo and npm dependencies, compare revisions and see dependency changes in diffs. Online release and advisory lookups require enabling online scans.
- **Remote repositories:** work on a repository on another machine through SSH and the `gitvane-daemon` service.
- **Agents (experimental):** run coding agents in their own worktree, on this computer or inside a virtual machine, and review what they did. You choose [where agents may run](docs/agents.md) for each repository. This part changes often.

Provider tokens are stored in the keychain of the operating system.

## Getting started

To install the app for testing, follow [`docs/install-testers.md`](docs/install-testers.md). The rest of this section is for developers.

Enter the Nix development shell with `nix develop`, or run `direnv allow` once. It provides the pinned Rust toolchain and Dagger. Builds and tests run in Dagger, so Docker must be running; copy `.env.dagger.example` to `.env.dagger` to use another engine.

```sh
make gpui-macos-binary   # desktop app, into dist/gpui-macos/
make gpui-linux-binary   # desktop app, into dist/gpui-linux/
make build-cli           # gv, into dist/cli/<target>/
make build-daemon        # gitvane-daemon, into dist/daemon-bundles/<target>/
make gpui-bundle GPUI_BUNDLE_TARGET=linux  # Debian package, into dist/gpui-bundle-linux/
```

Desktop and daemon exports require a clean working tree to record their source commit. The macOS build needs the macOS SDK, which comes with the Xcode command line tools. Build commands and output checks are defined in `Makefile` and `ci/src/index.ts`.

## Repository layout

| Path | Content |
| --- | --- |
| `crates/gitvane-gpui` | Desktop app |
| `crates/cli`, `crates/daemon`, `crates/daemon-binding` | `gv`, the headless daemon and its client |
| `crates/workspace-runtime`, `crates/gitvane-core` | Operations shared by the app, `gv` and the daemon |
| `crates/git-engine` | All Git reads and writes |
| `crates/providers` | GitHub, GitLab, Forgejo and issue tracker access, sign-in |
| `crates/providers/remote` | SSH bootstrap, daemon staging and remote transport |
| `crates/companion-client`, `crates/companion-client-ffi` | Companion protocol client and UniFFI bindings for Swift |
| `companion/ios` | SwiftUI iPhone app and preview host; it uses the Rust client, built with `make companion-ios-lib` |
| `crates/store` | Local caches and durable data |
| `crates/agents`, `crates/agent-mcp` | Agent isolation, leases and the MCP tool server |
| `crates/review-analysis`, `crates/dependency-insights`, `crates/team-docs` | Review order, dependency analysis, shared documents |
| `crates/shared-types`, `crates/shared-errors`, `crates/test-support` | Shared types, errors and test helpers |
| `ci`, `tools`, `nix`, `packaging` | Build, checks and packaging |

More: [`gv`](crates/cli/README.md), [`gitvane-daemon`](crates/daemon/README.md), [contributing](CONTRIBUTING.md), [working on the code](AGENTS.md), [maintaining](docs/maintaining.md), [security](SECURITY.md).

## License

Apache-2.0, see [`LICENSE`](LICENSE). Licenses of the dependencies are in [`THIRD_PARTY_NOTICES.txt`](THIRD_PARTY_NOTICES.txt).
