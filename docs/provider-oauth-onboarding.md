# Provider browser sign-in (NGG-200)

GitVane supports GitHub.com device authorization and GitLab.com browser authorization
with S256 PKCE. Tokens and rotating refresh tokens stay in the OS keychain. The
frontend receives an attempt ID, status, optional device code, and the connected
account; it never receives an access token, refresh token, or PKCE verifier.

## Register the desktop application

Registration and the user's consent are separate from implementation verification.

**GitHub.com is registered (NGG-200, marc, 2026-09-09).** GitHub OAuth App (not a
GitHub App) named "GitVane"; Device Flow enabled; "Expire user access tokens"
enabled, so GitHub issues refresh tokens alongside access tokens that expire on
GitHub's default 8h lifetime; wildcard redirect matching disabled; homepage and
redirect URI `https://github.com/exploshot/next-git-gui` (device authorization does
not use this callback). No client secret was generated and none is needed for the
device grant. The registered client ID `Ov23li2yX3NP5zLS3onW` is public by design
and is compiled into every GitVane build as
`providers::oauth::config::GITHUB_REGISTERED_CLIENT_ID`
(`crates/providers/src/oauth/config.rs`).

**GitLab.com is registered (NGG-57, marc, 2026-09-10).** Public PKCE application
(the Confidential checkbox is cleared, so there is no client secret); redirect URI
exactly `dev.gitvane.app://oauth/gitlab`; scopes `api read_api`. The Application
ID is a public OAuth client identifier, not a secret, and is compiled into every
GitVane build as `providers::oauth::config::GITLAB_REGISTERED_CLIENT_ID`
(`crates/providers/src/oauth/config.rs`).

| Provider | Registration | Public configuration | Callback | Permissions |
| --- | --- | --- | --- | --- |
| GitHub.com | OAuth App with device flow enabled (registered) | `GITVANE_GITHUB_CLIENT_ID`, falls back to the compiled-in `GITHUB_REGISTERED_CLIENT_ID` | The registration form can use `https://github.com/exploshot/next-git-gui`; device authorization does not use this callback | `repo read:user` |
| GitLab.com | Public PKCE application, Confidential unchecked (registered) | `GITVANE_GITLAB_CLIENT_ID`, falls back to the compiled-in `GITLAB_REGISTERED_CLIENT_ID` | Exactly `dev.gitvane.app://oauth/gitlab` | `api read_api`; each attempt requests `api` or the explicit read-only `read_api` scope |

These values are public client identifiers, not client secrets. Each provider's
client ID resolves in the same order: the runtime environment variable
(`GITVANE_GITHUB_CLIENT_ID` / `GITVANE_GITLAB_CLIENT_ID`), then the build-time
value baked in via the matching `option_env!`, then the compiled-in registered
default (`GITHUB_REGISTERED_CLIENT_ID` / `GITLAB_REGISTERED_CLIENT_ID`). Only an
*absent* runtime variable falls through to the build-time value and then the
default. A *present* runtime variable that is blank (empty or whitespace-only) is
a hard configuration error, not a fallback trigger — it is rejected the same as
any other malformed runtime value, so a misconfigured host environment variable
in a Dagger build cannot silently mask itself as "unset". A blank *build-time*
`option_env!` value, by contrast, may still fall through to the compiled-in
default: an unset host environment variable at compile time cannot bake an empty
string over the default. A *present but malformed* runtime value (wrong
characters, wrong length) is likewise reported as a configuration error; it does
not silently fall back to a different client.
GitHub OAuth scopes do not provide GitLab's read-only repository API mode, so the
GitHub button always requests the stated GitHub permissions.

### Dagger / CI builds

`ci/src/index.ts` does not set or forward `GITVANE_GITHUB_CLIENT_ID` (or
`GITVANE_GITLAB_CLIENT_ID`) into any build lane today — Dagger containers do not
inherit the host environment unless a lane calls `withEnvVariable`, and no lane
does for either variable (checked against `tauriBuild` and every other `@func`
in that file). The compiled-in `GITHUB_REGISTERED_CLIENT_ID` and
`GITLAB_REGISTERED_CLIENT_ID` defaults are therefore what reach every
Dagger-built bundle, including CI-built artifacts, until a lane is deliberately
wired to override one.

GitHub's browser authorization-code exchange requires a client secret even with
PKCE. GitVane therefore uses the documented device grant without a bundled secret.
GitLab's public PKCE application exchanges the code and refreshes without a client
secret. GitHub expiring device credentials, when issued by the provider, refresh at
GitHub's token endpoint. GitLab refresh rotation stays at GitLab's token endpoint.

## Native callback and lifecycle

The desktop bundle registers `dev.gitvane.app`. On macOS, test the callback with an
installed/registered `.app`; running a bare development binary does not establish
that Launch Services registration. Linux uses the deep-link registration and
single-instance forwarding. The callback's origin, exact path, state, and active
attempt are validated before exchange. Authorization codes and callback URLs are
not logged.

Closing the form cancels an uncommitted attempt. If account publication has already
started, cancellation waits for its actual result and may show a connected account;
it never claims that a published account was cancelled. A status-IPC failure keeps
the attempt and its Cancel action visible. No automatic review/comment submission
is part of sign-in.

Restoration binds the keychain envelope to provider, account, client ID, and grant.
Rotated credentials and metadata repair must become durable before an access token
is used. Retiring an old account session waits for rotation and repairs pending
persistence before replacement. Disconnect makes retained sessions unusable and
exposes deletion failures for retry. Legacy manually supplied tokens remain an
explicit, collapsed advanced option; the v1 profile migration preserves their
original storage format.

## macOS keychain "Always Allow" persistence across dev rebuilds (NGG-337)

macOS binds a keychain item's Access Control List grant to the *code identity*
of the process that was granted access, not to the app's bundle identifier.
`tauri dev` (and `pnpm dev:mcp`) produce an unsigned binary by default, so every
rebuild is a different code identity and any "Always Allow" grant on the
`com.gitvane.provider.oauth-credential.v1` / `com.gitvane.provider.api-token.v1`
keychain items (`crates/providers/src/contract/credential_owner.rs:7-8`) stops
matching immediately. NGG-332 removed the redundant per-view-mount keychain read;
this section removes the per-rebuild identity change, which is the second,
independent cause named in NGG-337.

The fix is a **stable** local code-signing identity, not notarization or
distribution signing (that remains NGG-38's scope). Ad-hoc signing
(`signingIdentity: "-"`) does **not** fix this: `codesign -s -` derives its
designated requirement from the binary's own hash, which changes on every
rebuild, so the ACL still stops matching. A real (even self-signed) certificate's
designated requirement is anchored to the certificate itself and stays constant
across rebuilds.

### One-time setup (each developer, once per machine)

1. Open **Keychain Access** → menu **Keychain Access ▸ Certificate Assistant ▸
   Create a Certificate…**.
2. Name it something recognizable, e.g. `GitVane Local Dev`. Identity Type:
   **Self Signed Root**. Certificate Type: **Code Signing**. Leave "Let me
   override defaults" unchecked.
3. Trust it for code signing: open the new certificate in Keychain Access
   (`login` keychain, `My Certificates`), expand **Trust**, set
   **Code Signing** to **Always Trust**, close and authenticate.
4. Verify it is usable: `security find-identity -v -p codesigning` should list
   it.
5. Point the build at it: copy `src-tauri/tauri.macos.conf.json.example` to
   `src-tauri/tauri.macos.conf.json` (gitignored — this file is never committed
   and never contains anyone else's certificate name) and set
   `bundle.macOS.signingIdentity` to the exact Common Name from step 2. This is
   the one setup step; it feeds both mechanisms below.

### Two separate mechanisms — dev and bundle are different code paths

`bundle.macOS.signingIdentity` / `bundle.macOS.entitlements` in
`src-tauri/tauri.conf.json` and `src-tauri/tauri.mcp.conf.json` are **bundler**
inputs only. `tauri-cli`'s `tauri_config_to_bundle_settings` feeds them into
`BundleSettings` for `tauri build`/`tauri bundle`
(`crates/tauri-cli/src/interface/rust.rs`, `dev` branch); they cover NGG-38's
distribution/notarization builds. Tauri does auto-merge
`tauri.macos.conf.json` into the resolved config for every macOS invocation
(`tauri-utils::config::parse::read_from`), so the merge itself is real — but
**`tauri dev` never reads `bundle.macOS` at all.** `tauri-cli`'s dev path is
`Rust::run_dev` → `desktop::run_dev`
(`crates/tauri-cli/src/interface/rust/desktop.rs`), which shells out to a plain
`cargo run` (`build_cmd.arg(if dev { "run" } else { "build" })`) with no
codesign step and no reference to entitlements. Setting only `bundle.macOS`
does not change what `pnpm dev:mcp` produces: still unsigned, still a fresh
identity every rebuild, still a prompt every launch.

The mechanism that actually covers `tauri dev` is `.cargo/config.toml`
(repo root): `target.aarch64-apple-darwin.runner` and
`target.x86_64-apple-darwin.runner` point at
`tools/macos-dev-codesign-runner.sh`. Because the dev path is literally
`cargo run`, cargo passes the freshly built binary to that runner script
before executing it; the script codesigns the binary in place with the same
identity (read from `src-tauri/tauri.macos.conf.json` — the one setup step
above — via a small inline `python3 -c` JSON read, no new dependency) and the
checked-in `src-tauri/entitlements.plist`, then `exec`s the binary unchanged.
`cargo test` on macOS routes through the same runner; the script's only job on
a rebuild is to make the resulting binary's designated requirement match the
previous one, so it does not change test behavior.

The script no-ops (prints one `gitvane: macos dev codesign skipped (...)` line
to stderr, then `exec`s the original binary with all arguments forwarded
unchanged) when: `src-tauri/tauri.macos.conf.json` does not exist (fresh
checkout — the file is gitignored and this repo ships no default), `codesign`
is not on `PATH`, or the configured identity is not found by
`security find-identity -v -p codesigning`. `target.*.runner` is only set for
the two macOS host triples in `.cargo/config.toml`, so Linux and CI builds
never invoke this script at all. A machine with no override file therefore
behaves exactly as before this ticket: unsigned dev build, no signing
attempted, no new failure mode.

`src-tauri/entitlements.plist` is an intentionally empty `<dict/>`.
`keychain-access-groups` is for sharing keychain items *across different app
identities/binaries*, which is not this problem: a single app just needs its
own designated requirement to stop changing every rebuild, and macOS already
grants an app its own default keychain access group without that entitlement.
The dev runner script does not set `--options runtime` (hardened runtime):
that would disable debugger attachment (`lldb`) on the dev binary unless a
`get-task-allow` entitlement were added back, which is unnecessary for this
fix and out of scope here.

### Verification (marc, after setting this up)

1. Do steps 1-5 above once.
2. `pnpm dev:mcp`.
3. Connect a GitHub or GitLab account, click **Always Allow** on the keychain
   prompt(s).
4. Quit the app.
5. `pnpm dev:mcp` again (this rebuilds the binary).
6. Open the Pull requests view.
7. Expect **zero** keychain prompts. Any prompt means either the certificate
   Common Name in `tauri.macos.conf.json` does not exactly match the trusted
   certificate, or the certificate is not trusted for code signing (repeat step
   3 of setup).

## Acceptance evidence

**Fixture-covered (automated, not live):** GitHub and GitLab client ID resolution
order (runtime beats build-time beats the registered default; a blank build-time
value falls through to the default, a blank *runtime* value hard-fails like any
other malformed value) in `crates/providers/tests/oauth_units.rs`; state/PKCE
boundaries; provider-specific token requests including the GitHub device grant and
its `refresh_token` exchange; polling delays and `slow_down`/`authorization_pending`
handling; cancellation publication; credential rotation; persistence failures;
restoration and disconnect through the keychain flow; frontend status and
cancellation races.

**Live evidence (prior builds):** The 2026-09-09 23:19 NGG-200 comment records
a real GitHub device grant, browser consent, keychain write, restart restoration,
and account-scoped disconnect. NGG-57 records a real GitLab browser PKCE
grant, native macOS callback, repository/MR reads, and restart restoration on
2026-09-12 at cb1a99f and 735a1e9. These runs used development builds; they do
not establish Linux callback registration or release bundle acceptance.

**Still unverified live:** refresh after a provider-issued token expires, a
GitLab disconnect cycle, installed macOS/Linux bundle smoke from the actual
Sign in button, and an exact-SHA green gate for the final NGG-200 change.
The device-polling fixture covers HTTP 429 backoff and retry within one attempt;
it does not claim a live rate-limit event.

Official references:

- [GitHub authorization and device flow](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps)
- [GitLab OAuth API](https://docs.gitlab.com/api/oauth2/)
- [GitLab application registration](https://docs.gitlab.com/integration/oauth_provider/)
- [Tauri deep-link registration](https://v2.tauri.app/plugin/deep-linking/)
