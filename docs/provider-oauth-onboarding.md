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

**GitLab.com is registered (NGG-200, marc, 2026-09-09).** Public PKCE application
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

**Live-accepted (still pending, NGG-200/57/59):** none of the following has been
exercised against the real GitHub OAuth App yet:

- Device sign-in through GitHub's real device endpoints with marc completing
  browser consent.
- Connected-account persistence and restoration across a real app restart.
- Token refresh against GitHub's real token endpoint once an issued access token
  actually expires.
- Disconnect against GitHub's real state (fixture coverage proves the local
  keychain/store contract only).

Registration facts and the client ID itself are recorded above; fixture tests do
not prove any of the four live steps.

Official references:

- [GitHub authorization and device flow](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps)
- [GitLab OAuth API](https://docs.gitlab.com/api/oauth2/)
- [GitLab application registration](https://docs.gitlab.com/integration/oauth_provider/)
- [Tauri deep-link registration](https://v2.tauri.app/plugin/deep-linking/)
