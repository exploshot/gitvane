# Agent environment configuration

Place `.gitvane/agent.yaml` at the repository root. The file is read from the
exact revision prepared for an isolated agent run. Its current schema is:

```yaml
schema_version: 2
setup:
  commands:
    - executable: npm
      args: [ci]
  network:
    allow: [registry.npmjs.org]
inputs:
  - tools/setup.conf
  - config/*.json
toolchain_layers:
  - sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
network:
  agent: []
```

`inputs` is optional. Each entry is a repository-relative file path or glob.
Declare every repository file that can affect setup but is outside the built-in
lockfile and manifest set. Patterns are case-sensitive, and each declared entry
must match at least one tracked file at the prepared revision. An absolute path,
parent-directory component, malformed glob, or unmatched entry refuses the
configuration. Setup arguments that contain an absolute path, a `file:` URL,
or a `..` path component are also refused.
Setup permits only hosts in `setup.network.allow`; an empty list keeps setup
offline. The list accepts DNS names and a wildcard for exactly one leading
label, with at most 64 entries. Credentials remain unavailable during setup.
Commands use direct argument vectors; shell interpreters and `env` are
refused. Setup must use declared repository inputs or vendored caches.
`network.agent` controls the agent phase after setup.

Before setup, the host stages only `agent.yaml` and the selected inputs from the
prepared revision. Symlink inputs contain their resolved target bytes. The guest
mounts that staged tree read-only beneath the setup working directory. A guest
overlay directs setup writes to the scratch output directory. Snapshot reuse requires a
verified restore of that scratch image.
The agent task mounts setup output over its isolated worktree, with the worktree
share as the lower layer and a separate scratch layer for agent edits. After the
task, its edits are written to the worktree share; setup output stays in scratch.
A missing or failed mount refuses the run with
`agent_environment_overlay_unavailable`.

The repository key covers the exact `agent.yaml` bytes, the built-in set,
and every file matched by `inputs`. The runner derives its cache key from that
key, the guest architecture, base image digest, the pinned Codex and Claude CLI
layers, and every mounted toolchain layer digest. Both CLI layers are mounted for
configured environments so status, rebuild, and all agent runs use one key.
Entries are sorted by repository-relative path. The key includes each entry's
path, kind, and content; a symlink contributes its link target string and the
resolved target contents. Targets outside the repository or missing at the
prepared revision are refused. Built-in names are discovered at any repository
depth: `Cargo.lock`, `Cargo.toml`, `package.json`, `package-lock.json`,
`npm-shrinkwrap.json`, `pnpm-lock.yaml`, `yarn.lock`, `bun.lock`, `bun.lockb`,
`deno.lock`, `.npmrc`, `.yarnrc.yml`, `.tool-versions`, `rust-toolchain`,
`rust-toolchain.toml`, `.python-version`, `.nvmrc`, `requirements.txt`,
`pyproject.toml`, `poetry.lock`, `uv.lock`, `Pipfile`, `Pipfile.lock`,
`go.mod`, `go.sum`, `Gemfile`, `Gemfile.lock`, `composer.json`,
`composer.lock`, `pubspec.yaml`, `pubspec.lock`, `mix.exs`, `mix.lock`,
`build.gradle`, `build.gradle.kts`, `gradle.lockfile`, `flake.nix`, and
`flake.lock`.
