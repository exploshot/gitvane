# Provider browser sign-in (NGG-200)

GitVane supports GitHub.com device authorization and GitLab.com browser authorization
with S256 PKCE. Tokens and rotating refresh tokens stay in the OS keychain. The
frontend receives an attempt ID, status, optional device code, and the connected
account; it never receives an access token, refresh token, or PKCE verifier.

## Register the desktop application

Registration and the user's consent are separate from implementation verification.
No GitVane registration is assumed to exist.

| Provider | Registration | Public configuration | Callback | Permissions |
| --- | --- | --- | --- | --- |
| GitHub.com | OAuth App with device flow enabled | `GITVANE_GITHUB_CLIENT_ID` | The registration form can use `https://github.com/exploshot/next-git-gui`; device authorization does not use this callback | `repo read:user` |
| GitLab.com | Public application; clear the Confidential checkbox | `GITVANE_GITLAB_CLIENT_ID` | Exactly `dev.gitvane.app://oauth/gitlab` | Register `api read_api`; each attempt requests `api` or the explicit read-only `read_api` scope |

These values are public client identifiers, not client secrets. Configure them in
the build environment or the native process environment. An invalid runtime value
is reported as a configuration error; it does not silently select another client.
GitHub OAuth scopes do not provide GitLab's read-only repository API mode, so the
GitHub button always requests the stated GitHub permissions.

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

Automated fixture coverage exercises state/PKCE boundaries, provider-specific token
requests, polling delays, cancellation publication, rotation, persistence failures,
restoration and disconnect, plus frontend status and cancellation races. Live
registration/consent and native callback acceptance must be recorded separately at
the verified commit; fixture tests do not prove those external steps.

Official references:

- [GitHub authorization and device flow](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps)
- [GitLab OAuth API](https://docs.gitlab.com/api/oauth2/)
- [GitLab application registration](https://docs.gitlab.com/integration/oauth_provider/)
- [Tauri deep-link registration](https://v2.tauri.app/plugin/deep-linking/)
