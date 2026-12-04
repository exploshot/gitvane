# Provider browser sign-in (NGG-200)

GitVane supports GitHub.com device authorization and GitLab.com browser authorization
with S256 PKCE. Tokens and rotating refresh tokens stay in the OS keychain. The
GPUI app receives an attempt ID, status, optional device code, and the connected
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
does for either variable (checked against `gpuiMacosReleaseBinary`,
`gpuiLinuxReleaseBinary` and every other `@func` in that file). The compiled-in `GITHUB_REGISTERED_CLIENT_ID` and
`GITLAB_REGISTERED_CLIENT_ID` defaults are therefore what reach every
Dagger-built GPUI release output, including CI-built artifacts, until a lane is deliberately
wired to override one.

GitHub's browser authorization-code exchange requires a client secret even with
PKCE. GitVane therefore uses the documented device grant without a bundled secret.
GitLab's public PKCE application exchanges the code and refreshes without a client
secret. GitHub expiring device credentials, when issued by the provider, refresh at
GitHub's token endpoint. GitLab refresh rotation stays at GitLab's token endpoint.

## Native callback and lifecycle

The compiled-in redirect URIs use the scheme `dev.gitvane.app`
(`crates/providers/src/oauth/config.rs:27-32`). The GPUI app bundle templates
(`packaging/macos/Info.plist.template`, `packaging/linux/gitvane.desktop`) declare no URL
scheme handler, so a native callback into `GitVane.app` or the Linux desktop entry is not
registered by the tree; it is not verified live (NGG-3645, NGG-200). The callback's origin,
exact path, state, and active attempt are validated before exchange. Authorization codes and
callback URLs are not logged.

Closing the form cancels an uncommitted attempt. If account publication has already
started, cancellation waits for its actual result and may show a connected account;
it never claims that a published account was cancelled. A status failure keeps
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

macOS binds a keychain item's Access Control List grant to the *code identity* of the process,
not to the bundle identifier. An unsigned or hash-signed dev binary changes identity on every
rebuild, so an "Always Allow" grant on the `com.gitvane.provider.oauth-credential.v1` and
`com.gitvane.provider.api-token.v1` keychain items
(`crates/providers/src/contract/credential_owner.rs:7-8`) can stop matching.

`.cargo/config.toml` sets `tools/macos-dev-codesign-runner.sh` as the runner for
`aarch64-apple-darwin`. The script signs the built binary in place with the ad-hoc identity `-`
and `tools/macos-dev-entitlements.plist`, then executes it; it prints
`gitvane: macos dev codesign skipped (...)` and runs the binary unchanged when `codesign` is
missing. An ad-hoc signature derives its designated requirement from the binary hash, so it does
not by itself keep a keychain grant across rebuilds. A stable certificate-based identity is not
implemented. Distribution signing is NGG-3645.

## Acceptance evidence

**Fixture-covered (automated, not live):** GitHub and GitLab client ID resolution
order (runtime beats build-time beats the registered default; a blank build-time
value falls through to the default, a blank *runtime* value hard-fails like any
other malformed value) in `crates/providers/tests/oauth_units.rs`; state/PKCE
boundaries; provider-specific token requests including the GitHub device grant and
its `refresh_token` exchange; polling delays and `slow_down`/`authorization_pending`
handling; cancellation publication; credential rotation; persistence failures;
restoration and disconnect through the keychain flow; status and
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
