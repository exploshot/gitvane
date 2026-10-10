# Native WebDriver smoke test

The scripted WebdriverIO suite drives a debug GitVane binary through the
embedded WebDriver server. It opens a disposable Git repository through the
normal Open repository button, then covers hunk staging and unstaging, commits,
stash mutations, branch operations, push and pull against a local bare remote,
worktree creation and removal, history purge with undo and finalization,
rebase conflict recovery, merge resolution, and cloning the local repository.
Stock `git` checks refs, index, worktree, clone, and remote state, including
non-fast-forward push and divergent pull refusals. The fixture runner isolates
application data and removes the repositories after the run. A missing initial
commit or fewer than two changed hunks fails before any UI action.
The runner also serves a static preview guest on an ephemeral 127.0.0.1 port
and creates a debug-only preview session in memory. The native permission spec
opens that guest and checks camera, microphone, geolocation, and notifications.
It requires all four requests to complete with denial and runs without a
supplied preview session or external network.

The `wdio-webdriver` Cargo feature registers the embedded server only in debug
builds. Release compilation with the feature is rejected. The feature also
allows `GITVANE_E2E_REPOSITORY_PATH` to supply the folder selected by the
native picker. The selected path still passes through canonicalization,
repository identity validation, and the normal repository grant path. Default
and release capabilities and CSP are unchanged.

The Linux `tauriWdio` Dagger lane builds a debug Debian bundle, installs it in
a container, and runs the suite under Xvfb. It is included in the full
verification gate. It uses a real binary and real filesystem state.
The macOS preview bundle smoke job in the verification workflow builds a debug
app bundle with the same WebDriver feature and runs the same suite.

For local macOS QA, use a debug binary built with `wdio-webdriver` and its
matching structural helper. Run from the worktree root in the Nix dev shell:

```sh
cd tools/tauri-wdio
npm install --ignore-scripts --no-audit --no-fund
GITVANE_E2E_APP_BINARY="$(git rev-parse --show-toplevel)/target/debug/ngg" node run.mjs
```

Stop other GitVane instances first because the app has a single-instance
plugin. The runner needs a logged-in macOS desktop session. The debug binary
must include the normal frontend assets; a release or default-feature binary
cannot serve WebDriver requests.

`tools/tauri-mcp` remains the exploratory driver for interactive inspection
and ad hoc plans. This suite is a repeatable regression in the verification
gate and uses stock Git to check the repository result. It does not connect
to the MCP bridge or enable its privileged capability overlay.

WebdriverIO configuration and embedded plugin behavior are documented in the
[Tauri service guide](https://webdriver.io/docs/desktop-testing/tauri/) and
[plugin setup guide](https://webdriver.io/docs/desktop-testing/tauri/plugin-setup/).
