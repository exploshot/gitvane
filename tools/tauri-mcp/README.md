# GitVane development MCP

Opt-in tooling for the GitVane development window. It is privileged automation:
authenticated clients can execute webview JavaScript and invoke app commands.
It does not implement the production Agents subsystem or sandbox trusted clients.

## Install and launch

Run from this worktree's Nix shell. The shell supplies pnpm **11.25.0** and Node
**22.16.0** from the pinned flake; no global npm installation is needed.

```sh
nix develop
pnpm --dir tools/tauri-mcp install --frozen-lockfile --ignore-scripts
pnpm dev:mcp
```

Stop an existing `pnpm tauri dev` instance before using `dev:mcp`; both use Vite
port 5173. Ordinary `pnpm tauri dev` leaves the bridge disabled. The optional
`mcp-bridge` Cargo feature, debug compilation, development configuration overlay,
and runtime activation are all required. Release compilation with that feature
is rejected. Release/default capabilities and CSP remain unchanged.

`tools/tauri-mcp/serve` starts the installed MCP server via pnpm without downloading
or installing anything. Claude project configuration is in `.mcp.json`. Codex can
register the same launcher with `codex mcp add` and an absolute worktree path.
Reload the MCP client after registration. Start `driver_session` explicitly with
host `127.0.0.1` and port `19323`; other destinations are rejected by the client.

The two launchers share a randomly generated 256-bit token in this worktree's Git
administrative directory (`git rev-parse --git-path gitvane-mcp.token`). Each
`dev:mcp` launch rotates it. The bridge accepts that token for the app process
and permits concurrent MCP and headless driver connections. Start or restart
the MCP client after each `dev:mcp` launch: the pinned server reads the token
once at startup and exposes no per-connection token reload hook. It must be an
owned regular file with mode 0600; symlinks and malformed files are rejected.
The MCP server receives only its required environment, with inherited provider
credentials removed. This does not prevent it from reading files available to
the current OS user. Tokens are never placed in committed client configuration.

## Headless driver

Start `pnpm dev:mcp` in the development shell, then run
`python3 tools/tauri-mcp/headless_driver.py plan.json` from this worktree.
The driver uses the same authenticated loopback bridge for the whole plan and
rejects a window from another worktree or a non-debug build. A plan is a JSON
array of steps, for example:

```json
[
  {"method":"snapshot","args":[]},
  {"method":"click","args":["[data-ui=\"repo-source.remote\"]"]},
  {"method":"invokeTyped","args":["getApplicationIdentity",[]]}
]
```

`click` and `fill` require one matching DOM element. `invokeTyped` calls a
generated Tauri IPC binding through the development webview. To approve a
remote deployment, use `approveRemoteConsent` with one expected object
containing `host`, `user`, `port`, `stagingPath`, `executableName`,
`runtimePath`, `runsAsUserNotice` (text or `null`), and a nonempty ordered
`artifacts` array of `target`, `version`, and `sha256`. It rejects any mismatch
before clicking the modal's approval button. Use trusted test fixtures.

## Pinned dependencies and local patches

- `@hypothesi/tauri-mcp-server` **0.13.0**, with its complete dependency closure
  and integrity hashes in this directory's `pnpm-lock.yaml`.
- `tauri-plugin-mcp-bridge` **0.13.0**, vendored from the published crates.io
  archive, with transitive Rust dependencies in the root `Cargo.lock`.
- pnpm install lifecycle scripts are disabled in the workspace settings and in
  the installation command. No `npx`, `dlx`, `latest`, or global install is used.

Registry archive checksums verified before inspection:

```text
server sha512 TFgmS96nxiVwCajwOwtIVrthSlHlGNDhcsodiJRJ2PWZ9cEj+N1OgYKZBhDt0EclPAMBf2RhZtZWw1wyAHh0HA==
bridge sha256 db0e3b2116693ae3ea616e041d83d8d95898ee2393629b2d1b8ee1d80f2eedb0
```

These checks establish archive integrity against registry metadata, not a full
independent supply-chain audit. Preserve the upstream MIT license and review
future upgrades explicitly.

`patches/server-auth.patch` restricts the server client to the explicit loopback
endpoint and adds the bearer token. The vendored Rust patch changes
`src/websocket.rs`, exports `src/authentication.rs` from `src/lib.rs`, and registers
external authentication tests in `Cargo.toml`. Authentication happens before
WebSocket acceptance or event subscription. Every Origin-bearing handshake,
wrong Host, non-loopback peer, missing token, and wrong token is rejected.
The remaining upstream source is retained; upstream Cargo.lock and publishing
metadata are omitted. See NGG-128.

Console and IPC recordings can include application data. Use webview inspection
and app-specific logs; upstream OS-wide/mobile log tools are not scoped to this
repository. Avoid collecting those for ordinary GitVane UI testing.

## Verification

Run serialized through Make/Dagger:

```sh
make test-tauri-mcp
make check-tauri-mcp
make verify
```

The focused checks cover private token files, environment filtering, installed
dependency lifecycle hooks, MCP initialization/tools, bridge authentication,
and compilation with and without the feature. Native screenshot/input tests are
separate and require the explicitly enabled development window. Do not treat a
successful screenshot as evidence that Git mutations or release builds passed.
